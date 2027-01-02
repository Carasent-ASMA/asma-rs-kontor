//! The generated contract artefacts are the ones this crate serves.
//!
//! The operator console does not hand-write wire interfaces. It generates its
//! TypeScript types from `contract/openapi.json`, and its transcript renderer is
//! held to `contract/session-kinds.json` (KON-MVP-17). That is only safe while
//! both files *are* what this crate serves, so this suite pins them.
//!
//! A DTO that gains, loses or renames a field fails here until the document is
//! regenerated and the console's types are regenerated with it — which is what
//! stops a console from compiling against a contract the realm stopped serving.
//!
//! Regenerate with:
//!
//! ```text
//! KONTOR_UPDATE_CONTRACT=1 cargo test -p kontor-api --test openapi_contract
//! pnpm --filter kontor-console generate:api
//! ```

use std::path::PathBuf;

use kontor_runtime::timeline::SessionEventKind;

/// The environment variable that turns these assertions into a regeneration.
const UPDATE: &str = "KONTOR_UPDATE_CONTRACT";

#[test]
fn private_host_route_carriers_are_absent_from_the_public_contract() {
    let contract = std::fs::read_to_string(contract_path("openapi.json")).unwrap();
    for private in [
        "ResolvedRoute",
        "StoredLaunchRoute",
        "native_alias",
        "host_route_hash",
    ] {
        assert!(
            !contract.contains(private),
            "private launch data leaked into the public contract: {private}"
        );
    }
}

/// Where the generated contract document is committed.
fn contract_path(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("contract")
        .join(file)
}

/// Where the console's generated test fixtures are committed.
///
/// The session vocabulary is a fixture of the console's own suite, so it is
/// generated straight into it: a fixture the console imports directly needs no
/// path out of its package and no Node type definitions to read.
fn console_fixture_path(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/console/src/test")
        .join(file)
}

/// Assert one generated artefact is unchanged, or regenerate it.
fn pin(path: PathBuf, rendered: &str) {
    if std::env::var_os(UPDATE).is_some() {
        std::fs::write(&path, rendered).expect("the contract artefact can be written");
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        panic!(
            "{} is missing; regenerate it with {UPDATE}=1",
            path.display()
        )
    });
    assert_eq!(
        committed,
        rendered,
        "{} no longer matches what this crate serves; regenerate it with {UPDATE}=1 \
         and regenerate the console's types with it",
        path.display()
    );
}

/// The document as it is written to disk: pretty, newline-terminated, stable.
fn rendered_document() -> String {
    let document = kontor_api::openapi::document();
    let mut text =
        serde_json::to_string_pretty(&document).expect("the contract document serializes");
    text.push('\n');
    text
}

/// Every kind of thing that can happen inside a session.
///
/// The match is exhaustive on purpose: a new variant fails to compile here
/// rather than quietly going missing from the console's transcript, which is
/// exactly the failure a subscription that filters is not allowed to have.
fn every_session_kind() -> Vec<SessionEventKind> {
    let all = [
        SessionEventKind::Message,
        SessionEventKind::ToolCall,
        SessionEventKind::PermissionRequest,
        SessionEventKind::PermissionResolved,
        SessionEventKind::StateChange,
        SessionEventKind::Log,
    ];
    for kind in all {
        match kind {
            SessionEventKind::Message
            | SessionEventKind::ToolCall
            | SessionEventKind::PermissionRequest
            | SessionEventKind::PermissionResolved
            | SessionEventKind::StateChange
            | SessionEventKind::Log => {}
        }
    }
    all.to_vec()
}

#[test]
fn the_committed_contract_document_is_the_one_this_crate_serves() {
    let rendered = rendered_document();
    let document: serde_json::Value = serde_json::from_str(&rendered).unwrap();
    let mut ids = std::collections::HashSet::new();
    for path in document["paths"].as_object().unwrap().values() {
        for operation in path.as_object().unwrap().values() {
            if let Some(id) = operation["operationId"].as_str() {
                assert!(ids.insert(id), "duplicate OpenAPI operationId {id}");
            }
        }
    }
    pin(contract_path("openapi.json"), &rendered);
}

#[test]
fn the_committed_session_vocabulary_is_the_one_this_crate_subscribes_to() {
    let mut text = serde_json::to_string_pretty(&every_session_kind())
        .expect("the session vocabulary serializes");
    text.push('\n');
    pin(console_fixture_path("session-kinds.json"), &text);
}

