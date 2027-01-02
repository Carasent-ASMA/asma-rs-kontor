//! `kontor-api` — Versioned loopback HTTP JSON and SSE contract
//!
//! This crate is the whole HTTP surface of a Kontor Realm, and deliberately
//! nothing else. It does not open a database, take a filesystem lock, mint a
//! credential, read a runtime endpoint or bind a socket: it is handed an
//! [`state::ApiState`] the composition root assembled, and it turns requests into
//! calls on the repositories and runtime adapters inside it. `kontor-daemon` is
//! where those decisions live, which is what keeps them in one place.
//!
//! # Two cursor spaces, never mixed
//!
//! | Space | Owner | Where it appears |
//! | --- | --- | --- |
//! | control-plane cursor | this Realm's SQLite log | `/v1/events`, every `snapshot_cursor` |
//! | session content position | the runtime | `/v1/sessions/…/timeline`, `/v1/sessions/…/stream` |
//!
//! A control-plane position is an integer allocated by a writing transaction. A
//! content position is an `epoch:sequence` pair the runtime owns. They are
//! spelled differently, carried on different routes, and neither is accepted
//! where the other belongs — because a hole in one is a paging question and a hole
//! in the other is a refetch obligation, and treating either as the other is how a
//! control plane starts inventing certainty it does not have.
//!
//! # What every response carries
//!
//! Every successful body and every refusal names the Realm it came from. Receipts,
//! events and snapshots use `kontor-core`'s own envelopes, so a value that leaves
//! this process is always read as `(realm_id, …)` rather than as a bare id that
//! means something else in another Realm.
//!
//! # What no response carries
//!
//! There is no field anywhere in [`dto`] or [`error`] for a bearer token, a
//! runtime endpoint, a credential value, a config home or an adapter's client
//! configuration. Those exist only in daemon state, and a DTO cannot leak what it
//! has nowhere to put.

pub mod applications;
pub mod artifacts;
pub mod auth;
pub mod body;
pub mod committee_evidence;
pub mod control;
pub mod dto;
pub mod durable_seats;
pub mod error;
pub mod memory;
mod memory_schema;
pub mod msteams;
pub mod open_questions;
pub mod openapi;
pub mod operational_gaps;
pub mod planning_pair;
pub mod pr_reviews;
pub mod sessions;
pub mod state;
pub mod work_catalog;

use crate::auth::ScopedSeatSubject;
use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router, extract::Request};
use kontor_core::id::{IdempotencyKey, SeatBindingId, Timestamp};
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

use crate::auth::{CallerCapability, IngressRefusal};
use crate::error::{ApiError, ApiErrorCode};
use crate::state::ApiState;

/// The instant a handler acts at.
///
/// One function, so every freshness judgement, receipt timestamp and message
/// instant in this crate reads the same clock — and a future test clock replaces
/// all of them at once rather than most of them.
#[must_use]
pub fn now() -> Timestamp {
    Timestamp::now()
}

/// The authority the authenticated caller carries.
///
/// It is produced by [`authenticate`] and put in the request extensions, so a
/// handler cannot be reached without one. Extracting it is infallible for that
/// reason; the fallible part already happened, before any handler ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caller(pub CallerCapability, Option<ScopedSeatSubject>);

impl Caller {
    /// Refuse a caller whose tier does not reach `required`.
    ///
    /// Every handler calls this on its first line. That is the whole authorization
    /// model: the requirement is stated where the work happens, in one call that
    /// is impossible to satisfy accidentally.
    ///
    /// # Errors
    /// Returns [`ApiErrorCode::Forbidden`] when the caller's tier is lower than
    /// `required`, or when the bearer is a consultation-seat credential. Seat
    /// bearers are denied on every ordinary route so independent reviewers
    /// cannot read peers' findings or reach unrelated mutations.
    pub fn require(self, state: &ApiState, required: CallerCapability) -> Result<(), ApiError> {
        if self.1.is_none() && self.0.at_least(required) {
            return Ok(());
        }
        Err(state.refuse(
            ApiErrorCode::Forbidden,
            "this route requires a higher realm authority than the presented credential",
        ))
    }

    /// The persistent SeatBinding authenticated by a scoped bearer.
    #[must_use]
    pub const fn seat(self) -> Option<SeatBindingId> {
        match self.1 {
            Some(subject) => Some(subject.seat_binding_id),
            None => None,
        }
    }

    /// Occupancy generation authenticated by a scoped bearer.
    #[must_use]
    pub const fn occupancy_generation(self) -> Option<u64> {
        match self.1 {
            Some(subject) => Some(subject.occupancy_generation),
            None => None,
        }
    }

    /// Require the exact persistent-seat subject carried by a scoped bearer.
    ///
    /// This is deliberately separate from [`Self::require`]: a scoped seat has
    /// no Realm-wide authority and reaches only seat-authored routes that call
    /// this method explicitly. It never inherits the Realm operator secret's
    /// broad authority merely because that secret signs the scoped credential.
    ///
    /// # Errors
    /// Returns [`ApiErrorCode::Forbidden`] for a shared Realm credential or any
    /// caller that did not authenticate as one persistent seat.
    pub fn require_scoped_seat(self, state: &ApiState) -> Result<SeatBindingId, ApiError> {
        self.seat().ok_or_else(|| {
            state.refuse(
                ApiErrorCode::Forbidden,
                "this route requires the acting persistent seat's scoped credential",
            )
        })
    }