#[test]
fn the_contract_document_names_every_route_the_router_exposes() {
    // The console's client is written against these paths. utoipa derives them
    // from the handlers, so a route that loses its `#[utoipa::path]` — and would
    // therefore vanish from the console's generated types without any compile
    // error — is caught here instead of at runtime.
    let document = kontor_api::openapi::document();
    let paths: Vec<&str> = document.paths.paths.keys().map(String::as_str).collect();
    for expected in [
        "/v1/health",
        "/v1/realm",
        "/v1/runs/{agent_run_id}",
        "/v1/runtime-bindings",
        "/v1/work-catalog/status",
        "/v1/work-catalog/sources",
        "/v1/work-catalog/entries",
        "/v1/work-catalog/native/status",
        "/v1/work-catalog/native/inventory",
        "/v1/projects/{project_id}/tasks/{task_id}",
        "/v1/projects/{project_id}/tasks/{task_id}/operational-gaps:record",
        "/v1/events",
        "/v1/sessions/{agent_run_id}/timeline",
        "/v1/sessions/{agent_run_id}/stream",
        "/v1/sessions/{agent_run_id}/messages",
        "/v1/sessions/{agent_run_id}/permissions/{request_id}",
    ] {
        assert!(
            paths.contains(&expected),
            "the contract document no longer describes {expected}, which the console calls"
        );
    }
}

#[test]
fn experience_contract_exposes_closed_typed_documents_and_frozen_readbacks() {
    use kontor_core::{id::CanonicalDocument, memory::ExperienceMemoryV1};
    use serde_json::{Value, json};
    let document = serde_json::to_value(kontor_api::openapi::document()).unwrap();
    let schemas = &document["components"]["schemas"];
    let fixture: Value = serde_json::from_str(include_str!(
        "../../kontor-core/tests/fixtures/experience-v1.json"
    ))
    .unwrap();
    let typed =
        ExperienceMemoryV1::from_document(&CanonicalDocument::from_value(&fixture).unwrap())
            .unwrap();
    let serialized = serde_json::to_value(typed).unwrap();
    let actual_fields: Vec<_> = serialized.as_object().unwrap().keys().collect();
    let contract_fields: Vec<_> = schemas["ExperienceMemoryV1"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(
        actual_fields, contract_fields,
        "the public schema must describe the domain fixture exactly"
    );
    assert_eq!(schemas["ExperienceMemoryV1"]["additionalProperties"], false);
    assert_eq!(
        schemas["ExperienceKind"]["enum"],
        json!(["experience", "lesson", "mental_model"])
    );
    assert_eq!(schemas["ProjectionPolicy"]["default"], "local_only");
    assert_eq!(schemas["EvidenceRef"]["oneOf"].as_array().unwrap().len(), 3);
    assert_eq!(
        schemas["RecallMetadata"]["properties"]["block_bytes"]["maximum"],
        32768
    );
    assert_eq!(
        schemas["RecallMetadata"]["properties"]["identities"]["maxItems"],
        8
    );
    for (wrapper, field, inner) in [
        ("ExperienceProposal", "document", "ExperienceMemoryV1"),
        (
            "ExperienceProposalResponse",
            "revision",
            "ExperienceRevision",
        ),
        ("RecallResponse", "recall", "RecalledMemory"),
        ("ProjectionResponse", "projection", "ProjectionReadback"),
        ("ProjectionPreviewResponse", "preview", "ProjectionPreview"),
    ] {
        assert_eq!(
            schemas[wrapper]["properties"][field]["$ref"],
            format!("#/components/schemas/{inner}")
        );
    }
    for (route, method, response) in [
        ("experiences:propose", "post", "ExperienceProposalResponse"),
        ("recall:preview", "post", "RecallResponse"),
        ("projection:preview", "get", "ProjectionPreviewResponse"),
        (
            "experiences:classify",
            "get",
            "ExperienceClassificationResponse",
        ),
    ] {
        assert_eq!(
            document["paths"][format!("/v1/projects/{{project_id}}/memory/{route}")][method]["responses"]
                ["200"]["content"]["application/json"]["schema"]["$ref"],
            format!("#/components/schemas/{response}")
        );
    }
}

/// ASMA-8514: the run lookup, the binding census and the gap write are all in
/// the generated contract, with the identities and the typed state they promise.
#[test]
fn the_run_lookup_census_and_gap_surface_is_in_the_contract() {
    let document = serde_json::to_value(kontor_api::openapi::document()).unwrap();
    let run = &document["components"]["schemas"]["RunDto"]["properties"];
    assert!(run["task_id"].is_object(), "run-get names its task");
    assert!(run["epic_id"].is_object(), "run-get names its epic");

    let census = &document["components"]["schemas"]["BindingCensusItemDto"]["properties"];
    for field in [
        "binding_id",
        "agent_run_id",
        "task_id",
        "epic_id",
        "native_id",
        "state",
    ] {
        assert!(census[field].is_object(), "the census carries {field}");
    }
    assert_eq!(
        document["components"]["schemas"]["NativeBindingStateDto"]["enum"],
        serde_json::json!(["attached", "detached", "retired"])
    );

    let gap = &document["components"]["schemas"]["RecordOperationalGapRequest"]["properties"];
    for field in [
        "gap_id",
        "failure_class",
        "intended_operation",
        "checkpoint",
        "fallback_action",
        "owner",
    ] {
        assert!(gap[field].is_object(), "the gap request carries {field}");
    }
    assert_eq!(
        document["paths"]["/v1/runtime-bindings"]["get"]["responses"]["200"]["content"]["application/json"]
            ["schema"]["$ref"],
        "#/components/schemas/SnapshotDto_BindingCensusDto"
    );
}