    /// Compatibility projection for consultation submission routes.
    #[must_use]
    pub const fn consultation_seat(self) -> Option<SeatBindingId> {
        self.seat()
    }

    /// Compatibility occupancy projection for consultation routes.
    #[must_use]
    pub const fn consultation_occupancy_generation(self) -> Option<u64> {
        self.occupancy_generation()
    }

    /// Compatibility guard retaining the consultation-specific refusal.
    pub fn require_consultation_seat(self, state: &ApiState) -> Result<SeatBindingId, ApiError> {
        self.consultation_seat().ok_or_else(|| {
            state.refuse(
                ApiErrorCode::Forbidden,
                "this route requires the submitting consultation seat's scoped credential",
            )
        })
    }
}

impl FromRequestParts<ApiState> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ApiState,
    ) -> Result<Self, Self::Rejection> {
        // The extension is only ever put here by [`authenticate`]. Its absence
        // means the request did not pass authentication — a router assembled
        // without the layer — and the answer to that is a refusal. Defaulting to
        // the lowest tier would look careful and would in fact serve every read
        // route to an unauthenticated caller.
        parts.extensions.get::<Self>().copied().ok_or_else(|| {
            state.refuse(
                ApiErrorCode::Unauthenticated,
                "the request did not pass realm authentication",
            )
        })
    }
}

/// Refuse a request before any handler sees it.
///
/// The order is where, then who, then what. Each check refuses on its own, and
/// none of them has looked at a route, a body or a path parameter yet — so a
/// request from a disallowed origin cannot reach a handler by naming a route that
/// forgot to check.
async fn authenticate(
    State(state): State<ApiState>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let (mut parts, body) = request.into_parts();
    state
        .ingress()
        .admit(&parts.headers)
        .map_err(|refusal| match refusal {
            IngressRefusal::Host => state.refuse(
                ApiErrorCode::Forbidden,
                "this realm answers only to a loopback host",
            ),
            IngressRefusal::Origin => state.refuse(
                ApiErrorCode::Forbidden,
                "this realm does not answer to the presented origin",
            ),
            IngressRefusal::Credential => state.refuse(
                ApiErrorCode::Unauthenticated,
                "no realm credential was presented",
            ),
        })?;
    let presented = crate::auth::bearer(&parts.headers).ok_or_else(|| {
        state.refuse(
            ApiErrorCode::Unauthenticated,
            "this realm requires an Authorization: Bearer credential",
        )
    })?;
    let caller = if let Some(authority) = state.credentials().authority(presented) {
        Caller(authority, None)
    } else if let Some(subject) = state.credentials().seat_subject(presented) {
        // The capability value is only a storage placeholder: `Caller::require`
        // denies every seat-scoped caller before checking it. Submission routes
        // opt in through `require_consultation_seat`, so the bearer cannot read
        // peers' findings or inherit the signing secret's Realm authority.
        Caller(CallerCapability::Observer, Some(subject))
    } else {
        return Err(state.refuse(
            ApiErrorCode::Unauthenticated,
            "the presented credential is not one of this realm's",
        ));
    };
    parts.extensions.insert(caller);
    Ok(next.run(Request::from_parts(parts, body)).await)
}

/// Confirm only application-service receipts, and only after the handler has
/// produced a successful response.
///
/// This layer is installed on the application route group rather than globally:
/// session messages and memory writes use the same header spelling for their
/// own idempotency domains and must never settle a command receipt whose key
/// merely happens to match.
async fn complete_application_receipt(
    State(state): State<ApiState>,
    request: Request,
    next: Next,
) -> Response {
    let key = request
        .headers()
        .get(control::IDEMPOTENCY_KEY)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| IdempotencyKey::parse(value).ok());
    let response = next.run(request).await;
    if !response.status().is_success() {
        return response;
    }
    let Some(key) = key else {
        return response;
    };
    match state.applications().complete_local_command(&key) {
        Ok(()) => response,
        Err(error) => error.into_response(),
    }
}

/// The versioned HTTP and SSE surface of one Realm.
///
/// Every route is `/v1/…`, every route is authenticated, and the CORS policy is
/// exactly the configured origins — never a wildcard, and never with credentials
/// allowed, because the credential this API takes is a bearer header the browser
/// must be given deliberately rather than a cookie it would attach on its own.
pub fn router(state: ApiState) -> Router {
    let origins: Vec<_> = state
        .ingress()
        .allowed_origins
        .iter()
        .filter_map(|origin| origin.parse().ok())
        .collect();
    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([axum::http::Method::GET, axum::http::Method::POST])
        .allow_headers([
            axum::http::header::AUTHORIZATION,
            axum::http::header::CONTENT_TYPE,
            crate::control::IDEMPOTENCY_KEY,
            axum::http::header::HeaderName::from_static("last-event-id"),
        ]);

    Router::new()
        .route("/v1/msteams/status", get(msteams::status))
        .route("/v1/msteams/chats", get(msteams::chats))
        .route("/v1/msteams/discover", get(msteams::discover))
        .route("/v1/msteams/read/{chat}", get(msteams::read))
        .route("/v1/msteams/connect", post(msteams::connect))
        .route("/v1/msteams/select", post(msteams::select))
        .route("/v1/msteams/remove", post(msteams::remove))
        .route("/v1/msteams/disconnect", post(msteams::disconnect))
        .route("/v1/msteams/send", post(msteams::send))
        .route("/v1/projects/{project_id}/epics/{epic_id}/open-questions", get(open_questions::list_open_questions))
        .route("/v1/projects/{project_id}/epics/{epic_id}/open-questions:record", post(open_questions::record_open_question))
        .route("/v1/projects/{project_id}/desks/{desk_key}/seats", get(durable_seats::list_durable_seats))
        .route("/v1/projects/{project_id}/desks/{desk_key}/seats:declare", post(durable_seats::declare_durable_seat))
        .route("/v1/projects/{project_id}/desks/{desk_key}/seats:reconcile", post(durable_seats::reconcile_durable_seats))
        .route("/v1/projects/{project_id}/desks/{desk_key}/pr-reviews", get(pr_reviews::list_pr_reviews))
        .route("/v1/projects/{project_id}/desks/{desk_key}/pr-reviews:open", post(pr_reviews::open_pr_review))
        .route("/v1/projects/{project_id}/desks/{desk_key}/pr-reviews:close", post(pr_reviews::close_pr_review))
        .route("/v1/health", get(control::health))
        .route("/v1/realm", get(control::realm))
        .route("/v1/work-catalog/status", get(work_catalog::status))
        .route("/v1/work-catalog/sources", get(work_catalog::sources))
        .route("/v1/work-catalog/entries", get(work_catalog::entries))
        .route(
            "/v1/work-catalog/native/status",
            get(work_catalog::native_status),
        )
        .route(
            "/v1/work-catalog/native/inventory",
            get(work_catalog::native_inventory),
        )
        .route("/v1/projects/{project_id}/memory", get(memory::list))
        .route("/v1/projects/{project_id}/memory/experiences:propose", post(memory::propose_experience))
        .route("/v1/projects/{project_id}/memory/recall:preview", post(memory::recall_preview))
        .route("/v1/projects/{project_id}/memory/recall:freeze", post(memory::recall_freeze))
        .route("/v1/projects/{project_id}/memory/recall/{agent_run_id}", get(memory::recall_readback))
        .route("/v1/projects/{project_id}/memory/projection:preview", get(memory::projection_preview))
        .route("/v1/projects/{project_id}/memory/projection", get(memory::projection_readback))
        .route("/v1/projects/{project_id}/memory/projection:rebuild", post(memory::projection_rebuild))
        .route("/v1/projects/{project_id}/memory/experiences:classify", get(memory::classify))
        .route(
            "/v1/projects/{project_id}/memory/{item_id}/history",
            get(memory::history),
        )
        .route(
            "/v1/projects/{project_id}/memory/revisions:propose",
            post(memory::propose),
        )
        .route(
            "/v1/projects/{project_id}/memory/revisions/{revision_id}/approval",
            post(memory::approve),
        )
        .route(
            "/v1/projects/{project_id}/memory/{item_id}/tombstone",
            post(memory::tombstone),
        )
        .route(
            "/v1/projects/{project_id}/memory/{item_id}/purge",
            post(memory::purge),
        )
        .route(
            "/v1/projects/{project_id}/memory/import:preview",
            post(memory::import_preview),
        )
        .route(
            "/v1/projects/{project_id}/memory/import:apply",
            post(memory::import_apply),
        )
        .route("/v1/memory/cutover:freeze", post(memory::freeze))
        .route(
            "/v1/projects/{project_id}/subjects/authority",
            get(memory::authority),
        )
        .route(
            "/v1/projects/{project_id}/subjects/authority:attest",
            post(memory::attest_authority),
        )
        .route(
            "/v1/projects/{project_id}/memory/cutover:switch",
            post(memory::switch),
        )
        .route(
            "/v1/projects/{project_id}/backlog/cutover:switch",
            post(memory::switch_backlog),
        )
        .route("/v1/openapi.json", get(openapi_document))
        .route("/v1/runs/{agent_run_id}", get(control::run_snapshot))
        .route("/v1/runtime-bindings", get(control::binding_census))
        .route(
            "/v1/projects/{project_id}/tasks/{task_id}/operational-gaps:record",
            post(operational_gaps::record_operational_gap),
        )
        .route(
            "/v1/projects/{project_id}/tasks/{task_id}",
            get(control::task_snapshot),
        )
        .route("/v1/events", get(control::events))
        // The declarative application operations. Every one of them answers with
        // the durable projection its service produced, not with an intent.
        .merge(
            Router::new()
            .route("/v1/projects", get(applications::projects))
            .route("/v1/projects/{project_id}", get(applications::project))
            .route("/v1/projects:ensure", post(applications::ensure_project))
            .route(
                "/v1/catalog/work-profiles",
                get(applications::work_profiles),
            )
            .route(
                "/v1/catalog/team-templates",
                get(applications::team_templates),
            )
            .route("/v1/catalog", get(applications::model_catalog))
            .route("/v1/teams", get(applications::teams))
            .route("/v1/teams/drafts:save", post(applications::save_team_draft))
            .route(
                "/v1/teams/{team_id}/publish",
                post(applications::publish_team),
            )
            .route(
                "/v1/runtime-capabilities",
                get(applications::runtime_capabilities),
            )
            // The topology vocabulary: what kinds may exist, what roles may be
            // selected, and what every controlled code means. Draft and validate are
            // POSTs that persist nothing, so neither takes an idempotency key.
            .route(
                "/v1/projects/{project_id}/topology-specs:draft",
                post(applications::draft_topology_spec),
            )
            .route(
                "/v1/projects/{project_id}/topology-specs:validate",
                post(applications::validate_topology_spec),
            )
            .route(
                "/v1/projects/{project_id}/topology-specs:publish",
                post(applications::publish_topology_spec),
            )
            .route(
                "/v1/projects/{project_id}/topology-specs/{spec_id}/{version}",
                get(applications::topology_spec),
            )
            .route(
                "/v1/projects/{project_id}/team-definitions:validate",
                post(applications::validate_team_definition),
            )
            .route(
                "/v1/projects/{project_id}/team-definitions:publish",
                post(applications::publish_team_definition),
            )
            .route(
                "/v1/projects/{project_id}/team-definitions",
                get(applications::team_definitions),
            )
            .route(
                "/v1/projects/{project_id}/team-definitions/{definition_id}/{version}",
                get(applications::team_definition),
            )
            .route(
                "/v1/catalog/role-catalogs/{catalog_id}/{version}",
                get(applications::role_catalog),
            )
            .route(
                "/v1/catalog/role-catalogs/{catalog_id}/{version}/roles/{role_code}",
                get(applications::role),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/code-help",
                get(applications::code_help),
            )
            // Semantic topology. A caller names a scope Kontor already owns; the
            // server derives the kind, the parent and the native shape from the
            // pinned specification. Inspect is a stored read; drift is a write
            // because it records the raw readback before deriving disagreement.
            .route(
                "/v1/projects/{project_id}/topology:inspect",
                get(applications::inspect_topology),
            )
            .route(
                "/v1/projects/{project_id}/topology:drift",
                post(applications::drift_topology),
            )
            .route(
                "/v1/projects/{project_id}/topology:ensure",
                post(applications::ensure_topology),
            )
            .route(
                "/v1/projects/{project_id}/topology:materialize",
                post(applications::materialize_topology),
            )
            .route(
                "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/retire",
                post(applications::retire_topology_node),
            )
            .route(
                "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/archive",
                post(applications::archive_topology_node),
            )
            // The verb hangs on a literal segment, because a path parameter and a
            // literal cannot share one segment in this router.
            .route(
                "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/container:retitle-preview",
                post(applications::preview_container_retitle),
            )
            .route(
                "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/container:retitle-apply",
                post(applications::apply_container_retitle),
            )
            .route(
                "/v1/projects/{project_id}/committee-runs/{committee_run_id}/topic:correction-preview",
                post(applications::preview_committee_topic_correction),
            )
            .route(
                "/v1/projects/{project_id}/committee-runs/{committee_run_id}/topic:correction-apply",
                post(applications::apply_committee_topic_correction),
            )
            .route(
                "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/container:recovery-preview",
                post(applications::preview_container_recovery),
            )
            .route(
                "/v1/projects/{project_id}/topology/nodes/{topology_node_id}/container:recovery-apply",
                post(applications::apply_container_recovery),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/backlog-code:correction-preview",
                post(applications::preview_epic_backlog_code_correction),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/backlog-code:correction-apply",
                post(applications::apply_epic_backlog_code_correction),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/native-names:preview",
                post(applications::preview_native_names),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/native-names:apply",
                post(applications::apply_native_names),
            )
            .route(
                "/v1/projects/{project_id}/agent-runs/{agent_run_id}/labels:reconcile",
                post(applications::reconcile_session_labels),
            )
            .route(
                "/v1/projects/{project_id}/topology-selection:preview",
                post(applications::preview_project_topology_selection),
            )
            .route(
                "/v1/projects/{project_id}/topology-selection:apply",
                post(applications::apply_project_topology_selection),
            )
            .route(
                "/v1/projects/{project_id}/team-definition-selection:preview",
                post(applications::preview_project_team_definition_selection),
            )
            .route(
                "/v1/projects/{project_id}/team-definition-selection:apply",
                post(applications::apply_project_team_definition_selection),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/jira:preview",
                post(applications::preview_jira_materialization),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/jira:apply",
                post(applications::apply_jira_materialization),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/jira/description:preview",
                post(applications::preview_epic_description),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/jira/description:apply",
                post(applications::apply_epic_description),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/topology:upgrade-preview",
                post(applications::preview_topology_upgrade),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/topology:upgrade-apply",
                post(applications::apply_topology_upgrade),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/team-definition:upgrade-preview",
                post(applications::preview_team_definition_upgrade),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/team-definition:upgrade-apply",
                post(applications::apply_team_definition_upgrade),
            )
            // Native capacity. `kontor-accounts` owns the observations and the
            // policy; nothing here accepts a threshold, a process id, an argv or a
            // raw availability, because those are configuration or trusted
            // connector facts rather than things a caller may assert.
            .route(
                "/v1/capacity/configuration",
                get(applications::capacity_configuration),
            )
            .route(
                "/v1/capacity/configuration:preview",
                post(applications::preview_capacity_configuration),
            )
            .route(
                "/v1/capacity/configuration:apply",
                post(applications::apply_capacity_configuration),
            )
            // The Realm's fleet policy (ASMA-8280). Publication and activation
            // are separate boundaries: a published policy selects nothing until
            // an activation names its content hash.
            .route("/v1/fleet/policy", get(applications::fleet_policy_selection))
            .route(
                "/v1/fleet/policy:preview",
                post(applications::preview_fleet_policy),
            )
            .route(
                "/v1/fleet/policy:publish",
                post(applications::publish_fleet_policy),
            )
            .route(
                "/v1/fleet/policy:activate",
                post(applications::activate_fleet_policy),
            )
            // The orchestration bundle (ASMA-8280 S-1, S-2): the same one
            // activation pointer, naming a policy and a Core Team revision
            // together. Publication selects nothing.
            .route("/v1/fleet/bundle", get(applications::fleet_bundle))
            .route(
                "/v1/fleet/bundle:preview",
                post(applications::preview_fleet_bundle),
            )
            .route(
                "/v1/fleet/bundle:publish",
                post(applications::publish_fleet_bundle),
            )
            .route(
                "/v1/fleet/bundle:activate",
                post(applications::activate_fleet_bundle),
            )
            .route(
                "/v1/fleet/bundle:propose",
                post(applications::propose_fleet_bundle),
            )
            // One runtime setting's provider-unavailability marker. The
            // correction edits `<state-root>/runtimes.json` under
            // compare-and-swap; it never reaches a seat, a run or a topology.
            .route(
                "/v1/provider-markers:preview",
                post(applications::preview_provider_marker),
            )
            .route(
                "/v1/provider-markers:apply",
                post(applications::apply_provider_marker),
            )
            .route(
                "/v1/projects/{project_id}/capacity",
                get(applications::project_capacity),
            )
            .route(
                "/v1/projects/{project_id}/capacity:refresh",
                post(applications::refresh_capacity),
            )
            .route(
                "/v1/projects/{project_id}/capacity/observations/{observation_id}",
                get(applications::capacity_observation),
            )
            .route(
                "/v1/projects/{project_id}/provider-account-profiles/{account_profile_id}/availability:override",
                post(applications::override_availability),
            )
            .route(
                "/v1/projects/{project_id}/seat-bindings/{seat_binding_id}/attention",
                post(applications::seat_attention),
            )
            .route(
                "/v1/projects/{project_id}/seat-bindings/{seat_binding_id}/retire",
                post(applications::retire_seat),
            )
            // The successor-ticket contracts. OP-04, OP-05 and OP-06 own the
            // behaviour; the wire vocabulary is fixed here so it is one decision.
            // Each refuses with a typed unavailable until its service is composed.
            .route(
                "/v1/projects/{project_id}/core-team",
                get(applications::core_team),
            )
            .route(
                "/v1/projects/{project_id}/core-team:preview",
                post(applications::preview_core_team),
            )
            .route(
                "/v1/projects/{project_id}/core-team:apply",
                post(applications::apply_core_team),
            )
            // Pure reads of one epic's control plane. Until these existed the
            // only way to observe a seat's native and persona was to call a
            // route that changed something.
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/core-team",
                get(applications::epic_core_team),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/core-team/seats/{seat_binding_id}/occupancies",
                get(applications::epic_hosted_seat_occupancies),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/core-team/seats:materialize",
                post(applications::materialize_core_team),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/core-team/routes:preview",
                post(applications::preview_core_team_route),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/core-team/routes:apply",
                post(applications::apply_core_team_route),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/core-team/launch-intents:supersede",
                post(applications::supersede_core_team_launch_intent),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/core-team/desk-adam:handoff",
                post(applications::hand_off_desk_adam),
            )
            .route(
                "/v1/projects/{project_id}/desk-adams/ad-hoc:open",
                post(applications::open_ad_hoc_desk_adam),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/core-team/seat-claims:preview",
                post(applications::preview_core_team_seat_claim),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/core-team/seat-claims:apply",
                post(applications::apply_core_team_seat_claim),
            )
            .route(
                "/v1/projects/{project_id}/seat-bindings/{seat_binding_id}/messages",
                post(applications::message_hosted_seat),
            )
            .route(
                "/v1/projects/{project_id}/quick-roles",
                get(applications::quick_roles),
            )
            .route(
                "/v1/projects/{project_id}/quick-sessions:ensure",
                post(applications::ensure_quick_session),
            )
            .route(
                "/v1/projects/{project_id}/quick-sessions/{quick_session_id}/promotion:preview",
                post(applications::preview_promotion),
            )
            .route(
                "/v1/projects/{project_id}/quick-sessions/{quick_session_id}/promotion:apply",
                post(applications::apply_promotion),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/roster:upgrade-preview",
                post(applications::preview_roster_upgrade),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/roster:upgrade-apply",
                post(applications::apply_roster_upgrade),
            )
            .route(
                "/v1/projects/{project_id}/advisor-profiles",
                get(applications::advisor_profiles),
            )
            .route(
                "/v1/projects/{project_id}/advisor-profiles:preview",
                post(applications::preview_advisor_profile),
            )
            .route(
                "/v1/projects/{project_id}/advisor-profiles:apply",
                post(applications::apply_advisor_profile),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/advisor-runs:invoke",
                post(applications::invoke_advisor_run),
            )
            .route(
                "/v1/projects/{project_id}/advisor-runs/{advisor_run_id}/settle",
                post(applications::settle_advisor_run),
            )
            .route(
                "/v1/projects/{project_id}/advisor-runs/{advisor_run_id}",
                get(applications::advisor_run),
            )
            .route(
                "/v1/projects/{project_id}/committee-templates",
                get(applications::committee_templates),
            )
            .route(
                "/v1/projects/{project_id}/committee-templates:preview",
                post(applications::preview_committee_template),
            )
            .route(
                "/v1/projects/{project_id}/committee-templates:apply",
                post(applications::apply_committee_template),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/committee-runs:invoke",
                post(applications::invoke_committee_run),
            )
            .route(
                "/v1/projects/{project_id}/committee-runs/{committee_run_id}",
                get(applications::committee_run),
            )
            .route(
                "/v1/projects/{project_id}/committee-runs/{committee_run_id}/artifacts/{evidence_id}",
                get(committee_evidence::committee_artifact),
            )
            .route(
                "/v1/projects/{project_id}/committee-runs/{committee_run_id}/seats/{seat_binding_id}/permissions",
                get(applications::inspect_consultation_permissions),
            )
            .route(
                "/v1/projects/{project_id}/committee-runs/{committee_run_id}/seats/{seat_binding_id}/permissions/{permission_id}",
                post(applications::respond_consultation_permission),
            )
            .route(
                "/v1/projects/{project_id}/committee-runs/{committee_run_id}/seats/{seat_binding_id}/recover",
                post(applications::recover_consultation_seat),
            )
            .route(
                "/v1/projects/{project_id}/committee-runs/{committee_run_id}/seats/{seat_binding_id}/reroute-unmaterialized",
                post(applications::reroute_unmaterialized_consultation_seat),
            )
            .route(
                "/v1/projects/{project_id}/committee-runs/{committee_run_id}/findings:record",
                post(applications::record_committee_findings),
            )
            .route(
                "/v1/projects/{project_id}/committee-runs/{committee_run_id}/settle",
                post(applications::settle_committee_run),
            )
            // ASMA-8282: the planning pair, beside the unchanged Advisor and
            // Committee routes.
            .route(
                "/v1/projects/{project_id}/planning-pair-profiles",
                get(planning_pair::planning_pair_profiles),
            )
            .route(
                "/v1/projects/{project_id}/planning-pair-profiles:preview",
                post(planning_pair::preview_planning_pair_profile),
            )
            .route(
                "/v1/projects/{project_id}/planning-pair-profiles:apply",
                post(planning_pair::apply_planning_pair_profile),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/planning-pair-runs:invoke",
                post(planning_pair::invoke_planning_pair_run),
            )
            .route(
                "/v1/projects/{project_id}/planning-pair-runs/{planning_pair_run_id}",
                get(planning_pair::planning_pair_run),
            )
            .route(
                "/v1/projects/{project_id}/planning-pair-runs/{planning_pair_run_id}/findings:record",
                post(planning_pair::record_planning_pair_finding),
            )
            .route(
                "/v1/projects/{project_id}/planning-pair-runs/{planning_pair_run_id}/clarification:request",
                post(planning_pair::request_planning_pair_clarification),
            )
            .route(
                "/v1/projects/{project_id}/planning-pair-runs/{planning_pair_run_id}/answers:record",
                post(planning_pair::record_planning_pair_answer),
            )
            .route(
                "/v1/projects/{project_id}/planning-pair-runs/{planning_pair_run_id}/disposition:record",
                post(planning_pair::record_planning_pair_disposition),
            )
            .route(
                "/v1/projects/{project_id}/planning-pair-runs/{planning_pair_run_id}/seats/{seat_binding_id}/recover",
                post(planning_pair::recover_planning_pair_seat),
            )
            .route(
                "/v1/projects/{project_id}/completion-profiles",
                get(applications::completion_profiles),
            )
            .route(
                "/v1/projects/{project_id}/completion-profiles:preview",
                post(applications::preview_completion_profile),
            )
            .route(
                "/v1/projects/{project_id}/completion-profiles:apply",
                post(applications::apply_completion_profile),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/completion",
                get(applications::completion),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/completion:advance",
                post(applications::advance_completion),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/completion:remediate",
                post(applications::remediate_completion),
            )
            .route(
                "/v1/projects/{project_id}/provider-account-profiles",
                get(applications::account_profiles),
            )
            .route(
                "/v1/projects/{project_id}/provider-account-profiles:ensure",
                post(applications::ensure_account_profile),
            )
            .route(
                "/v1/projects/{project_id}/provider-account-profiles/{account_profile_id}/settings:amend",
                post(applications::amend_account_profile),
            )
            .route(
                "/v1/projects/{project_id}/provider-quota-states",
                get(applications::provider_quota_states),
            )
            .route(
                "/v1/projects/{project_id}/seat-quota-states",
                get(applications::seat_quota_states),
            )
            .route(
                "/v1/projects/{project_id}/provider-quota-states:record",
                post(applications::record_provider_quota),
            )
            .route(
                "/v1/projects/{project_id}/provider-account-profiles/{account_profile_id}/quota:probe",
                post(applications::probe_provider_quota),
            )
            .route(
                "/v1/projects/{project_id}/epics:preview",
                post(applications::preview_epic),
            )
            .route(
                "/v1/projects/{project_id}/epics:apply",
                post(applications::apply_epic),
            )
            .route(
                "/v1/projects/{project_id}/publication:preview",
                post(applications::preview_publication),
            )
            .route(
                "/v1/projects/{project_id}/publication:attest",
                post(applications::attest_publication),
            )
            .route(
                "/v1/projects/{project_id}/publication/{attestation_id}",
                get(applications::publication_attestation),
            )
            .route(
                "/v1/projects/{project_id}/publication:merge",
                post(applications::merge_publication),
            )
            .route(
                "/v1/projects/{project_id}/backlog/import:preview",
                post(applications::preview_backlog_import),
            )
            .route(
                "/v1/projects/{project_id}/backlog/import:apply",
                post(applications::apply_backlog_import),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}",
                get(applications::read_epic),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/execution:arm",
                post(applications::arm),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/execution:disarm",
                post(applications::disarm),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/scheduler:plan",
                post(applications::plan),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/scheduler:start",
                post(applications::start),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/scheduler:resume",
                post(applications::resume_admissions),
            )
            .route(
                "/v1/projects/{project_id}/team-runs/{team_run_id}/role-slots/{role_slot_id}/admission:adopt",
                post(applications::adopt_team_run_admission),
            )
            .route(
                "/v1/projects/{project_id}/team-runs/{team_run_id}/role-slots/{role_slot_id}/seat",
                post(applications::fill_team_run_seat),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/lifecycle",
                post(applications::lifecycle),
            )
            // The Lead-required control and evidence operations. Every one of them is
            // task-scoped, because that is the grain at which a profile is pinned, a
            // gate is judged and a ticket is linked.
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/context:resolve",
                post(applications::resolve_context),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/gates/{gate_id}/record",
                post(applications::record_gate),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/gates/{gate_id}/rejections:recover",
                post(applications::recover_gate_rejection),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/workflow:recover-phase",
                post(applications::recover_workflow_phase),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/profile-selection",
                post(applications::select_profile),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/team-selection",
                post(applications::select_team),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/account-selection",
                post(applications::select_account),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/ticket:reconcile-plan",
                post(applications::ticket_reconcile_plan),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/worktree-claim:preview",
                post(applications::preview_worktree_claim_correction),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/worktree-claim:apply",
                post(applications::apply_worktree_claim_correction),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/ticket/description:preview",
                post(applications::preview_task_description),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/ticket/description:apply",
                post(applications::apply_task_description),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/ticket:reconcile-apply",
                post(applications::ticket_reconcile_apply),
            )
            // Settling a run is addressed by the run, not by the task: a run is what
            // a runtime holds a session for, and it is the thing being asked about.
            .route(
                "/v1/projects/{project_id}/agent-runs/{agent_run_id}/runtime:settle",
                post(applications::settle_runtime),
            )
            .route(
                "/v1/projects/{project_id}/agent-runs/{agent_run_id}/runtime:abandon",
                post(applications::abandon_run),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/artifacts:record",
                post(artifacts::record_artifact),
            )
            // A *turn* is smaller than a run: settling one closes Kontor's bounded
            // piece of work and leaves the seat's native session live.
            .route(
                "/v1/projects/{project_id}/agent-runs/{agent_run_id}/turns:settle",
                post(applications::settle_turn),
            )
            .route(
                "/v1/projects/{project_id}/agent-runs/{agent_run_id}/turn-correlation:challenge-preview",
                post(applications::preview_turn_correlation_challenge),
            )
            .route(
                "/v1/projects/{project_id}/agent-runs/{agent_run_id}/turn-correlation:challenge-apply",
                post(applications::apply_turn_correlation_challenge),
            )
            .route(
                "/v1/projects/{project_id}/agent-runs/{agent_run_id}/handoffs:attest-late",
                post(applications::attest_late_handoff),
            )
            .route(
                "/v1/projects/{project_id}/agent-runs/{agent_run_id}/successors:replace",
                post(applications::replace_seat),
            )
            .route(
                "/v1/projects/{project_id}/agent-runs/{agent_run_id}/successors:recover",
                post(applications::recover_seat),
            )
            // A declared slot that never got a seat is accounted for by an explicit,
            // authorized waiver — and by nothing else.
            .route(
                "/v1/projects/{project_id}/team-runs/{team_run_id}/role-slots/{role_slot_id}/waivers",
                post(applications::waive_role_slot),
            )
            // Profile detail and validation. Workspace-level, like the catalog they
            // extend: a category resolves to the same bundle in every Realm running
            // this build, so there is no project in the address.
            .route("/v1/catalog/packs", get(applications::profile_packs))
            .route(
                "/v1/catalog/packs:register",
                post(applications::register_pack),
            )
            .route(
                "/v1/catalog/work-profiles/{category}",
                get(applications::work_profile),
            )
            .route(
                "/v1/catalog/work-profiles/{category}/validate",
                post(applications::validate_work_profile),
            )
            // Triggers and intake.
            .route(
                "/v1/projects/{project_id}/triggers:publish",
                post(applications::publish_trigger),
            )
            .route(
                "/v1/projects/{project_id}/triggers/{trigger}/{version}",
                get(applications::trigger),
            )
            .route(
                "/v1/projects/{project_id}/intake:submit",
                post(applications::submit_intake),
            )
            .route(
                "/v1/projects/{project_id}/intake/{receipt_id}",
                get(applications::intake_receipt),
            )
            // Connector specifications, addressed by the connector they map.
            .route(
                "/v1/projects/{project_id}/connectors/{connector}/field-specs",
                get(applications::connector_field_specs),
            )
            .route(
                "/v1/projects/{project_id}/connectors/{connector}/workflow-specs",
                get(applications::connector_workflow_specs),
            )
            .route(
                "/v1/projects/{project_id}/connectors/{connector}/workflow-specs:install",
                post(applications::install_connector_workflow_spec),
            )
            // Conflicts, inbound comments and ownership, all task-scoped: a ticket is
            // linked to a task, and every one of these is a fact about that link.
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/ticket:conflicts",
                get(applications::ticket_conflicts),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/ticket:resolve-conflict",
                post(applications::resolve_ticket_conflict),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/jira:conflicts",
                get(applications::epic_ticket_conflicts),
            )
            .route(
                "/v1/projects/{project_id}/epics/{epic_id}/jira:resolve-conflict",
                post(applications::resolve_epic_ticket_conflict),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/ticket:pull-comments",
                post(applications::pull_ticket_comments),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/ticket:comments",
                get(applications::ticket_comments),
            )
            .route(
                "/v1/projects/{project_id}/tasks/{task_id}/ticket:claim",
                post(applications::claim_ticket),
            )
                // Confirm the application receipt only after the handler
                // answered successfully, and only for these routes: session
                // and memory writes use the same header spelling for their own
                // idempotency domains and must never settle a command receipt
                // whose key merely happens to match.
                .route_layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    complete_application_receipt,
                )),
        )
        .route(
            "/v1/sessions/{agent_run_id}/timeline",
            get(sessions::timeline),
        )
        .route(
            "/v1/sessions/{agent_run_id}/turns/current",
            get(sessions::observe_current_turn),
        )
        .route("/v1/sessions/{agent_run_id}/stream", get(sessions::stream))
        .route(
            "/v1/sessions/{agent_run_id}/messages",
            post(sessions::send_message),
        )
        .route("/v1/sessions/{agent_run_id}/messages:reconcile", post(sessions::reconcile_message_delivery))
        .route("/v1/sessions/{agent_run_id}/messages/proof", get(sessions::message_proof))
        .route(
            "/v1/sessions/{agent_run_id}/permissions/{request_id}",
            post(sessions::respond_permission),
        )
        .route(
            "/v1/sessions/{agent_run_id}/compact",
            post(sessions::compact),
        )
        .route(
            "/v1/context-policy/preview",
            post(control::context_policy_preview),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            authenticate,
        ))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// The generated contract document.
///
/// It is behind the same authentication as every other route: the document names
/// every route and every shape, and a Realm does not owe that to an unauthenticated
/// caller.
async fn openapi_document(
    State(state): State<ApiState>,
    caller: Caller,
) -> Result<Json<utoipa::openapi::OpenApi>, ApiError> {
    caller.require(&state, CallerCapability::Observer)?;
    Ok(Json(openapi::document()))
}
