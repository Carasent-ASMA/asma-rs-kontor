//! The Paseo transport: one seam, two dispatch shapes, bounded and quiet.
//!
//! The adapter never runs a process and never frames a protocol message itself.
//! It builds a [`PaseoCommand`] or a [`PaseoRpc`], hands it to a
//! [`PaseoTransport`], and reads back JSON. That seam earns its keep three times
//! over, exactly as AO's does:
//!
//! * the contract suite can prove a refusal produced **zero** calls, which is a
//!   claim about the wire that no amount of return-value checking can make;
//! * "a lost acknowledgement must not cause a second `agent run`" becomes a
//!   count over a recorded ledger instead of an inference;
//! * a fault can be injected *after* the fixture-side effect committed, which is
//!   the one ordering that matters for confirmation-unknown.
//!
//! # The session socket
//!
//! [`PaseoLiveTransport`] speaks the live session protocol at
//! `ws://127.0.0.1:6767/ws`:
//!
//! 1. connect, then send exactly one `hello` carrying
//!    [`PASEO_WS_PROTOCOL_VERSION`] and the client capabilities, with no client
//!    application version;
//! 2. wait for the daemon's pushed `status/server_info` and gate on it — no
//!    operational request is written before that push agrees with both pins;
//! 3. wrap every request as `{"type":"session","message":{…}}`, and accept an
//!    answer only when its `requestId` *and* its response type are the exact
//!    pair the request declared;
//! 4. route `agent_stream` and `agent.timeline.replacement` frames by exact
//!    `payload.agentId` into a bounded per-agent queue, because they are never
//!    anybody's answer.
//!
//! One reader task owns the socket's read half and demultiplexes; writes are
//! serialized behind the connection lock. A reconnect throws away pending
//! correlation and buffered frames and re-gates from a fresh push, because a
//! request issued before a disconnect is not answered by a daemon that has
//! since restarted.
//!
//! # Secrets
//!
//! Paseo accepts a remote password only inside its `--host` URI, so the
//! complete host target is a credential. It lives in a [`SecretString`] owned by
//! the live transport and is appended immediately before dispatch. It is not a
//! field of [`PaseoCommand`], so it cannot reach a ledger, a checkpoint, an
//! error payload or a fixture — not because every call site remembers to redact
//! it, but because no call site is ever handed it.
//!
//! # No shell, ever
//!
//! Every command is an argv array. There is no string that a title, a path or a
//! prompt is interpolated into, so a hostile display name is an argument and
//! never a second command.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use kontor_core::DomainError;
use kontor_core::id::ExternalId;
use kontor_core::spec::{ModelRung, SeatAutonomy};
use kontor_runtime::adapter::{ConsultationRouteProvenance, RuntimeError, RuntimeResult};
use secrecy::{ExposeSecret, SecretString};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::wire::{
    MAX_FRAME_BYTES, MAX_OUTPUT_BYTES, MAX_STREAM_QUEUE, PASEO_CAP_SELECTIVE_AGENT_TIMELINE,
    PASEO_CAP_TIMELINE_REPLACEMENT_INVALIDATION, PASEO_CLIENT_TYPE, PASEO_WS_PROTOCOL_VERSION,
    PaseoDirection, PaseoProjection, PaseoServerInfo, PaseoTimelineCursor,
};

/// The JSON flag every lifecycle command carries.
const JSON_FLAG: &str = "--json";

/// The environment variable Paseo reads the caller agent from.
///
/// Kontor launches top-level into an explicitly attested workspace and never
/// sets this variable. It remains here only for the optional command-level
/// contract used by callers that deliberately request native parentage.
const PARENT_AGENT_ENV: &str = "PASEO_AGENT_ID";

/// Paseo's provider-specific spelling of one [`SeatAutonomy`].
///
/// `paseo agent run --mode` is explicitly provider-specific. The same policy
/// therefore cannot be translated before the selected provider is known:
/// Codex, for example, accepts `auto-review` and `full-access`, while Claude
/// accepts `auto`, `bypassPermissions` and `plan`.
///
/// The mapping is exhaustive and fails closed when a provider cannot express
/// an advisory seat. Falling back to a generic spelling is not harmless: Paseo
/// 0.4.0 rejects `default` for Codex before creating the agent, which left every
/// replacement verifier permanently queued.
pub(crate) fn paseo_mode(
    provider: &str,
    autonomy: SeatAutonomy,
) -> RuntimeResult<Option<&'static str>> {
    match autonomy {
        SeatAutonomy::Supervised => permission_mode(provider),
        SeatAutonomy::Bounded => match built_in_provider(provider) {
            "claude" => Ok(Some("bypassPermissions")),
            "codex" => Ok(Some("full-access")),
            "copilot" => Ok(Some("allow-all")),
            "cursor" => Ok(Some("agent")),
            "opencode" => Ok(Some("build")),
            "pi" => Ok(None),
            "omp" => Ok(Some("full")),
            other => Err(RuntimeError::PermissionModeUnsupported {
                provider: other.to_owned(),
            }),
        },
        SeatAutonomy::Advisory => match built_in_provider(provider) {
            // Cursor is deliberately absent: `consultation_permission_mode`
            // refuses it on measured behaviour — its ACP runtime permits shell
            // writes in `plan` and shell *and* file writes in `ask`. A mode
            // label is not a permission boundary, and delivery must not claim
            // the containment consultation already refuses to claim.
            "claude" | "opencode" => Ok(Some("plan")),
            "copilot" => Ok(Some(
                "https://agentclientprotocol.com/protocol/session-modes#plan",
            )),
            other => Err(RuntimeError::PermissionModeUnsupported {
                provider: other.to_owned(),
            }),
        },
    }
}

/// The explicit supervised mode Paseo exposes for each delivery provider.
///
/// Kontor pins this explicitly because an omitted mode delegates authority to
/// a mutable provider default (including Claude's `default` / Always Ask). The
/// [`paseo_mode`] selects this branch for supervised seats and the readback path
/// uses the same function, so launch and verification cannot disagree.
pub(crate) fn permission_mode(provider: &str) -> RuntimeResult<Option<&'static str>> {
    match built_in_provider(provider) {
        "claude" => Ok(Some("auto")),
        "codex" => Ok(Some("auto-review")),
        "copilot" => Ok(Some(
            "https://agentclientprotocol.com/protocol/session-modes#agent",
        )),
        // Cursor has an `ask` mode and it is *not* an asking posture: the same
        // measured finding that keeps cursor out of consultation records file
        // and shell writes proceeding under it. Refused until Paseo exposes an
        // attested permission boundary for cursor, rather than mapped to a
        // label that would report a guarantee nothing enforces.
        "opencode" => Ok(Some("build")),
        "pi" => Ok(None),
        "omp" => Ok(Some("full")),
        _ => Err(RuntimeError::PermissionModeUnsupported {
            provider: provider.to_owned(),
        }),
    }
}

/// The Claude creation restriction every contained consultation-family seat
/// gets: the file-reading tools and tool discovery, and every write, shell,
/// delegation, skill, plan transition and user prompt denied.
fn claude_contained_tools() -> serde_json::Value {
    serde_json::json!({
        "allowedTools": ["Read", "Glob", "Grep", "ToolSearch"],
        "disallowedTools": ["Bash", "Write", "Edit", "NotebookEdit", "Agent", "Task", "Skill", "EnterPlanMode", "ExitPlanMode", "AskUserQuestion"]
    })
}

/// The provider-native contained mode used by ordinary consultation seats.
///
/// Cursor is deliberately absent. Mode names and provider metadata are not
/// evidence of containment: Cursor describes `plan` as read-only and `ask` as
/// lacking edits or command execution, but its ACP runtime permits shell writes
/// in both modes (and file writes in `ask`). Kontor cannot sandbox an
/// already-launched Paseo agent, so Cursor remains refused until Paseo exposes
/// and attests an enforced non-mutating execution boundary.
pub(crate) fn consultation_permission_mode(provider: &str) -> RuntimeResult<Option<&'static str>> {
    match built_in_provider(provider) {
        // Plan mode requires an ExitPlanMode approval instead of a finding.
        // The composed PreToolUse guard owns consultation containment.
        "claude" => Ok(Some("default")),
        "codex" => Ok(Some("auto-review")),
        // Providers without a proven contained mode remain fail-closed here.
        other => Err(RuntimeError::PermissionModeUnsupported {
            provider: other.to_owned(),
        }),
    }
}

/// Resolve permission from the exact immutable policy, independently of route lineage.
/// Profile-only historical evidence never supplies a permission grant.
pub(crate) fn consultation_route_permission_mode(
    rung: &ModelRung,
    provenance: &ConsultationRouteProvenance,
) -> RuntimeResult<Option<&'static str>> {
    consultation_route_permission_for_provider(rung, provenance, &rung.provider.0)
}

pub(crate) fn consultation_route_permission_for_provider(
    rung: &ModelRung,
    provenance: &ConsultationRouteProvenance,
    working_provider: &str,
) -> RuntimeResult<Option<&'static str>> {
    let provider = built_in_provider(working_provider);
    if matches!(provider, "cursor" | "opencode")
        || matches!(built_in_provider(&rung.provider.0), "cursor" | "opencode")
    {
        let authorized_source = provenance.is_fleet_configuration()
            || (provenance.legacy_recovery && provenance.is_operator_accepted_recovery());
        let pinned = provenance.permission_policy_hash.as_ref();
        if authorized_source
            && (!provenance.is_fleet_configuration() || pinned == Some(&provenance.evidence_hash))
            && pinned.is_some_and(|hash| {
                provenance
                    .fleet_permissions
                    .as_ref()
                    .is_some_and(|permissions| permissions.permits(hash, rung))
            })
        {
            return if matches!(provider, "cursor" | "opencode") {
                Ok(Some("plan"))
            } else {
                consultation_permission_mode(working_provider)
            };
        }
        return Err(RuntimeError::PermissionModeUnsupported {
            provider: rung.provider.0.clone(),
        });
    }
    consultation_permission_mode(working_provider)
}

/// The built-in Paseo provider an id resolves to.
///
/// A second account for the same provider is an ordinary `agents.providers`
/// entry that `extends` a built-in one, so `codex-b` and `codex-a` are
/// two provider ids over one harness. The mode tables above are keyed by the
/// built-in because the mode vocabulary belongs to the harness, not to the
/// account; `--provider` still carries the full id, which is what selects the
/// account's own credential home.
///
/// The derivation is a prefix match against the built-in set, not a split on
/// the last `-`: `deepseek-harness` is an `acp` provider whose id contains a
/// hyphen and whose harness is not `deepseek`. No built-in is a prefix of
/// another, so the match is unique, and an id that resolves to no built-in is
/// returned unchanged so the callers above still fail closed on it.
///
/// A Paseo provider id matches `^[a-z][a-z0-9-]*$`, so a colon cannot appear in
/// one: the `codex:team` spelling the fleet policy uses for an account is a
/// label, never a provider id.
// One normalization vocabulary; account/route authority remains exact policy data.
pub(crate) use kontor_fleet::provider_family as built_in_provider;

// ---------------------------------------------------------------------------
// CLI commands
// ---------------------------------------------------------------------------

/// Everything one read-only review session is created from.
#[derive(Debug)]
pub struct ReviewCreate<'a> {
    /// The correlation id of this request.
    pub request_id: String,
    /// The workspace that shows the session.
    pub workspace_id: &'a str,
    /// The folder the session starts in and may read.
    pub room: &'a str,
    /// The Paseo provider id.
    pub provider: &'a str,
    /// The model id inside that provider.
    pub model: &'a str,
    /// The reasoning effort, when the model takes one.
    pub effort: Option<&'a str>,
    /// The visible title.
    pub title: &'a str,
    /// Plain labels. A review session carries no credential and no Kontor scope.
    pub labels: &'a BTreeMap<String, String>,
    /// The whole assignment.
    pub prompt: &'a str,
}

/// Whether review sessions on this provider can be limited to reading files.
///
/// This asks [`review_containment`], so there is only one list of providers.
#[must_use]
pub fn review_containment_supported(provider: &str) -> bool {
    review_containment(provider).is_ok()
}

/// The mode and provider options that leave a review session nothing but
/// reading files in its own folder.
///
/// The session gets no command line, no writing tool, no network tool and no
/// MCP server, so there is no login it could use. What the harness would ask a
/// person about, such as a file outside the folder, is refused by the
/// `toolPolicy` the caller sends with these options. A provider that is not
/// listed has not been proved and is refused: Codex, for one, keeps a shell
/// that can read the whole disk.
fn review_containment(provider: &str) -> RuntimeResult<(&'static str, serde_json::Value)> {
    match built_in_provider(provider) {
        "claude" => Ok((
            "default",
            serde_json::json!({
                "extraArgs": {
                    "tools": "Read,Glob,Grep",
                    // No personal instructions, plugins or helpers of the user.
                    "safe-mode": null,
                    "strict-mcp-config": null,
                    // Personal hooks and a silent change of model stay out.
                    "settings": "{\"disableAllHooks\":true,\"switchModelsOnFlag\":false}",
                },
                "disallowedTools": [
                    "Bash", "Write", "Edit", "NotebookEdit", "WebFetch", "WebSearch",
                    "Agent", "Task", "Skill", "AskUserQuestion", "mcp__paseo"
                ],
            }),
        )),
        // The last matching rule wins and keys are written in alphabetical
        // order, so `*` is read first. Every other tool is named too, because
        // the user's own settings may allow it by name. `edit` covers every
        // tool that writes a file.
        "opencode" => Ok((
            "build",
            serde_json::json!({ "permission": {
                "*": "deny",
                "bash": "deny",
                "edit": "deny",
                "external_directory": "deny",
                "glob": "allow",
                "grep": "allow",
                "list": "allow",
                "lsp": "deny",
                "question": "deny",
                "read": "allow",
                "skill": "deny",
                "task": "deny",
                "todowrite": "deny",
                "webfetch": "deny",
                "websearch": "deny",
            }}),
        )),
        _ => Err(RuntimeError::PermissionModeUnsupported {
            provider: provider.to_owned(),
        }),
    }
}

/// Everything one delivery `create_agent_request` is built from.
///
/// A struct rather than fourteen positional arguments, because the digest below
/// covers all of them and a call site that silently passed the wrong one for the
/// right type is precisely what that digest exists to catch.
#[derive(Debug, Clone, Copy)]
pub struct DeliveryCreate<'a> {
    /// The correlation id for this attempt. Deliberately outside the digest: it
    /// differs per attempt, and a retry must still recognise the agent the first
    /// attempt may have created.
    pub request_id: &'a str,
    /// The native place the seat is created in.
    pub workspace_id: &'a str,
    /// The seat's canonical worktree.
    pub canonical_cwd: &'a str,
    /// The frozen route.
    pub model_rung: &'a ModelRung,
    /// Private binding from Kontor's durable launch intent.
    pub resolved_route: Option<&'a kontor_core::launch_route::ResolvedRoute>,
    /// The declared posture.
    pub autonomy: SeatAutonomy,
    /// The visible seat title.
    pub title: &'a str,
    /// The seat labels, before the launch-intent digest is added.
    pub labels: &'a BTreeMap<String, String>,
    /// The ticket's declared floor relaxations.
    pub allowances: &'a [crate::posture::PermissionAllowance],
    /// The seat's MCP surface, when the daemon composes one.
    pub seat_mcp: Option<&'a crate::seat_mcp::SeatMcp>,
    /// The serve profile that surface runs under.
    pub serve_profile: &'a str,
    /// The Kontor session binding.
    pub binding_id: &'a str,
    /// The agent run.
    pub agent_run_id: &'a str,
    /// The role slot.
    pub role_slot_id: &'a str,
    /// The first turn, carried on the create itself.
    pub prompt: &'a str,
    /// Whether this daemon journals keyed creation with a durable lifecycle.
    ///
    /// When true the create is `agent.create.request` with the launch key and
    /// a caller-supplied native id. When false it keeps the legacy
    /// `create_agent_request` shape proven against daemons that do not
    /// advertise the lifecycle.
    pub idempotent: bool,
}

/// One built delivery create, with the labels a census must match.
#[derive(Debug, Clone)]
pub struct DeliveryCreateRequest {
    /// The request to send.
    pub rpc: PaseoRpc,
    /// The exact labels the created agent will carry, digest included.
    pub labels: BTreeMap<String, String>,
    /// The launch-intent digest, for the reconciliation claim.
    pub intent_digest: String,
    /// The deterministic client message id the first turn carries.
    pub client_message_id: String,
    /// The launch key this create is journaled under, when the daemon can
    /// journal one.
    pub idempotency_key: Option<String>,
}

/// One Paseo CLI invocation, as an argv array.
///
/// `argv` never contains `--host`: the live transport appends it. The
/// constructors below are the only way to build one, so no call site can invent
/// an unversioned subcommand or forget `--json`.
#[derive(Clone, PartialEq, Eq)]
pub struct PaseoCommand {
    argv: Vec<String>,
    /// The final positional argument, when the subcommand takes one.
    ///
    /// Held apart from `argv` because it has to be written **last**, after the
    /// transport has appended its own `--host`. A trailing positional placed
    /// while the command is being built ends up in front of that flag, and
    /// everything after the `--` terminator is a positional — so the host target
    /// would arrive as two more prompt words and the CLI would refuse the whole
    /// invocation. A live Grade-A launch caught exactly that.
    trailing: Option<String>,
    /// Every argv element that came from outside this adapter.
    ///
    /// Recorded separately because "is this argument flag-shaped?" is only a
    /// question about foreign values. Scanning the whole argv instead would
    /// refuse `--background --workspace`, where one flag legitimately follows
    /// another.
    values: Vec<String>,
    route: String,
    env: Vec<(String, String)>,
    mutates: bool,
}

impl std::fmt::Debug for PaseoCommand {
    /// `--env` values are redacted, and that is the whole reason this is written
    /// out rather than derived: those arguments carry a seat's entire rendered
    /// configuration, and a derived `Debug` would put it in the first `{:?}`
    /// anybody reaches for. The flag itself stays visible — the shape of a
    /// command is useful in a diagnostic; its payload is not.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut argv = Vec::with_capacity(self.argv.len());
        let mut redact_next = false;
        for part in &self.argv {
            if std::mem::take(&mut redact_next) {
                argv.push("<redacted>".to_owned());
                continue;
            }
            if part == "--env" {
                redact_next = true;
            }
            argv.push(part.clone());
        }
        let values = &self.values;
        formatter
            .debug_struct("PaseoCommand")
            .field("argv", &argv)
            .field("trailing", &self.trailing)
            .field("values", &values)
            .field("route", &self.route)
            .field(
                "env_names",
                &self.env.iter().map(|(name, _)| name).collect::<Vec<_>>(),
            )
            .field("mutates", &self.mutates)
            .finish()
    }
}

impl PaseoCommand {
    /// `paseo --version --json`.
    ///
    /// Paseo prints the bare version string for this one, not JSON, so its
    /// answer is read as text. See [`PaseoOutput::version`].
    #[must_use]
    pub fn version() -> Self {
        Self::read(Argv::new(&["--version"]), "version".to_owned())
    }

    /// `paseo workspace create --isolation local --path … --project … --title …`.
    ///
    /// `--isolation local` is what registers the *existing* task worktree rather
    /// than asking Paseo to provision one of its own, which would put the role
    /// in a tree Kontor never prepared.
    ///
    /// There is no `--label`: Kontor therefore stores the native workspace id
    /// in its own durable binding rather than exposing machine identity here.
    #[must_use]
    pub fn workspace_create(canonical_cwd: &str, project_id: &str, title: &str) -> Self {
        Self::mutate(
            Argv::new(&["workspace", "create", "--isolation", "local"])
                .option("--path", canonical_cwd)
                .option("--project", project_id)
                .option("--title", title),
            "workspace create".to_owned(),
        )
    }

    /// `paseo workspace archive {id}`.
    #[must_use]
    pub fn workspace_archive(workspace_id: &str) -> Self {
        Self::mutate(
            Argv::new(&["workspace", "archive"]).value(workspace_id),
            format!("workspace archive {workspace_id}"),
        )
    }

    /// `paseo agent run --background --workspace … --cwd … --title … --label … {prompt}`.
    ///
    /// Both `--workspace` and `--cwd` travel. Either alone is a hierarchy that
    /// can be right by accident: a workspace id with no directory would let
    /// Paseo pick one, and a directory with no workspace id would place the
    /// agent wherever that path currently resolves.
    ///
    /// The prompt is the trailing **positional** argument, which is Paseo's
    /// shape (`paseo agent run [options] <prompt>`); there is no `--prompt`.
    ///
    /// `--provider` is mandatory on this release.
    ///
    /// `--mode` carries the seat's declared [`SeatAutonomy`]. It is always sent,
    /// never omitted for the supervised case: omitting it would leave the
    /// authority a seat runs under to whatever the runtime happens to default to,
    /// which is how every seat came to ask about every tool call in the first
    /// place. Kontor declaring `default` and Paseo choosing `default` look the
    /// same on the wire and are not the same thing — only one of them is a
    /// decision.
    // The arity is the CLI's own: each parameter is one flag `paseo agent run`
    // takes, in the order it takes them. Bundling them into a struct would hide
    // exactly the mapping this function exists to make checkable.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_run(
        workspace_id: &str,
        canonical_cwd: &str,
        model_rung: &ModelRung,
        autonomy: SeatAutonomy,
        title: &str,
        labels: &BTreeMap<String, String>,
        caller_agent_id: Option<&str>,
        prompt: &str,
    ) -> RuntimeResult<Self> {
        let mode = paseo_mode(model_rung.provider.0.as_str(), autonomy)?;
        Self::agent_run_with_mode(
            workspace_id,
            canonical_cwd,
            model_rung,
            title,
            labels,
            caller_agent_id,
            prompt,
            mode,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn agent_run_with_mode(
        workspace_id: &str,
        canonical_cwd: &str,
        model_rung: &ModelRung,
        title: &str,
        labels: &BTreeMap<String, String>,
        caller_agent_id: Option<&str>,
        prompt: &str,
        permission_mode: Option<&str>,
    ) -> RuntimeResult<Self> {
        let mut argv = Argv::new(&["agent", "run", "--background"])
            .option("--workspace", workspace_id)
            .option("--cwd", canonical_cwd)
            .option("--provider", &model_rung.provider.0)
            .option("--model", &model_rung.model.0);
        if let Some(permission_mode) = permission_mode {
            argv = argv.option("--mode", permission_mode);
        }
        if let Some(effort) = model_rung.effort {
            argv = argv.option("--thinking", effort.as_str());
        }
        let mut argv = argv.option("--title", title);
        for (key, value) in labels {
            argv = argv.option("--label", &format!("{key}={value}"));
        }
        // Everything Paseo parses as a flag is already behind us, so the prompt
        // is positional and terminates the option list.
        argv = argv.trailing(prompt);
        let mut command = Self::mutate(argv, "agent run".to_owned());
        if let Some(caller_agent_id) = caller_agent_id {
            command
                .env
                .push((PARENT_AGENT_ENV.to_owned(), caller_agent_id.to_owned()));
        }
        Ok(command)
    }

    /// `paseo agent update {id} --label …` — the adoption write, and nothing else.
    ///
    /// Note there is no `--mode` here: Paseo's `agent update` takes a name, a
    /// thinking option and labels, and nothing that changes authority. A seat's
    /// autonomy is therefore fixed at launch, which is the honest shape — it is
    /// part of what the launch was admitted as, not a dial to turn afterwards.
    #[must_use]
    pub fn agent_update_labels(agent_id: &str, labels: &BTreeMap<String, String>) -> Self {
        Self::agent_update(agent_id, None, labels)
    }

    /// `paseo agent update {id} --name {title} --label …` repairs display and
    /// correlation projection without changing provider, model or authority.
    #[must_use]
    pub fn agent_update(
        agent_id: &str,
        title: Option<&str>,
        labels: &BTreeMap<String, String>,
    ) -> Self {
        let mut argv = Argv::new(&["agent", "update"]).value(agent_id);
        if let Some(title) = title {
            argv = argv.option("--name", title);
        }
        for (key, value) in labels {
            argv = argv.option("--label", &format!("{key}={value}"));
        }
        Self::mutate(argv, format!("agent update {agent_id}"))
    }

    /// `paseo agent reload {id}` — a process restart for a closed agent, and
    /// never a way to simulate a new turn or a compaction.
    #[must_use]
    pub fn agent_reload(agent_id: &str) -> Self {
        Self::mutate(
            Argv::new(&["agent", "reload"]).value(agent_id),
            format!("agent reload {agent_id}"),
        )
    }

    /// `paseo agent stop {id}`.
    #[must_use]
    pub fn agent_stop(agent_id: &str) -> Self {
        Self::mutate(
            Argv::new(&["agent", "stop"]).value(agent_id),
            format!("agent stop {agent_id}"),
        )
    }

    /// `paseo agent archive {id}` — explicit retirement of a role session.
    #[must_use]
    pub fn agent_archive(agent_id: &str) -> Self {
        Self::mutate(
            Argv::new(&["agent", "archive"]).value(agent_id),
            format!("agent archive {agent_id}"),
        )
    }

    /// The option half of the argv, without `--host` and without the trailing
    /// positional.
    #[must_use]
    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    /// The final positional argument, when this command has one.
    ///
    /// A transport writes it after every flag it appends of its own, preceded by
    /// `--` so a value beginning with a dash is that value and not an option.
    #[must_use]
    pub fn trailing(&self) -> Option<&str> {
        self.trailing.as_deref()
    }

    /// The complete argv a dispatch produces, `--host` aside.
    ///
    /// Only for evidence and assertions; the live transport builds the real one
    /// itself because it alone holds the host target.
    #[must_use]
    pub fn dispatched_argv(&self) -> Vec<String> {
        let mut argv = self.argv.clone();
        if let Some(trailing) = &self.trailing {
            argv.push("--".to_owned());
            argv.push(trailing.clone());
        }
        argv
    }

    /// The environment the child process is given.
    #[must_use]
    pub fn env(&self) -> &[(String, String)] {
        &self.env
    }

    /// The ledger key the contract suite counts calls by.
    ///
    /// Subcommand and addressed id only. A title, a path, a label value and a
    /// prompt are all absent by construction, so an assertion about the wire can
    /// never accidentally quote the operator's work — and neither can a log line
    /// that prints one of these.
    #[must_use]
    pub fn route(&self) -> &str {
        &self.route
    }

    /// Whether this command can change Paseo.
    #[must_use]
    pub const fn mutates(&self) -> bool {
        self.mutates
    }

    /// The visible title this command sets, if it sets one.
    ///
    /// Narrow on purpose, and deliberately not part of [`PaseoCommand::route`].
    /// The route omits every foreign value so a ledger assertion can never
    /// quote an operator's prompt; a container's *title* is a different thing.
    /// It is the name humans read in the runtime, it is Kontor's to decide from
    /// its own scope, and a contract that could not assert it would let the one
    /// visible half of a placement drift unnoticed — which is exactly how a
    /// workspace ends up named after a node id.
    #[must_use]
    pub fn title(&self) -> Option<&str> {
        self.argv
            .iter()
            .position(|argument| argument == "--title" || argument == "--name")
            .and_then(|flag| self.argv.get(flag + 1))
            .map(String::as_str)
    }

    /// Refuse a foreign value that would be read as a flag.
    ///
    /// Paseo ids, paths and titles are foreign strings. One beginning with `-`
    /// lands in argv as an option rather than as the value it was meant to be,
    /// which is the argv analogue of interpolating an id into a URL path: a
    /// workspace id of `--force` is not a workspace at all.
    ///
    /// The trailing prompt is exempt, because it is positional and this adapter
    /// puts `--` in front of it.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Domain`] for an empty value and for one that
    /// starts with `-`.
    pub fn ensure_dispatchable(&self) -> RuntimeResult<()> {
        for value in &self.values {
            if value.is_empty() {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    "PaseoCommand",
                    "carries an empty argument",
                )));
            }
            if value.starts_with('-') {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    "PaseoCommand",
                    "carries a value that would be read as another option",
                )));
            }
        }
        Ok(())
    }

    fn read(argv: Argv, route: String) -> Self {
        Self::build(argv, route, false)
    }

    fn mutate(argv: Argv, route: String) -> Self {
        Self::build(argv, route, true)
    }

    fn build(argv: Argv, route: String, mutates: bool) -> Self {
        let Argv {
            mut argv,
            values,
            trailing,
        } = argv;
        argv.push(JSON_FLAG.to_owned());
        Self {
            argv,
            values,
            trailing,
            route,
            env: Vec::new(),
            mutates,
        }
    }
}

/// An argv under construction, keeping trusted words and foreign values apart.
struct Argv {
    argv: Vec<String>,
    values: Vec<String>,
    trailing: Option<String>,
}

impl Argv {
    /// Start from literal subcommand words and flags this adapter wrote itself.
    fn new(parts: &[&str]) -> Self {
        Self {
            argv: parts.iter().map(|part| (*part).to_owned()).collect(),
            values: Vec::new(),
            trailing: None,
        }
    }

    /// Append one foreign value as a positional argument.
    fn value(mut self, value: &str) -> Self {
        self.argv.push(value.to_owned());
        self.values.push(value.to_owned());
        self
    }

    /// Append one flag and its foreign value.
    fn option(mut self, flag: &str, value: &str) -> Self {
        self.argv.push(flag.to_owned());
        self.value(value)
    }

    /// The final positional argument, placed after `--`.
    fn trailing(mut self, value: &str) -> Self {
        self.trailing = Some(value.to_owned());
        self
    }
}

/// One CLI answer.
#[derive(Clone, PartialEq, Eq)]
pub struct PaseoOutput {
    /// The process exit status.
    pub status: i32,
    /// Standard output, already bounded.
    pub stdout: String,
    /// Standard error, already bounded. It is never returned verbatim; only
    /// closed, validated refusals may be derived from it.
    stderr: String,
}

impl fmt::Debug for PaseoOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PaseoOutput")
            .field("status", &self.status)
            .field("stdout", &"<redacted>")
            .field("stderr", &"<redacted>")
            .finish()
    }
}

impl PaseoOutput {
    /// Build an answer.
    #[must_use]
    pub const fn new(status: i32, stdout: String) -> Self {
        Self {
            status,
            stdout,
            stderr: String::new(),
        }
    }

    /// Build an answer with a bounded stderr stream.
    #[must_use]
    pub const fn with_stderr(status: i32, stdout: String, stderr: String) -> Self {
        Self {
            status,
            stdout,
            stderr,
        }
    }

    /// The JSON of a successful invocation, deserialized.
    ///
    /// A non-zero exit is either a closed, validated native refusal or a
    /// [`RuntimeError::Transport`] naming only that fact. Paseo's stderr can
    /// quote a prompt, a path or the host URI it was given, so arbitrary text
    /// is never read into a refusal.
    ///
    /// # Errors
    /// * [`RuntimeError::CallerAgentNotFound`] — Paseo's validated missing-
    ///   caller refusal.
    /// * [`RuntimeError::Transport`] — every other non-zero exit.
    /// * [`RuntimeError::Domain`] — output that is not the pinned 0.8.0 shape,
    ///   which includes output that is not JSON at all.
    pub fn parse<T: serde::de::DeserializeOwned>(&self, subject: &'static str) -> RuntimeResult<T> {
        self.succeeded()?;
        serde_json::from_str(self.json_body()).map_err(|_| {
            RuntimeError::Domain(DomainError::invalid(
                subject,
                "is not the Paseo 0.8.0 JSON this adapter is pinned to",
            ))
        })
    }

    /// The JSON document inside `--json` output.
    ///
    /// The CLI can write operator chatter to **stdout** ahead of the payload — a
    /// launch prints `Using workspace wks_…` before its object — so the stream
    /// is "a notice, then JSON" rather than JSON. Parsing from the first opening
    /// brace is the smallest thing that reads the document Paseo meant to send
    /// without inventing a tolerance for anything else: a body that is not JSON
    /// from there on still fails, and the notice never reaches a DTO.
    fn json_body(&self) -> &str {
        let start = self.stdout.find(['{', '[']).unwrap_or(self.stdout.len());
        self.stdout.get(start..).unwrap_or_default()
    }

    /// The bare version string `paseo --version --json` prints.
    ///
    /// Text rather than JSON, because that is what the CLI actually writes: the
    /// root `--version` flag short-circuits the formatter.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Transport`] for a non-zero exit.
    pub fn version(&self) -> RuntimeResult<String> {
        self.succeeded()?;
        Ok(self.stdout.trim().to_owned())
    }

    fn succeeded(&self) -> RuntimeResult<()> {
        if self.status == 0 {
            return Ok(());
        }
        if let Some(caller_agent_id) =
            caller_agent_not_found(&self.stdout).or_else(|| caller_agent_not_found(&self.stderr))
        {
            return Err(RuntimeError::CallerAgentNotFound { caller_agent_id });
        }
        Err(RuntimeError::Transport {
            rule: "runtime refused the command",
        })
    }
}

/// Extract only Paseo's closed missing-caller refusal from an untrusted stream.
///
/// No other text crosses the boundary. In particular the surrounding line is
/// discarded because Paseo diagnostics can also contain its credential-bearing
/// host URI, the task path or prompt text.
fn caller_agent_not_found(stream: &str) -> Option<ExternalId> {
    const PREFIX: &str = "Caller agent ";
    const SUFFIX: &str = " not found";
    let after = stream.split_once(PREFIX)?.1;
    let candidate = after.split_once(SUFFIX)?.0.trim();
    if candidate.is_empty() || candidate.len() > 128 {
        return None;
    }
    ExternalId::parse(candidate).ok()
}

// ---------------------------------------------------------------------------
// Session protocol requests
// ---------------------------------------------------------------------------

/// One session-protocol request, with the exact response type that answers it.
///
/// `request_id` is the correlation key and `response_type` is the other half of
/// it. Neither alone is enough on a multiplexed socket: an answer matched by
/// arrival order is an answer about somebody else's agent, and an answer matched
/// by id alone accepts an `rpc_error` — or any other frame the daemon chose to
/// stamp with that id — as the readback a placement rule is about to be decided
/// from.
#[derive(Clone)]
pub struct PaseoRpc {
    /// The session message, ready to be wrapped in the `session` envelope.
    pub message: serde_json::Value,
    /// The inbound message type, for the ledger.
    pub request_type: &'static str,
    /// The exact outbound message type that answers it.
    pub response_type: &'static str,
    /// The request correlation id.
    pub request_id: String,
    /// Whether this request can change Paseo.
    pub mutates: bool,
    /// Agent-process environment held outside the ordinary message so Debug,
    /// fixtures, ledgers and checkpoints can never observe its values.
    secret_env: BTreeMap<String, SecretString>,
}

impl fmt::Debug for PaseoRpc {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PaseoRpc")
            .field("request_type", &self.request_type)
            .field("response_type", &self.response_type)
            .field("request_id", &self.request_id)
            .field("mutates", &self.mutates)
            .field(
                "secret_env_names",
                &self.secret_env.keys().collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl PartialEq for PaseoRpc {
    fn eq(&self, other: &Self) -> bool {
        self.message == other.message
            && self.request_type == other.request_type
            && self.response_type == other.response_type
            && self.request_id == other.request_id
            && self.mutates == other.mutates
            && self.secret_env.len() == other.secret_env.len()
            && self.secret_env.iter().all(|(name, value)| {
                other
                    .secret_env
                    .get(name)
                    .is_some_and(|other| value.expose_secret() == other.expose_secret())
            })
    }
}

impl Eq for PaseoRpc {}

impl PaseoRpc {
    /// `daemon.get_status.request` — the correlated version readback.
    #[must_use]
    pub fn daemon_status(request_id: String) -> Self {
        Self::read(
            "daemon.get_status.request",
            "daemon.get_status.response",
            request_id,
            serde_json::json!({}),
        )
    }

    /// `plugin.rpc.invoke.request` for ZeroSub's `zerosub.state` read
    /// (Paseo 0.11, ZeroSub 1.2): its Claude/Codex accounts and which
    /// provider ids it routes. Read-only, so no other plugin method is exposed.
    #[must_use]
    pub fn zerosub_state(request_id: String) -> Self {
        Self::read(
            "plugin.rpc.invoke.request",
            "plugin.rpc.invoke.response",
            request_id,
            serde_json::json!({ "pluginId": "zerosub", "method": "zerosub.state", "input": {} }),
        )
    }

    /// `project.list.request`.
    #[must_use]
    pub fn project_list(request_id: String) -> Self {
        Self::read(
            "project.list.request",
            "project.list.response",
            request_id,
            serde_json::json!({}),
        )
    }

    /// `project.add.request`, keyed by the durable command id.
    ///
    ///
    /// The request id *is* the command id, so a redelivery of the same intent
    /// carries the same correlation and cannot be mistaken for a second one.
    #[must_use]
    pub fn project_add(request_id: String, cwd: &str) -> Self {
        Self::mutate(
            "project.add.request",
            "project.add.response",
            request_id,
            // `cwd`, and only `cwd`. The 0.2.5 spelling was `path` with a
            // `name`, and the 0.3.1 probe found it accepts neither: the qualified
            // daemon answered `path` with "Unknown request, try
            // upgrading the daemon", because the inbound schema is
            // `{type, cwd, requestId}` and a message that misses it never
            // reaches a handler. There is no name field at all — the daemon
            // derives a project's display name from the directory, which is why
            // `prepare_project` reports drift instead of setting one.
            serde_json::json!({ "cwd": cwd }),
        )
    }

    /// `project.rename.request`, available only when the exact daemon
    /// connection satisfies [`PaseoServerInfo::supports_project_rename`].
    #[must_use]
    pub fn project_rename(request_id: String, project_id: &str, custom_name: &str) -> Self {
        Self::mutate(
            "project.rename.request",
            "project.rename.response",
            request_id,
            serde_json::json!({
                "projectId": project_id,
                "customName": custom_name,
            }),
        )
    }

    /// `project.remove.request`, addressed by exact durable project id.
    ///
    /// The id and nothing else. Paseo will remove a project selected by a
    /// display name or a path just as willingly, and both are values several
    /// projects on one host can share — which is precisely the mistake this
    /// shape exists to make unrepresentable.
    ///
    /// Available only when the exact connection advertises
    /// [`crate::wire::PaseoFeature::ProjectRemove`]; the caller checks, because
    /// a command shape cannot refuse.
    #[must_use]
    pub fn project_remove(request_id: String, project_id: &str) -> Self {
        Self::mutate(
            "project.remove.request",
            "project.remove.response",
            request_id,
            serde_json::json!({ "projectId": project_id }),
        )
    }

    /// `fetch_workspaces_request`, narrowed to one project and one bounded page.
    ///
    /// Paseo has no fetch-one-workspace request; the authoritative readback of a
    /// single workspace is this list plus an exact-id select, which is why the
    /// filter and the page bound are not optional here.
    #[must_use]
    pub fn workspace_list(
        request_id: String,
        project_id: &str,
        limit: u32,
        cursor: Option<&str>,
    ) -> Self {
        let mut page = serde_json::json!({ "limit": limit });
        if let Some(cursor) = cursor {
            page["cursor"] = serde_json::json!(cursor);
        }
        Self::read(
            "fetch_workspaces_request",
            "fetch_workspaces_response",
            request_id,
            serde_json::json!({
                "filter": { "projectId": project_id },
                "page": page,
            }),
        )
    }

    /// `fetch_workspaces_request` for the host-wide directory census.
    ///
    /// No project filter: the headless census must see every workspace,
    /// including the ones outside every governed project. The daemon returns
    /// project metadata on each workspace, and the first page also carries
    /// projects whose workspace list is empty.
    #[must_use]
    pub fn workspace_census_page(request_id: String, limit: u32, cursor: Option<&str>) -> Self {
        let mut page = serde_json::json!({ "limit": limit });
        if let Some(cursor) = cursor {
            page["cursor"] = serde_json::json!(cursor);
        }
        Self::read(
            "fetch_workspaces_request",
            "fetch_workspaces_response",
            request_id,
            serde_json::json!({ "page": page }),
        )
    }

    /// Read terminals in one exact workspace and directory; both selectors are required.
    #[must_use]
    pub fn workspace_terminals(request_id: String, workspace_id: &str, cwd: &str) -> Self {
        Self::read(
            "list_terminals_request",
            "list_terminals_response",
            request_id,
            serde_json::json!({"workspaceId": workspace_id, "cwd": cwd}),
        )
    }

    /// Read setup activity before retiring a workspace.
    #[must_use]
    pub fn workspace_setup_status(request_id: String, workspace_id: &str) -> Self {
        Self::read(
            "workspace_setup_status_request",
            "workspace_setup_status_response",
            request_id,
            serde_json::json!({"workspaceId": workspace_id}),
        )
    }

    /// Read script activity before retiring a workspace.
    #[must_use]
    pub fn workspace_scripts(request_id: String, workspace_id: &str) -> Self {
        Self::read(
            "workspace.script.list.request",
            "workspace.script.list.response",
            request_id,
            serde_json::json!({"workspaceId": workspace_id}),
        )
    }

    /// One `create_agent_request` that is the whole delivery launch.
    ///
    /// # Why one stage and not two
    ///
    /// An earlier design created the seat with no prompt, then sent the first
    /// turn separately so that acceptance of that turn could be the proof the
    /// posture applied. That proof was never real — the permission was dropped
    /// before it reached the provider — and with the daemon now reporting
    /// `providerOptionsApplied` on the agent itself, the turn proves nothing the
    /// snapshot does not already say. Two effects to reconcile instead of one is
    /// then pure hazard: a create that lands and a prompt that does not leaves a
    /// seat that exists, is bound to nothing, and has no instructions.
    ///
    /// So the create carries the permission, the MCP surface, the prompt and its
    /// deterministic message id together. It either happened or it did not, and
    /// the launch-intent digest says which.
    ///
    /// # Errors
    /// Propagates the renderer's own refusal when the provider cannot express
    /// the declared posture. The posture is rendered *here*, once, so no caller
    /// can supply a mode and a permission block that disagree.
    pub fn delivery_agent_create(
        parts: DeliveryCreate<'_>,
    ) -> RuntimeResult<DeliveryCreateRequest> {
        crate::launch_route::validate(parts.model_rung, parts.resolved_route)?;
        let native = crate::launch_route::native_rung(parts.model_rung, parts.resolved_route);
        let provider = crate::launch_route::family(parts.model_rung, parts.resolved_route);
        let posture = crate::posture::render_posture(provider, parts.autonomy, parts.allowances)?;

        // Derived from the launch, never generated: a retry must ask about the
        // same message the first attempt sent. Runtime binding ids are UUIDv7,
        // so the echoed clientMessageId is also a canonical Kontor MessageId
        // that can durably correlate settlement of this first turn.
        let client_message_id = parts.binding_id.to_owned();

        // The envelope is the one `PaseoRpc::agent_create` already uses against
        // the live daemon: `initialPrompt` and `labels` are siblings of `config`,
        // not fields inside it, and the answer arrives as a `status` frame. The
        // session config carries what belongs to the session — route, title,
        // mode, provider options, MCP surface.
        let mut config = serde_json::json!({
            "provider": native.provider.0,
            "cwd": parts.canonical_cwd,
            "model": native.model.0,
            "title": parts.title,
        });
        if let Some(mode) = posture.mode {
            config["modeId"] = serde_json::json!(mode);
        }
        if let Some(effort) = parts.model_rung.effort {
            config["thinkingOptionId"] = serde_json::json!(effort.as_str());
        }
        if let Some(permission) = posture.permission.clone() {
            config["providerOptions"] = serde_json::json!({ "permission": permission });
        }
        if let Some(seat) = parts.seat_mcp {
            config["mcpServers"] = seat.server_config(parts.serve_profile);
        }

        // The digest covers the message about to be sent, not a subset of it, so
        // a field added to the create is covered the day it is added. The
        // correlation id is written by the constructor afterwards and is
        // deliberately outside: it differs per attempt, and a retry has to
        // recognise the agent the first attempt made.
        let mut message = serde_json::json!({
            "workspaceId": parts.workspace_id,
            "config": config,
            "initialPrompt": parts.prompt,
            "clientMessageId": client_message_id,
        });

        let digest_input = parts.resolved_route.map(|route| {
            serde_json::json!({
                "launch": message, "resolved_route": route,
            })
        });
        let digest = crate::posture::LaunchIntent {
            binding_id: parts.binding_id,
            agent_run_id: parts.agent_run_id,
            workspace_id: parts.workspace_id,
            role_slot_id: parts.role_slot_id,
            config: digest_input.as_ref().unwrap_or(&message),
            prompt: parts.prompt,
            client_message_id: &client_message_id,
        }
        .digest()
        .to_string();

        let mut labels = parts.labels.clone();
        labels.insert(crate::wire::label::LAUNCH_INTENT.to_owned(), digest.clone());
        if let Some(route) = parts.resolved_route {
            let proof = crate::launch_route::delivery_digest(
                parts.binding_id,
                parts.role_slot_id,
                &digest,
                &crate::launch_route::digest(route)?,
            );
            labels.insert(
                crate::wire::label::DELIVERY_ROUTE.to_owned(),
                proof.to_string(),
            );
        }
        message["labels"] = serde_json::json!(labels);

        // Keyed creation is added *after* the digest on purpose. The key and the
        // caller-supplied id are the same launch identity every attempt uses,
        // so they must not make the intent label differ between an attempt on a
        // lifecycle daemon and one on a legacy daemon; a census that matched
        // less would stop recognising this launch's own prior effect.
        let idempotency_key = parts.idempotent.then(|| parts.binding_id.to_owned());
        if let Some(key) = &idempotency_key {
            message["idempotencyKey"] = serde_json::json!(key);
            // The contract for a keyed creation accepts the caller's native id.
            // Using the launch's own binding id means a retry can address the
            // very agent the first attempt may have made, without a census.
            message["agentId"] = serde_json::json!(parts.binding_id);
        }
        let (request_type, response_type) = if idempotency_key.is_some() {
            ("agent.create.request", "agent.create.response")
        } else {
            ("create_agent_request", "status")
        };

        Ok(DeliveryCreateRequest {
            rpc: Self::mutate(
                request_type,
                response_type,
                parts.request_id.to_owned(),
                message,
            ),
            labels,
            intent_digest: digest,
            client_message_id,
            idempotency_key,
        })
    }

    /// `workspace.create.request` for the room of one review.
    ///
    /// Paseo starts every session in its workspace's folder and ignores another
    /// folder in the create request, so a room needs a workspace of its own.
    #[must_use]
    pub fn review_room_create(
        request_id: String,
        project_id: &str,
        folder: &str,
        title: &str,
    ) -> Self {
        Self::mutate(
            "workspace.create.request",
            "workspace.create.response",
            request_id,
            serde_json::json!({
                "title": title,
                "source": { "kind": "directory", "path": folder, "projectId": project_id },
            }),
        )
    }

    /// `create_agent_request` for one read-only review session.
    ///
    /// # Errors
    /// Refuses a provider whose containment has not been proved.
    pub fn review_agent_create(parts: ReviewCreate<'_>) -> RuntimeResult<Self> {
        let (mode, options) = review_containment(parts.provider)?;
        let mut config = serde_json::json!({
            "provider": parts.provider,
            "cwd": parts.room,
            "model": parts.model,
            "title": parts.title,
            "modeId": mode,
            "providerOptions": options,
            "toolPolicy": { "preapproved": [], "unmatched": "deny" },
        });
        if let Some(effort) = parts.effort {
            config["thinkingOptionId"] = serde_json::json!(effort);
        }
        Ok(Self::mutate(
            "create_agent_request",
            "status",
            parts.request_id,
            serde_json::json!({
                "config": config,
                "workspaceId": parts.workspace_id,
                "initialPrompt": parts.prompt,
                "labels": parts.labels,
            }),
        ))
    }

    /// Move an existing review chat. The target gets exactly the same containment
    /// as a fresh review on that provider. A busy chat must refuse, never queue.
    ///
    /// # Errors
    /// Refuses an unqualified provider before constructing a request.
    pub fn review_provider_switch(
        request_id: String,
        agent: &str,
        message_id: &str,
        provider: &str,
        model: &str,
        effort: Option<&str>,
        text: &str,
    ) -> RuntimeResult<Self> {
        let (mode, options) = review_containment(provider)?;
        Ok(Self::mutate(
            "agent.provider.switch.request",
            "agent.provider.switch.response",
            request_id,
            serde_json::json!({
                "agentId":agent,"messageId":message_id,"provider":provider,"model":model,
                "modeId":mode,"providerOptions":options,"thinkingOptionId":effort,"text":text,
            }),
        ))
    }

    /// Change only the model on the expected account, without creating a new turn.
    #[must_use]
    pub fn review_model(request_id: String, agent: &str, provider: &str, model: &str) -> Self {
        Self::mutate(
            "set_agent_model_request",
            "set_agent_model_response",
            request_id,
            serde_json::json!({"agentId":agent,"expectedProvider":provider,"modelId":model}),
        )
    }

    /// `creation.subscribe.request` — the durable snapshot for one launch key.
    ///
    /// Available only on a daemon that advertises the creation lifecycle. The
    /// request is a read: it returns what the journal recorded, and never
    /// starts or repeats a creation.
    #[must_use]
    pub fn creation_subscribe(request_id: String, idempotency_key: &str) -> Self {
        Self::read(
            "creation.subscribe.request",
            "creation.subscribe.response",
            request_id,
            serde_json::json!({
                "kind": "agent",
                "idempotencyKey": idempotency_key,
                "subscribe": false,
            }),
        )
    }

    /// `fetch_agents_request`, narrowed by exact labels and one bounded page.
    #[must_use]
    pub fn agent_list(
        request_id: String,
        labels: &BTreeMap<String, String>,
        include_archived: bool,
        limit: u32,
        cursor: Option<&str>,
    ) -> Self {
        let mut page = serde_json::json!({ "limit": limit });
        if let Some(cursor) = cursor {
            page["cursor"] = serde_json::json!(cursor);
        }
        let mut filter = serde_json::json!({ "includeArchived": include_archived });
        if !labels.is_empty() {
            filter["labels"] = serde_json::json!(labels);
        }
        Self::read(
            "fetch_agents_request",
            "fetch_agents_response",
            request_id,
            serde_json::json!({ "filter": filter, "page": page }),
        )
    }

    /// `fetch_agent_request` — the authoritative readback by exact id.
    #[must_use]
    pub fn agent_fetch(request_id: String, agent_id: &str) -> Self {
        Self::read(
            "fetch_agent_request",
            "fetch_agent_response",
            request_id,
            serde_json::json!({ "agentId": agent_id }),
        )
    }

    /// `create_agent_request` for one provenance-validated consultation seat.
    ///
    /// The scoped credential travels in the daemon session frame's `env`
    /// object. It is deliberately absent from both the CLI process environment
    /// and argv: the short-lived CLI does not own the agent process, while argv
    /// would expose the value to process inspection.
    #[allow(clippy::too_many_arguments)]
    pub fn consultation_agent_create(
        request_id: String,
        workspace_id: &str,
        canonical_cwd: &str,
        model_rung: &ModelRung,
        route_provenance: &ConsultationRouteProvenance,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        credential: &str,
    ) -> RuntimeResult<Self> {
        Self::consultation_agent_create_bound(
            request_id,
            workspace_id,
            canonical_cwd,
            model_rung,
            route_provenance,
            title,
            labels,
            prompt,
            credential,
            None,
        )
    }

    /// Create from a private frozen binding while checking permissions on the logical slot.
    ///
    /// # Errors
    /// A mismatched binding or unsupported permission mode refuses before transport.
    #[allow(clippy::too_many_arguments)]
    pub fn consultation_agent_create_bound(
        request_id: String,
        workspace_id: &str,
        canonical_cwd: &str,
        model_rung: &ModelRung,
        route_provenance: &ConsultationRouteProvenance,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        credential: &str,
        resolved_route: Option<&kontor_core::launch_route::ResolvedRoute>,
    ) -> RuntimeResult<Self> {
        crate::launch_route::validate(model_rung, resolved_route)?;
        let family = crate::launch_route::family(model_rung, resolved_route);
        let mode =
            consultation_route_permission_for_provider(model_rung, route_provenance, family)?;
        let prompt = format!(
            "{prompt}\nThis is a consultation, not an implementation planning session. Use file-reading tools to inspect evidence. Discover the injected Kontor tools with ToolSearch when necessary, read your consultation aggregate, and submit your own finding through its scoped MCP tool. The MCP process receives your credential automatically; do not read or print it. Do not request plan approval or delegate the review."
        );
        let mut request = Self::scoped_seat_agent_create(
            request_id,
            workspace_id,
            canonical_cwd,
            model_rung,
            title,
            labels,
            &prompt,
            credential,
            mode,
        )?;
        let provider = built_in_provider(family);
        if provider == "claude" {
            request.message["config"]["providerOptions"] = claude_contained_tools();
        } else if provider == "codex" {
            request.message["config"]["providerOptions"] = serde_json::json!({
                "sandbox_mode": "read-only", "approval_policy": "never"
            });
        }
        crate::launch_route::bind_rpc(&mut request, resolved_route);
        Ok(request)
    }

    /// `create_agent_request` for one planning pair member (ASMA-8282 D-3).
    ///
    /// Only a provider whose closed member surface Kontor composes is
    /// constructible, and today that is Claude alone: its default mode under
    /// the composed member guard, with the contained file-reading tools and
    /// every write, shell, delegation and plan transition denied at creation.
    /// Every other provider is refused here, before a frame exists, and is
    /// never substituted or launched under the consultation surface. The
    /// credential travels only in the frame's secret environment.
    #[allow(clippy::too_many_arguments)]
    pub fn planning_pair_member_agent_create(
        request_id: String,
        workspace_id: &str,
        canonical_cwd: &str,
        model_rung: &ModelRung,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        credential: &str,
    ) -> RuntimeResult<Self> {
        if built_in_provider(&model_rung.provider.0) != "claude" {
            return Err(RuntimeError::PermissionModeUnsupported {
                provider: model_rung.provider.0.clone(),
            });
        }
        let mut request = Self::scoped_seat_agent_create(
            request_id,
            workspace_id,
            canonical_cwd,
            model_rung,
            title,
            labels,
            prompt,
            credential,
            Some("default"),
        )?;
        request.message["config"]["providerOptions"] = claude_contained_tools();
        Ok(request)
    }

    /// Inject a planning pair member's credential-scoped MCP under its closed
    /// serve profile, and preapprove exactly the domain's three member
    /// operations, generated from the one member surface list.
    pub fn with_planning_pair_member_mcp(&mut self, seat: &crate::seat_mcp::SeatMcp) {
        self.message["config"]["mcpServers"] =
            seat.server_config(crate::seat_mcp::SeatKind::PlanningPairMember.serve_profile());
        self.message["config"]["toolPolicy"] = serde_json::json!({
            "preapproved": kontor_core::planning_pair::MEMBER_MCP_TOOLS
                .iter()
                .map(|tool| serde_json::json!({"kind": "mcp", "server": "kontor", "tool": tool}))
                .collect::<Vec<_>>()
        });
    }

    /// Inject the credential-scoped consultation MCP and approve only its four
    /// registry operations through Paseo's exact tool-policy contract.
    pub fn with_consultation_mcp(&mut self, seat: &crate::seat_mcp::SeatMcp) {
        self.message["config"]["mcpServers"] =
            seat.server_config(crate::seat_mcp::SeatKind::Consultation.serve_profile());
        self.message["config"]["toolPolicy"] = serde_json::json!({"preapproved": [
            {"kind":"mcp", "server":"kontor", "tool":"kontor_advisor_run_get"},
            {"kind":"mcp", "server":"kontor", "tool":"kontor_advisor_run_settle"},
            {"kind":"mcp", "server":"kontor", "tool":"kontor_committee_run_get"},
            {"kind":"mcp", "server":"kontor", "tool":"kontor_committee_findings_record"}
        ]});
    }

    /// Inject the existing identity-scoped leadership profile for every hosted
    /// provider. This contains no credential: the MCP child inherits the seat's
    /// secret environment from the session frame, never shared configuration.
    pub fn with_leadership_mcp(&mut self, seat: &crate::seat_mcp::SeatMcp) {
        self.message["config"]["mcpServers"] =
            seat.server_config(crate::seat_mcp::SeatKind::Leadership.serve_profile());
        self.message["config"]["toolPolicy"] = serde_json::json!({"preapproved": [
            {"kind":"mcp", "server":"kontor", "tool":"kontor_completion_get"},
            {"kind":"mcp", "server":"kontor", "tool":"kontor_completion_remediate"},
            {"kind":"mcp", "server":"kontor", "tool":"kontor_open_questions_list"},
            {"kind":"mcp", "server":"kontor", "tool":"kontor_open_question_record"},
            {"kind":"mcp", "server":"kontor", "tool":"kontor_committee_permissions_inspect"},
            {"kind":"mcp", "server":"kontor", "tool":"kontor_committee_permission_respond"}
        ]});
    }

    /// `create_agent_request` for one persistent hosted leadership seat. The
    /// credential uses the same secret-only frame channel as consultation
    /// credentials.
    /// The durable persona uses Paseo's creation-only `config.systemPrompt`;
    /// `initialPrompt` remains the first bounded handoff.
    ///
    /// The posture is *rendered*, not just spelled as a mode. Until ASMA-8193
    /// this called [`paseo_mode`] with a hardcoded
    /// [`SeatAutonomy::Supervised`], which had two consequences: a leadership
    /// seat could not be configured at all, and — because only
    /// [`render_posture`](crate::posture::render_posture) emits the
    /// `permission` block — an OpenCode LSA was created with **no**
    /// `DESTRUCTIVE_BASH_DENIES` floor, since the block is the only place that
    /// floor is written. Going through the same renderer the delivery path uses
    /// gives a leadership seat both halves at once, and means a seat's `--mode`
    /// and its permission block are two uses of one evaluation rather than two
    /// evaluations that must be kept in step.
    #[allow(clippy::too_many_arguments)]
    pub fn hosted_seat_agent_create(
        request_id: String,
        workspace_id: &str,
        canonical_cwd: &str,
        model_rung: &ModelRung,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        role_prompt: Option<&str>,
        credential: &str,
        autonomy: SeatAutonomy,
    ) -> RuntimeResult<Self> {
        // No allowances: a bounded relaxation of the floor is a per-task
        // operator declaration, and a persistent leadership seat is not scoped
        // to one task. The floor applies to it whole.
        let posture =
            crate::posture::render_posture(model_rung.provider.0.as_str(), autonomy, &[])?;
        let mut request = Self::scoped_seat_agent_create(
            request_id,
            workspace_id,
            canonical_cwd,
            model_rung,
            title,
            labels,
            prompt,
            credential,
            posture.mode,
        )?;
        if let Some(permission) = posture.permission {
            request.message["config"]["providerOptions"] =
                serde_json::json!({ "permission": permission });
        }
        if let Some(role_prompt) = role_prompt {
            request.message["config"]["systemPrompt"] = serde_json::json!(role_prompt);
        }
        Ok(request)
    }

    /// Create from the exact private route retained by the hosted launch intent.
    ///
    /// # Errors
    /// Unsupported or contradictory bindings and permission modes refuse.
    #[allow(clippy::too_many_arguments)]
    pub fn hosted_seat_agent_create_bound(
        request_id: String,
        workspace_id: &str,
        canonical_cwd: &str,
        model_rung: &ModelRung,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        role_prompt: Option<&str>,
        credential: &str,
        autonomy: SeatAutonomy,
        resolved_route: Option<&kontor_core::launch_route::ResolvedRoute>,
    ) -> RuntimeResult<Self> {
        crate::launch_route::validate(model_rung, resolved_route)?;
        let family = crate::launch_route::family_rung(model_rung, resolved_route);
        let mut request = Self::hosted_seat_agent_create(
            request_id,
            workspace_id,
            canonical_cwd,
            &family,
            title,
            labels,
            prompt,
            role_prompt,
            credential,
            autonomy,
        )?;
        crate::launch_route::bind_rpc(&mut request, resolved_route);
        Ok(request)
    }

    #[allow(clippy::too_many_arguments)]
    fn scoped_seat_agent_create(
        request_id: String,
        workspace_id: &str,
        canonical_cwd: &str,
        model_rung: &ModelRung,
        title: &str,
        labels: &BTreeMap<String, String>,
        prompt: &str,
        credential: &str,
        mode: Option<&str>,
    ) -> RuntimeResult<Self> {
        let mut config = serde_json::json!({
            "provider": model_rung.provider.0,
            "cwd": canonical_cwd,
            "model": model_rung.model.0,
            "title": title,
        });
        if let Some(mode) = mode {
            config["modeId"] = serde_json::json!(mode);
        }
        if let Some(effort) = model_rung.effort {
            config["thinkingOptionId"] = serde_json::json!(effort.as_str());
        }
        let mut request = Self::mutate(
            "create_agent_request",
            "status",
            request_id,
            serde_json::json!({
                "config": config,
                "workspaceId": workspace_id,
                "initialPrompt": prompt,
                "labels": labels,
            }),
        );
        request.secret_env.insert(
            "KONTOR_AUTH".to_owned(),
            SecretString::from(credential.to_owned()),
        );
        Ok(request)
    }

    /// `fetch_agent_timeline_request` under one projection and direction.
    ///
    /// The projection is a parameter rather than a constant so the recorded
    /// suite can prove what `projected` costs; every production call site passes
    /// [`PaseoProjection::Canonical`].
    #[must_use]
    pub fn timeline_fetch(
        request_id: String,
        agent_id: &str,
        projection: PaseoProjection,
        direction: PaseoDirection,
        cursor: Option<&PaseoTimelineCursor>,
        limit: u32,
    ) -> Self {
        let mut message = serde_json::json!({
            "agentId": agent_id,
            "projection": projection.as_str(),
            "direction": direction.as_str(),
            "limit": limit,
        });
        if let Some(cursor) = cursor {
            message["cursor"] = serde_json::json!({
                "epoch": cursor.epoch,
                "seq": cursor.seq,
            });
        }
        Self::read(
            "fetch_agent_timeline_request",
            "fetch_agent_timeline_response",
            request_id,
            message,
        )
    }

    /// `agent.timeline.set_subscription.request` — narrow the live stream.
    ///
    /// The whole subscribed set travels on every call, because that is what the
    /// request means: it *replaces* this connection's set rather than adding to
    /// it.
    #[must_use]
    pub fn timeline_subscribe(request_id: String, agent_ids: &[String]) -> Self {
        Self::read(
            "agent.timeline.set_subscription.request",
            "agent.timeline.set_subscription.response",
            request_id,
            serde_json::json!({ "agentIds": agent_ids }),
        )
    }

    /// `archive_agent_request` for one exact agent.
    ///
    /// Compensation for a seat that was created and could not be proved. Sent
    /// over the same socket as the create so the archive is correlated the same
    /// way, rather than reaching for a second surface mid-failure.
    #[must_use]
    pub fn agent_archive(request_id: String, agent_id: &str) -> Self {
        Self::mutate(
            "archive_agent_request",
            "status",
            request_id,
            serde_json::json!({ "agentId": agent_id }),
        )
    }

    /// `send_agent_message_request` with the caller's own message id.
    #[must_use]
    pub fn send_message(request_id: String, agent_id: &str, message_id: &str, body: &str) -> Self {
        Self::mutate(
            "send_agent_message_request",
            "send_agent_message_response",
            request_id,
            serde_json::json!({
                "agentId": agent_id,
                "text": body,
                "messageId": message_id,
            }),
        )
    }

    /// `agent_permission_response`, bound to the exact pending request.
    ///
    /// The correlation id *is* the permission request id, because that is the
    /// only id both halves of this exchange carry:
    /// `agent_permission_resolved` reports `payload.requestId`, and it is the
    /// permission's.
    #[must_use]
    pub fn permission_response(agent_id: &str, permission_id: &str, allow: bool) -> Self {
        let response = if allow {
            serde_json::json!({ "behavior": "allow" })
        } else {
            serde_json::json!({ "behavior": "deny" })
        };
        Self::mutate(
            "agent_permission_response",
            "agent_permission_resolved",
            permission_id.to_owned(),
            serde_json::json!({ "agentId": agent_id, "response": response }),
        )
    }

    /// The ledger key: the request type only, never the parameters.
    #[must_use]
    pub fn route(&self) -> String {
        format!("rpc {}", self.request_type)
    }

    /// The complete outbound frame, envelope and all.
    #[must_use]
    pub fn envelope(&self) -> serde_json::Value {
        let mut message = self.message.clone();
        if !self.secret_env.is_empty() {
            message["env"] = serde_json::Value::Object(
                self.secret_env
                    .iter()
                    .map(|(name, value)| {
                        (
                            name.clone(),
                            serde_json::Value::String(value.expose_secret().to_owned()),
                        )
                    })
                    .collect(),
            );
        }
        serde_json::json!({ "type": "session", "message": message })
    }

    fn read(
        request_type: &'static str,
        response_type: &'static str,
        request_id: String,
        params: serde_json::Value,
    ) -> Self {
        Self::build(request_type, response_type, request_id, params, false)
    }

    fn mutate(
        request_type: &'static str,
        response_type: &'static str,
        request_id: String,
        params: serde_json::Value,
    ) -> Self {
        Self::build(request_type, response_type, request_id, params, true)
    }

    fn build(
        request_type: &'static str,
        response_type: &'static str,
        request_id: String,
        mut params: serde_json::Value,
        mutates: bool,
    ) -> Self {
        // Type and correlation id are written last and by this constructor
        // only, so no call site can build a message whose declared type and
        // expected answer disagree.
        params["type"] = serde_json::json!(request_type);
        params["requestId"] = serde_json::json!(request_id);
        Self {
            message: params,
            request_type,
            response_type,
            request_id,
            mutates,
            secret_env: BTreeMap::new(),
        }
    }
}

/// One daemon answer, still correlated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaseoFrame {
    /// The outbound message type this frame arrived as.
    pub response_type: String,
    /// The correlation id its payload carried.
    pub request_id: String,
    /// The payload, when the daemon answered.
    pub payload: Option<serde_json::Value>,
    /// The daemon's own error code, when it refused.
    pub error_code: Option<String>,
}

impl PaseoFrame {
    /// A successful answer of `response_type`.
    #[must_use]
    pub fn ok(
        response_type: impl Into<String>,
        request_id: String,
        payload: serde_json::Value,
    ) -> Self {
        Self {
            response_type: response_type.into(),
            request_id,
            payload: Some(payload),
            error_code: None,
        }
    }

    /// A refusal.
    #[must_use]
    pub fn failed(request_id: String, error_code: String) -> Self {
        Self {
            response_type: "rpc_error".to_owned(),
            request_id,
            payload: None,
            error_code: Some(error_code),
        }
    }

    /// Resolve this frame against the request it must answer.
    ///
    /// Both halves are checked. On one multiplexed socket an answer taken by
    /// arrival order is an answer about whatever the daemon happened to finish
    /// first, which for a workspace readback is another project's workspace —
    /// accepted, bound, and then edited in. And an answer taken by id alone
    /// accepts an `rpc_error` frame, or a `fetch_agent_response` where a
    /// `fetch_workspaces_response` was asked for, as though the daemon had
    /// answered the question.
    ///
    /// # Errors
    /// * [`RuntimeError::Transport`] — the frame answers another request, is
    ///   another kind of answer, or the daemon refused.
    /// * [`RuntimeError::Domain`] — the payload is not the pinned 0.8.0 shape.
    pub fn resolve<T: serde::de::DeserializeOwned>(
        &self,
        request: &PaseoRpc,
        subject: &'static str,
    ) -> RuntimeResult<T> {
        if self.request_id != request.request_id {
            return Err(RuntimeError::Transport {
                rule: "answer carried another request's correlation id",
            });
        }
        if self.response_type != request.response_type {
            return Err(RuntimeError::Transport {
                rule: "answer was not the response type this request declared",
            });
        }
        let Some(payload) = &self.payload else {
            // The daemon's own message can quote a path or a prompt, so only the
            // fact of refusal survives into the error.
            return Err(RuntimeError::Transport {
                rule: "runtime refused the request",
            });
        };
        ensure_frame_bounded(payload)?;
        serde_json::from_value(payload.clone()).map_err(|_| {
            RuntimeError::Domain(DomainError::invalid(
                subject,
                "is not the Paseo 0.8.0 frame this adapter is pinned to",
            ))
        })
    }
}

// ---------------------------------------------------------------------------
// The seam
// ---------------------------------------------------------------------------

/// The seam between the adapter's policy and Paseo's two surfaces.
#[async_trait]
pub trait PaseoTransport: Send + Sync + fmt::Debug {
    /// The identity the daemon pushed when this connection was established.
    ///
    /// A push rather than a request, so the adapter asks the transport for the
    /// copy it gated on instead of inventing a `server_info` request Paseo does
    /// not have.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Transport`] when no gated connection could be
    /// established.
    async fn server_identity(&self) -> RuntimeResult<PaseoServerInfo>;

    /// Run one CLI command.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Transport`] when the channel failed. That is a
    /// fact about the channel and never about the work: an implementation must
    /// not turn a timeout into an empty success.
    async fn run(&self, command: &PaseoCommand) -> RuntimeResult<PaseoOutput>;

    /// Make one session-protocol request.
    ///
    /// # Errors
    /// As [`PaseoTransport::run`].
    async fn request(&self, request: &PaseoRpc) -> RuntimeResult<PaseoFrame>;

    /// True only if message admission itself rejects an archived destination.
    /// A lookup before sending cannot provide this guarantee. The stock
    /// protocol has no such condition and must not be opted in by version.
    fn rejects_archived_messages(&self) -> bool {
        false
    }

    /// Check the local stop file at dispatch, after any reconnect or wait.
    /// Only a definite stop before transmission returns `Ok(None)`.
    ///
    /// # Errors
    /// Indeterminate delivery stays a transport error, never a safe retry.
    async fn request_unless_stopped(
        &self,
        _request: &PaseoRpc,
        _stop: &Path,
    ) -> RuntimeResult<Option<PaseoFrame>> {
        Err(RuntimeError::Transport {
            rule: "transport has no dispatch guard",
        })
    }

    /// Drain the frames the daemon pushed for `agent_id` since the subscription
    /// was activated.
    ///
    /// Separated from [`PaseoTransport::request`] because a subscription is not
    /// a request/response pair: frames arrive unsolicited, and the adapter has
    /// to be able to buffer them *while* it runs the canonical catch-up fetch
    /// that closes the history/live race.
    ///
    /// # Errors
    /// As [`PaseoTransport::run`].
    async fn drain_stream(&self, agent_id: &str) -> RuntimeResult<Vec<serde_json::Value>>;

    /// Discard the current connection so the next read re-gates from a fresh
    /// push.
    ///
    /// A read-only census calls this before every walk. A socket that survived
    /// a laptop sleep can look open while every request times out, so a
    /// transport that only reconnects on a finished reader would retry forever
    /// on the same dead connection. The stable client id resumes the same
    /// Paseo session; only the socket is replaced.
    ///
    /// The default is a no-op: recorded fixtures have no socket to discard.
    async fn reset_connection(&self) -> RuntimeResult<()> {
        Ok(())
    }

    /// A monotonically increasing identity for the current connection epoch.
    ///
    /// A reconnect replaces the socket but not the daemon's stable server id,
    /// so the census uses this to refuse a walk whose pages span two sockets.
    /// Recorded fixtures have one epoch and keep the default.
    fn connection_epoch(&self) -> u64 {
        0
    }
}

// ---------------------------------------------------------------------------
// The live socket
// ---------------------------------------------------------------------------

/// Everything one live connection owns, shared with its reader task.
#[derive(Debug, Default)]
struct Multiplex {
    /// Answers still owed, by correlation id.
    pending: std::sync::Mutex<HashMap<String, oneshot::Sender<RuntimeResult<PaseoFrame>>>>,
    /// Unsolicited frames, by agent.
    streams: std::sync::Mutex<BTreeMap<String, StreamBuffer>>,
}

/// A replacement invalidates the complete event queue, so it cannot be evicted
/// by the bounded content buffer before the subscriber sees it.
#[derive(Debug, Default)]
struct StreamBuffer {
    frames: VecDeque<serde_json::Value>,
    replacement: Option<serde_json::Value>,
}

impl Multiplex {
    /// A rejected frame cannot be correlated without parsing beyond the bound.
    /// Fail this connection's requests explicitly and let the next call reconnect.
    fn fail_pending(&self, error: &RuntimeError) {
        for (_, waiting) in self
            .pending
            .lock()
            .expect("the transport lock is intact")
            .drain()
        {
            let _ = waiting.send(Err(error.clone()));
        }
    }

    fn drain_stream(&self, agent_id: &str) -> Vec<serde_json::Value> {
        let Some(buffer) = self
            .streams
            .lock()
            .expect("the transport lock is intact")
            .remove(agent_id)
        else {
            return Vec::new();
        };
        // Deliver only the break. Canonical refetch supplies the content after
        // it; returning queued content too could merge two timeline epochs.
        match buffer.replacement {
            Some(replacement) => vec![replacement],
            None => buffer.frames.into_iter().collect(),
        }
    }

    /// Route one decoded outbound frame, or drop it.
    ///
    /// Three outcomes and no fourth: it answers a pending request, it is an
    /// unsolicited timeline frame for some agent, or it is neither and nothing
    /// here is interested. A frame that is "close enough" to an answer is
    /// dropped, not delivered — the wrong-type check lives in
    /// [`PaseoFrame::resolve`] and it can only work if this side never guesses.
    fn route(&self, message: &serde_json::Value) {
        let Some(response_type) = message.get("type").and_then(serde_json::Value::as_str) else {
            return;
        };
        let payload = message.get("payload");
        if matches!(response_type, "agent_stream" | "agent.timeline.replacement") {
            let agent_id = payload
                .and_then(|payload| payload.get("agentId"))
                .and_then(serde_json::Value::as_str);
            if let Some(agent_id) = agent_id {
                let mut streams = self.streams.lock().expect("the transport lock is intact");
                let buffer = streams.entry(agent_id.to_owned()).or_default();
                if response_type == "agent.timeline.replacement" {
                    buffer.replacement = Some(message.clone());
                    buffer.frames.clear();
                } else if buffer.replacement.is_none() {
                    if buffer.frames.len() >= MAX_STREAM_QUEUE {
                        buffer.frames.pop_front();
                    }
                    buffer.frames.push_back(message.clone());
                }
            }
            return;
        }
        let Some(request_id) = payload
            .and_then(|payload| payload.get("requestId"))
            .and_then(serde_json::Value::as_str)
        else {
            return;
        };
        let waiting = self
            .pending
            .lock()
            .expect("the transport lock is intact")
            .remove(request_id);
        if let Some(waiting) = waiting {
            let frame = if response_type == "rpc_error" {
                PaseoFrame::failed(request_id.to_owned(), "rpc_error".to_owned())
            } else {
                PaseoFrame::ok(
                    response_type,
                    request_id.to_owned(),
                    payload.cloned().unwrap_or(serde_json::Value::Null),
                )
            };
            // A receiver that has already given up is not an error here: the
            // request timed out, and its slot is gone.
            let _ = waiting.send(Ok(frame));
        }
    }
}

type LiveSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// One gated connection: the write half, the shared multiplex, and the identity
/// the daemon pushed.
struct LiveConnection {
    writer: futures::stream::SplitSink<LiveSocket, Message>,
    multiplex: Arc<Multiplex>,
    identity: PaseoServerInfo,
    reader: tokio::task::JoinHandle<()>,
}

impl fmt::Debug for LiveConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveConnection")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl Drop for LiveConnection {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// The live transport: a real Paseo executable, and the real session
/// socket.
///
/// # What runs
///
/// [`PaseoTransport::run`] dispatches the CLI with an argv array, one deadline,
/// one output bound, and `--host` appended from a [`SecretString`] this type
/// owns. No shell is involved at any point.
///
/// [`PaseoTransport::request`] and [`PaseoTransport::drain_stream`] speak the
/// WebSocket session protocol described in the module docs. The connection is
/// established lazily and gated on the pushed `status/server_info`: a daemon
/// that never pushes one, or pushes one off the pins, is refused before any
/// operational frame is written.
#[derive(Debug)]
pub struct PaseoLiveTransport {
    executable: String,
    host: SecretString,
    endpoint: String,
    client_id: String,
    timeout_seconds: u64,
    connection: Mutex<Option<LiveConnection>>,
    connection_epoch: AtomicU64,
    review_history: bool,
}

/// The default loopback endpoint Kontor 1.0 qualifies.
pub const PASEO_DEFAULT_ENDPOINT: &str = "ws://127.0.0.1:6767/ws";

impl PaseoLiveTransport {
    /// Build a transport that dispatches `executable` against `host_target` and
    /// speaks the session protocol at `endpoint`.
    ///
    /// `host_target` is the complete `--host` argument, password and all. It is
    /// taken as a [`SecretString`] so the caller cannot have been holding it in
    /// an ordinary `String` that a `Debug` derive would print.
    ///
    /// `client_id` must be stable for this Kontor plane: the daemon keys a
    /// resumable session on it, so a fresh id per connection leaks one session
    /// per reconnect.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Domain`] for an empty executable, host target,
    /// endpoint or client id.
    pub fn new(
        executable: &str,
        host_target: SecretString,
        endpoint: &str,
        client_id: &str,
        timeout_seconds: u64,
    ) -> RuntimeResult<Self> {
        for (subject, value) in [
            ("PaseoExecutable", executable),
            ("PaseoEndpoint", endpoint),
            ("PaseoClientId", client_id),
        ] {
            if value.is_empty() {
                return Err(RuntimeError::Domain(DomainError::invalid(
                    subject,
                    "must not be empty",
                )));
            }
        }
        if host_target.expose_secret().is_empty() {
            return Err(RuntimeError::Domain(DomainError::invalid(
                "PaseoHostTarget",
                "must not be empty",
            )));
        }
        Ok(Self {
            executable: executable.to_owned(),
            host: host_target,
            endpoint: endpoint.to_owned(),
            client_id: client_id.to_owned(),
            timeout_seconds,
            connection: Mutex::new(None),
            connection_epoch: AtomicU64::new(0),
            review_history: false,
        })
    }

    /// Include ZeroSub decisions and native provider changes in review history.
    #[must_use]
    pub fn with_review_history(mut self) -> Self {
        self.review_history = true;
        self
    }

    fn connection_hello(&self) -> serde_json::Value {
        let mut message = Self::hello(&self.client_id);
        if self.review_history {
            message["capabilities"]["plugin_timeline_items"] = true.into();
            message["capabilities"]["timeline_provider_switches"] = true.into();
        }
        message
    }

    /// The default hello, without review-specific timeline items.
    ///
    /// Announce the protocol and capabilities only. The supported server floor
    /// is checked against server readback, independently of this hello.
    #[must_use]
    pub fn hello(client_id: &str) -> serde_json::Value {
        serde_json::json!({
            "type": "hello",
            "clientId": client_id,
            "clientType": PASEO_CLIENT_TYPE,
            "protocolVersion": PASEO_WS_PROTOCOL_VERSION,
            "capabilities": {
                PASEO_CAP_SELECTIVE_AGENT_TIMELINE: true,
                PASEO_CAP_TIMELINE_REPLACEMENT_INVALIDATION: true,
            },
        })
    }

    /// The pushed server identity, connecting first if necessary.
    async fn gated(&self) -> RuntimeResult<PaseoServerInfo> {
        let mut held = self.connection.lock().await;
        if held.is_none() {
            *held = Some(self.connect().await?);
        }
        let connection = held.as_ref().expect("a connection was just established");
        if connection.reader.is_finished() {
            // The reader ended, so the socket is gone and every pending
            // correlation with it. Reconnecting here rather than writing into a
            // dead socket is what keeps a stale answer from a previous daemon
            // out of a fresh request.
            *held = Some(self.connect().await?);
        }
        Ok(held
            .as_ref()
            .expect("a connection is held")
            .identity
            .clone())
    }

    /// Establish one gated connection: connect, hello, wait for the push.
    async fn connect(&self) -> RuntimeResult<LiveConnection> {
        let deadline = Duration::from_secs(self.timeout_seconds);
        let (socket, _) = tokio::time::timeout(
            deadline,
            tokio_tungstenite::connect_async(self.endpoint.as_str()),
        )
        .await
        .map_err(|_| RuntimeError::Transport {
            rule: "runtime did not accept a connection within the deadline",
        })?
        .map_err(|_| RuntimeError::Transport {
            rule: "the daemon protocol socket could not be opened",
        })?;

        let (mut writer, mut readable) = socket.split();
        writer
            .send(Message::Text(self.connection_hello().to_string().into()))
            .await
            .map_err(|_| RuntimeError::Transport {
                rule: "channel failed before the runtime answered",
            })?;

        // Read until the daemon volunteers its identity. Nothing else may be
        // written before this arrives, so the loop is here rather than in the
        // reader task: an operational frame written against an ungated
        // connection is exactly the ordering the gate exists to prevent.
        let identity = tokio::time::timeout(deadline, Self::await_identity(&mut readable))
            .await
            .map_err(|_| RuntimeError::Transport {
                rule: "runtime did not announce itself within the deadline",
            })??;

        let multiplex = Arc::new(Multiplex::default());
        let routed = Arc::clone(&multiplex);
        let reader = tokio::spawn(async move {
            while let Some(Ok(message)) = readable.next().await {
                if message.len() > MAX_FRAME_BYTES {
                    // Silently dropping a correlated reply makes a reachable
                    // runtime appear hung. Do not parse or truncate it: retire
                    // this connection and return the bounded refusal now.
                    routed.fail_pending(&RuntimeError::Transport {
                        rule: "frame exceeded the bounded frame size",
                    });
                    return;
                }
                if let Some(decoded) = decode_session_frame(&message) {
                    routed.route(&decoded);
                }
            }
            routed.fail_pending(&RuntimeError::Transport {
                rule: "channel failed before the runtime answered",
            });
        });
        self.connection_epoch.fetch_add(1, Ordering::SeqCst);
        Ok(LiveConnection {
            writer,
            multiplex,
            identity,
            reader,
        })
    }

    /// Read frames until the pushed `status/server_info` arrives.
    async fn await_identity(
        readable: &mut futures::stream::SplitStream<LiveSocket>,
    ) -> RuntimeResult<PaseoServerInfo> {
        while let Some(message) = readable.next().await {
            let message = message.map_err(|_| RuntimeError::Transport {
                rule: "channel failed before the runtime announced itself",
            })?;
            if message.len() > MAX_FRAME_BYTES {
                return Err(RuntimeError::Transport {
                    rule: "frame exceeded the bounded frame size",
                });
            }
            let Some(decoded) = decode_session_frame(&message) else {
                continue;
            };
            if decoded.get("type").and_then(serde_json::Value::as_str) != Some("status") {
                continue;
            }
            let Some(payload) = decoded.get("payload") else {
                continue;
            };
            if payload.get("status").and_then(serde_json::Value::as_str) != Some("server_info") {
                continue;
            }
            return serde_json::from_value(payload.clone()).map_err(|_| {
                RuntimeError::Domain(DomainError::invalid(
                    "PaseoServerInfo",
                    "is not the Paseo 0.8.0 frame this adapter is pinned to",
                ))
            });
        }
        // A daemon that closed the socket instead of announcing itself is the
        // shape a protocol-version rejection takes: the daemon closes with
        // `Incompatible protocol version` and says nothing else.
        Err(RuntimeError::Transport {
            rule: "runtime closed the connection without announcing itself",
        })
    }
}

/// Decode one WebSocket message into the session message it carries.
///
/// Binary frames, oversized frames, malformed JSON and unknown outer envelopes
/// all decode to `None`. Live callers reject an oversized frame before this
/// decoder so pending requests receive a refusal rather than waiting forever.
fn decode_session_frame(message: &Message) -> Option<serde_json::Value> {
    let Message::Text(text) = message else {
        return None;
    };
    if text.len() > MAX_FRAME_BYTES {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(text).ok()?;
    match parsed.get("type").and_then(serde_json::Value::as_str)? {
        "session" => parsed.get("message").cloned(),
        // `pong` is the only other outer envelope the daemon sends, and nothing here
        // asks for one.
        _ => None,
    }
}

impl PaseoLiveTransport {
    async fn request_checked(
        &self,
        request: &PaseoRpc,
        stop: Option<&Path>,
    ) -> RuntimeResult<Option<PaseoFrame>> {
        let stopped = || stop.is_some_and(|file| file.try_exists().unwrap_or(true));
        if stopped() {
            return Ok(None);
        }
        // The gate first, always. `gated` establishes the connection if there
        // is none and re-establishes it if the reader died, so no frame is ever
        // written before a pushed identity has been read on *this* socket.
        self.gated().await?;
        let (answered, waiting) = oneshot::channel();
        let deadline = Duration::from_secs(self.timeout_seconds);
        {
            let mut held = self.connection.lock().await;
            let connection = held.as_mut().ok_or(RuntimeError::Transport {
                rule: "the daemon protocol socket is not connected",
            })?;
            let message = Message::Text(request.envelope().to_string().into());
            // The handshake and the writer lock may both have waited.
            // Refuse before registering a waiter or queuing a frame.
            if stopped() {
                return Ok(None);
            }
            connection
                .multiplex
                .pending
                .lock()
                .expect("the transport lock is intact")
                .insert(request.request_id.clone(), answered);
            let sent = connection.writer.send(message).await;
            if sent.is_err() {
                connection
                    .multiplex
                    .pending
                    .lock()
                    .expect("the transport lock is intact")
                    .remove(&request.request_id);
                return Err(RuntimeError::Transport {
                    rule: "channel failed before the runtime answered",
                });
            }
        }
        match tokio::time::timeout(deadline, waiting).await {
            Ok(Ok(frame)) => frame.map(Some),
            // The sender was dropped, which means the reader task ended: the
            // socket died with this request in flight.
            Ok(Err(_)) => Err(RuntimeError::Transport {
                rule: "channel failed before the runtime answered",
            }),
            Err(_) => {
                let held = self.connection.lock().await;
                if let Some(connection) = held.as_ref() {
                    connection
                        .multiplex
                        .pending
                        .lock()
                        .expect("the transport lock is intact")
                        .remove(&request.request_id);
                }
                Err(RuntimeError::Transport {
                    rule: "runtime did not answer within the request deadline",
                })
            }
        }
    }
}

#[async_trait]
impl PaseoTransport for PaseoLiveTransport {
    async fn server_identity(&self) -> RuntimeResult<PaseoServerInfo> {
        self.gated().await
    }

    async fn reset_connection(&self) -> RuntimeResult<()> {
        let mut held = self.connection.lock().await;
        *held = None;
        self.connection_epoch.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn connection_epoch(&self) -> u64 {
        self.connection_epoch.load(Ordering::SeqCst)
    }

    async fn run(&self, command: &PaseoCommand) -> RuntimeResult<PaseoOutput> {
        command.ensure_dispatchable()?;
        let mut process = tokio::process::Command::new(&self.executable);
        process.args(command.argv());
        // Resolved here and nowhere else, immediately before dispatch.
        process.arg("--host").arg(self.host.expose_secret());
        // …and only then the trailing positional, behind `--`. Everything after
        // that terminator is a positional, so any flag written after it — this
        // `--host` included — would arrive as prompt text.
        if let Some(trailing) = command.trailing() {
            process.arg("--").arg(trailing);
        }
        for (name, value) in command.env() {
            process.env(name, value);
        }
        process.stdin(std::process::Stdio::null());
        let output =
            tokio::time::timeout(Duration::from_secs(self.timeout_seconds), process.output())
                .await
                .map_err(|_| RuntimeError::Transport {
                    rule: "runtime did not answer within the command deadline",
                })?
                .map_err(|_| RuntimeError::Transport {
                    rule: "channel failed before the runtime answered",
                })?;
        if output.stdout.len() > MAX_OUTPUT_BYTES || output.stderr.len() > MAX_OUTPUT_BYTES {
            return Err(RuntimeError::Transport {
                rule: "answer exceeded the bounded output size",
            });
        }
        // Stderr is retained only inside `PaseoOutput`, whose refusal parser
        // extracts one closed native-id shape and discards every other byte.
        // It is never logged or serialized: Paseo may write its credential-
        // bearing host URI, a path or prompt text there.
        let stdout = String::from_utf8(output.stdout).map_err(|_| RuntimeError::Transport {
            rule: "answer was not valid UTF-8",
        })?;
        let stderr = String::from_utf8(output.stderr).unwrap_or_default();
        Ok(PaseoOutput::with_stderr(
            output.status.code().unwrap_or(-1),
            stdout,
            stderr,
        ))
    }

    async fn request(&self, request: &PaseoRpc) -> RuntimeResult<PaseoFrame> {
        self.request_checked(request, None)
            .await?
            .ok_or(RuntimeError::Transport {
                rule: "request stopped before dispatch",
            })
    }

    async fn request_unless_stopped(
        &self,
        request: &PaseoRpc,
        stop: &Path,
    ) -> RuntimeResult<Option<PaseoFrame>> {
        self.request_checked(request, Some(stop)).await
    }

    async fn drain_stream(&self, agent_id: &str) -> RuntimeResult<Vec<serde_json::Value>> {
        self.gated().await?;
        let held = self.connection.lock().await;
        let connection = held.as_ref().ok_or(RuntimeError::Transport {
            rule: "the daemon protocol socket is not connected",
        })?;
        Ok(connection.multiplex.drain_stream(agent_id))
    }
}

/// Refuse a raw daemon frame larger than the accepted bound.
///
/// Enforced at every point a frame is accepted — [`PaseoFrame::resolve`] for the
/// request/response half and the subscription drain for the pushed half — and
/// *before* the frame is deserialized into anything, because a bound checked
/// after parsing has already paid the cost it exists to refuse. The live reader
/// enforces the same bound on the raw text, where the bytes actually arrive.
///
/// # Errors
/// Returns [`RuntimeError::Transport`] for a frame over [`MAX_FRAME_BYTES`].
pub fn ensure_frame_bounded(raw: &serde_json::Value) -> RuntimeResult<()> {
    // ponytail: re-serializing to measure is one pass over a frame that is
    // about to be parsed anyway; the streaming byte count lives in
    // `decode_session_frame`, which is where the bytes actually arrive.
    if serde_json::to_string(raw).is_ok_and(|text| text.len() <= MAX_FRAME_BYTES) {
        return Ok(());
    }
    Err(RuntimeError::Transport {
        rule: "frame exceeded the bounded frame size",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use kontor_core::id::ContentHash;
    use kontor_core::spec::{EffortLevel, ModelRef, ProviderRef};
    use kontor_runtime::adapter::{ConsultationFallbackDisposition, ConsultationRouteSource};

    fn labels() -> BTreeMap<String, String> {
        [("kontor.role".to_owned(), "implement".to_owned())]
            .into_iter()
            .collect()
    }

    fn route(provider: &str, model: &str, effort: Option<EffortLevel>) -> ModelRung {
        ModelRung {
            provider: ProviderRef(provider.to_owned()),
            model: ModelRef(model.to_owned()),
            effort,
        }
    }

    #[test]
    fn review_history_is_opt_in_and_model_changes_pin_the_current_provider() {
        let transport = PaseoLiveTransport::new(
            "paseo",
            SecretString::from("localhost".to_owned()),
            PASEO_DEFAULT_ENDPOINT,
            "review",
            60,
        )
        .unwrap();
        let default = transport.connection_hello();
        let review = transport.with_review_history().connection_hello();
        for key in ["plugin_timeline_items", "timeline_provider_switches"] {
            assert!(default["capabilities"].get(key).is_none());
            assert_eq!(review["capabilities"][key], true);
        }
        let request = PaseoRpc::review_model("r".into(), "native", "opencode", "next");
        assert_eq!(request.message["agentId"], "native");
        assert_eq!(request.message["expectedProvider"], "opencode");
        assert_eq!(request.message["modelId"], "next");
        assert!(request.message.get("text").is_none());
    }

    #[test]
    fn a_review_session_can_only_read_and_an_unproved_provider_gets_none() {
        let labels = BTreeMap::new();
        let create = |provider: &'static str| {
            PaseoRpc::review_agent_create(ReviewCreate {
                request_id: "request-1".to_owned(),
                workspace_id: "wks_1",
                room: "/room",
                provider,
                model: "model",
                effort: Some("max"),
                title: "REV A",
                labels: &labels,
                prompt: "Review.",
            })
        };
        let change = |provider: &str| {
            PaseoRpc::review_provider_switch(
                "r".into(),
                "native",
                "message",
                provider,
                "model",
                Some("max"),
                "Review.",
            )
        };
        assert!(change("unknown").is_err());
        for provider in ["claude", "opencode"] {
            let frame = create(provider).unwrap();
            let config = &frame.message["config"];
            let switch = change(provider).unwrap().message;
            for key in [
                "provider",
                "model",
                "modeId",
                "providerOptions",
                "thinkingOptionId",
            ] {
                assert_eq!(switch[key], config[key]);
            }
            assert_eq!(switch["agentId"], "native");
            assert_eq!(switch["messageId"], "message");
            assert_eq!(switch["text"], "Review.");
            assert!(switch.get("activeTurnBehavior").is_none());
            assert_eq!(config["cwd"], "/room");
            assert_eq!(
                config["toolPolicy"],
                serde_json::json!({ "preapproved": [], "unmatched": "deny" })
            );
        }
        let claude = create("claude").unwrap().message["config"]["providerOptions"].clone();
        assert_eq!(claude["extraArgs"]["tools"], "Read,Glob,Grep");
        for switch in ["strict-mcp-config", "safe-mode"] {
            assert!(claude["extraArgs"].get(switch).is_some(), "{switch}");
        }
        assert_eq!(
            claude["extraArgs"]["settings"],
            r#"{"disableAllHooks":true,"switchModelsOnFlag":false}"#
        );
        let open =
            create("opencode").unwrap().message["config"]["providerOptions"]["permission"].clone();
        let allowed: Vec<_> = open
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, rule)| *rule == "allow")
            .map(|(tool, _)| tool.as_str())
            .collect();
        assert_eq!(allowed, ["glob", "grep", "list", "read"]);
        for tool in ["*", "bash", "edit", "task", "webfetch"] {
            assert_eq!(open[tool], "deny", "{tool}");
        }
        for provider in ["codex", "cursor", "pi"] {
            assert!(create(provider).is_err(), "{provider}");
        }
    }

    fn template_provenance() -> ConsultationRouteProvenance {
        ConsultationRouteProvenance::template(ContentHash::of(b"template"))
    }

    fn accepted_initial_recovery_provenance() -> ConsultationRouteProvenance {
        let policy = kontor_fleet::FleetSnapshot::parse_policy(
            &include_str!("../../../tests/fixtures/config/consultation-permissions.yml")
                .replace("example/review", "deepseek/deepseek-v4-flash")
                .replace("example/default", "deepseek/deepseek-flash")
                .replace(
                    "id: deepseek/deepseek-flash",
                    "id: deepseek/deepseek-flash\n    efforts: [max]",
                )
                .replace(
                    "account: opencode-secondary, model: open-default, effort: null",
                    "account: opencode, model: open-default, effort: max",
                ),
        )
        .unwrap();
        let mut provenance =
            ConsultationRouteProvenance::operator_accepted_initial_recovery_profile(
                ContentHash::of(b"initial recovery profile"),
            )
            .for_legacy_recovery();
        provenance.permission_policy_hash = Some(policy.hash().clone());
        provenance.fleet_permissions = Some(policy.consultation_permissions());
        provenance
    }

    #[test]
    fn every_lifecycle_command_is_json_and_carries_no_host() {
        let commands = [
            PaseoCommand::version(),
            PaseoCommand::workspace_create("/w/task-1", "prj_1", "TSW · ASMA-7755 · KON-11"),
            PaseoCommand::workspace_archive("wks_1"),
            PaseoCommand::agent_run(
                "wks_1",
                "/w/task-1",
                &route("codex", "gpt-5.6-sol", Some(EffortLevel::Xhigh)),
                SeatAutonomy::Supervised,
                "KON-MVP-11 Implement",
                &labels(),
                Some("agt_orchestrator"),
                "do the work",
            )
            .expect("Codex has a pinned permission mode"),
            PaseoCommand::agent_update_labels("agt_1", &labels()),
            PaseoCommand::agent_reload("agt_1"),
            PaseoCommand::agent_stop("agt_1"),
            PaseoCommand::agent_archive("agt_1"),
        ];
        for command in &commands {
            assert!(
                command.argv().contains(&JSON_FLAG.to_owned()),
                "{} does not ask for JSON",
                command.route()
            );
            assert!(
                !command.argv().iter().any(|arg| arg == "--host"),
                "{} carries a host target the transport must own",
                command.route()
            );
        }
    }

    #[test]
    fn a_prompt_is_the_trailing_positional_argument() {
        // Paseo spells it `paseo agent run [options] <prompt>`. Sending
        // `--prompt` would be an unknown flag, and a prompt that starts with a
        // dash is why `--` precedes it.
        let command = PaseoCommand::agent_run(
            "wks_1",
            "/w/task-1",
            &route("codex", "gpt-5.6-sol", None),
            SeatAutonomy::Supervised,
            "t",
            &labels(),
            Some("agt_p"),
            "--not-a-flag",
        )
        .expect("Codex has a pinned permission mode");
        // The option half never carries it, because the transport writes its
        // own `--host` after these and everything past `--` is a positional.
        assert_eq!(command.trailing(), Some("--not-a-flag"));
        assert!(!command.argv().iter().any(|arg| arg == "--not-a-flag"));
        assert!(!command.argv().iter().any(|arg| arg == "--"));
        let dispatched = command.dispatched_argv();
        assert_eq!(dispatched[dispatched.len() - 2], "--");
        assert_eq!(dispatched[dispatched.len() - 1], "--not-a-flag");
        assert!(!dispatched.iter().any(|arg| arg == "--prompt"));
        command
            .ensure_dispatchable()
            .expect("a positional prompt after `--` is not another option");
    }

    #[test]
    fn an_agent_launch_carries_the_selected_route() {
        let command = PaseoCommand::agent_run(
            "wks_1",
            "/w/task-1",
            &route("claude", "claude-opus-5", Some(EffortLevel::Xhigh)),
            SeatAutonomy::Supervised,
            "t",
            &labels(),
            Some("agt_p"),
            "p",
        )
        .expect("Claude has a pinned permission mode");
        let argv = command.argv();
        assert!(argv.windows(2).any(|pair| pair == ["--provider", "claude"]));
        assert!(
            argv.windows(2)
                .any(|pair| pair == ["--model", "claude-opus-5"])
        );
        assert!(argv.windows(2).any(|pair| pair == ["--thinking", "xhigh"]));
        assert!(argv.windows(2).any(|pair| pair == ["--mode", "auto"]));
    }

    /// Paseo 0.4.0 rejects the provider-neutral `default` spelling for Codex.
    /// A standard delivery seat must keep the explicit auto-review behavior the
    /// provider default gave it before autonomy was frozen into launch requests.
    #[test]
    fn a_codex_delivery_launch_uses_a_supported_provider_mode() {
        let command = PaseoCommand::agent_run(
            "wks_1",
            "/w/task-1",
            &route("codex", "gpt-5.6-sol", Some(EffortLevel::Xhigh)),
            SeatAutonomy::Supervised,
            "Verifier",
            &labels(),
            Some("agt_p"),
            "verify",
        )
        .expect("Codex supervised delivery has a pinned mode");

        assert!(
            command
                .argv()
                .windows(2)
                .any(|pair| pair == ["--mode", "auto-review"])
        );
        assert!(!command.argv().iter().any(|argument| argument == "default"));
    }

    #[test]
    fn every_supported_provider_gets_an_explicit_unattended_mode() {
        let expected = [
            ("claude", Some("auto")),
            ("codex", Some("auto-review")),
            (
                "copilot",
                Some("https://agentclientprotocol.com/protocol/session-modes#agent"),
            ),
            ("opencode", Some("build")),
            ("pi", None),
            ("omp", Some("full")),
        ];
        for (provider, mode) in expected {
            assert_eq!(
                permission_mode(provider).expect("a supported provider"),
                mode
            );
        }
        assert!(matches!(
            permission_mode("new-provider"),
            Err(RuntimeError::PermissionModeUnsupported { .. })
        ));
    }

    /// A second account for one provider is a second provider id, so the mode
    /// has to come from the harness while `--provider` keeps the account.
    ///
    /// Getting this backwards is not a cosmetic error in either direction:
    /// resolving the mode from the full id refuses the launch outright, and
    /// sending the built-in on `--provider` would silently run the seat on
    /// whichever account the ambient credential home happens to hold.
    #[test]
    fn an_account_qualified_provider_resolves_its_harness_mode_and_keeps_its_own_id() {
        for (provider, built_in) in [
            ("codex", "codex"),
            ("codex-b", "codex"),
            ("codex-a", "codex"),
            ("claude", "claude"),
            ("claude-b", "claude"),
            ("opencode-a", "opencode"),
            ("omp-second", "omp"),
            ("pi-second", "pi"),
            // An `acp` provider whose id merely contains a hyphen, and an id
            // that only shares a prefix: neither names an account.
            ("deepseek-harness", "deepseek-harness"),
            ("codexfoo", "codexfoo"),
        ] {
            assert_eq!(built_in_provider(provider), built_in, "{provider}");
        }

        assert_eq!(
            permission_mode("codex-b").expect("an account of a supported provider"),
            Some("auto-review")
        );
        assert_eq!(
            paseo_mode("claude-b", SeatAutonomy::Bounded).expect("an account of Claude"),
            Some("bypassPermissions")
        );
        assert_eq!(
            consultation_permission_mode("codex-a").expect("an account of Codex"),
            Some("auto-review")
        );

        // An id that resolves to no built-in still fails closed.
        assert!(matches!(
            permission_mode("deepseek-harness"),
            Err(RuntimeError::PermissionModeUnsupported { .. })
        ));

        let command = PaseoCommand::agent_run(
            "wks_1",
            "/w/task-1",
            &route("codex-b", "gpt-5.6-sol", Some(EffortLevel::Xhigh)),
            SeatAutonomy::Supervised,
            "KON-OP-13 Implement",
            &labels(),
            Some("agt_orchestrator"),
            "do the work",
        )
        .expect("an account of Codex has a pinned permission mode");
        let argv = command.argv();
        assert!(
            argv.windows(2)
                .any(|pair| pair == ["--provider", "codex-b"]),
            "the account id selects the credential home and must reach Paseo verbatim"
        );
        assert!(
            argv.windows(2)
                .any(|pair| pair == ["--mode", "auto-review"]),
            "the mode comes from the harness, not from the account id"
        );
    }

    #[test]
    fn consultation_routes_are_read_only_and_the_scoped_secret_crosses_only_the_session_frame() {
        for (provider, model, expected_mode) in [
            ("claude", "claude-opus-5", "default"),
            ("codex", "gpt-5.6-sol", "auto-review"),
        ] {
            let mut request = PaseoRpc::consultation_agent_create(
                "request-1".to_owned(),
                "wks_1",
                "/w/epic",
                &route(provider, model, None),
                &template_provenance(),
                "Reviewer",
                &labels(),
                "read only",
                "seat-secret-value",
            )
            .expect("a consultation-safe provider");
            request.with_consultation_mcp(&crate::seat_mcp::SeatMcp {
                command: "kontor-mcp".to_owned(),
                state_root: std::path::PathBuf::from("/realm"),
            });
            let server = &request.message["config"]["mcpServers"]["kontor"];
            assert_eq!(
                server["type"], "stdio",
                "Paseo requires its stdio discriminator"
            );
            assert_eq!(server["command"], "kontor-mcp");
            assert_eq!(
                server["args"],
                serde_json::json!([
                    "--state-root",
                    "/realm",
                    "--credential-tier",
                    "operator",
                    "--serve-profile",
                    "consultation"
                ])
            );
            assert_eq!(request.message["config"]["modeId"], expected_mode);
            if provider == "claude" {
                let denied = request.message["config"]["providerOptions"]["disallowedTools"]
                    .as_array()
                    .unwrap();
                for tool in [
                    "Bash",
                    "Write",
                    "Edit",
                    "Agent",
                    "ExitPlanMode",
                    "EnterPlanMode",
                ] {
                    assert!(
                        denied.contains(&serde_json::json!(tool)),
                        "{tool} must remain denied"
                    );
                }
            } else {
                assert_eq!(
                    request.message["config"]["providerOptions"]["sandbox_mode"],
                    "read-only"
                );
                assert_eq!(
                    request.message["config"]["providerOptions"]["approval_policy"],
                    "never"
                );
            }
            assert!(request.message.get("env").is_none());
            assert!(!format!("{request:?}").contains("seat-secret-value"));
            assert_eq!(
                request.envelope()["message"]["env"]["KONTOR_AUTH"],
                "seat-secret-value"
            );
        }
        assert!(matches!(
            consultation_permission_mode("cursor"),
            Err(RuntimeError::PermissionModeUnsupported { .. })
        ));
    }

    /// A pinned exact fallback remains intentionally risk-accepted.
    ///
    /// OpenCode `plan` describes the seat's expected behavior but does not
    /// claim OS-level containment. The qualified canary demonstrated that a
    /// shell write remains possible. This contract proves only that the frozen
    /// DeepSeek Flash/max route and its scoped seat credential are transported
    /// without silently changing provider, model, effort or permission mode.
    #[test]
    fn opencode_deepseek_flash_max_consultation_fallback_is_constructible() {
        for model in ["deepseek/deepseek-v4-flash", "deepseek/deepseek-flash"] {
            let request = PaseoRpc::consultation_agent_create(
                "request-deepseek-fallback".to_owned(),
                "wks_1",
                "/w/epic",
                &route("opencode", model, Some(EffortLevel::Max)),
                &accepted_initial_recovery_provenance(),
                "Reviewer",
                &labels(),
                "audit without mutation",
                "seat-secret-value",
            )
            .expect("the operator-authorized OpenCode fallback is constructible");

            assert_eq!(request.message["config"]["provider"], "opencode");
            assert_eq!(request.message["config"]["model"], model);
            assert_eq!(request.message["config"]["thinkingOptionId"], "max");
            assert_eq!(request.message["config"]["modeId"], "plan");
            assert!(request.message.get("env").is_none());
            assert!(!format!("{request:?}").contains("seat-secret-value"));
            assert_eq!(
                request.envelope()["message"]["env"]["KONTOR_AUTH"],
                "seat-secret-value"
            );
        }
    }

    #[test]
    fn opencode_consultation_fallback_rejects_every_non_exact_route_or_provenance() {
        let accepted = accepted_initial_recovery_provenance();
        let profile_hash = accepted.evidence_hash.clone();
        let cases = [
            (
                route("opencode", "deepseek/deepseek-v4-flash", None),
                accepted.clone(),
                "missing effort",
            ),
            (
                route(
                    "opencode",
                    "deepseek/deepseek-v4-flash",
                    Some(EffortLevel::High),
                ),
                accepted.clone(),
                "other effort",
            ),
            (
                route("opencode", "deepseek/deepseek-v3", Some(EffortLevel::Max)),
                accepted.clone(),
                "other model",
            ),
            (
                route(
                    "opencode-a",
                    "deepseek/deepseek-v4-flash",
                    Some(EffortLevel::Max),
                ),
                accepted.clone(),
                "provider alias",
            ),
            (
                route(
                    "opencode",
                    "deepseek/deepseek-v4-flash",
                    Some(EffortLevel::Max),
                ),
                template_provenance(),
                "template or Advisor path",
            ),
            (
                route(
                    "opencode",
                    "deepseek/deepseek-v4-flash",
                    Some(EffortLevel::Max),
                ),
                ConsultationRouteProvenance {
                    fleet_permissions: None,
                    permission_policy_hash: None,
                    legacy_recovery: false,
                    source: ConsultationRouteSource::InitialRecoveryProfile,
                    evidence_hash: profile_hash.clone(),
                    fallback_disposition: None,
                },
                "missing operator disposition",
            ),
            (
                route(
                    "opencode",
                    "deepseek/deepseek-v4-flash",
                    Some(EffortLevel::Max),
                ),
                ConsultationRouteProvenance {
                    fleet_permissions: None,
                    permission_policy_hash: None,
                    legacy_recovery: false,
                    source: ConsultationRouteSource::InitialRecoveryProfile,
                    evidence_hash: profile_hash.clone(),
                    fallback_disposition: Some(ConsultationFallbackDisposition::Rejected),
                },
                "unaccepted operator disposition",
            ),
            (
                route(
                    "opencode",
                    "deepseek/deepseek-v4-flash",
                    Some(EffortLevel::Max),
                ),
                ConsultationRouteProvenance {
                    fleet_permissions: None,
                    permission_policy_hash: None,
                    legacy_recovery: false,
                    source: ConsultationRouteSource::MaterializationRecoveryProfile,
                    evidence_hash: profile_hash,
                    fallback_disposition: Some(ConsultationFallbackDisposition::OperatorAccepted),
                },
                "future recovery source",
            ),
        ];

        for (rung, provenance, case) in cases {
            let error = PaseoRpc::consultation_agent_create(
                format!("request-{case}"),
                "wks_1",
                "/w/epic",
                &rung,
                &provenance,
                "Reviewer",
                &labels(),
                "audit without mutation",
                "seat-secret-value",
            )
            .expect_err(case);
            assert!(
                matches!(error, RuntimeError::PermissionModeUnsupported { .. }),
                "{case}: {error:?}"
            );
        }
    }

    /// Regression contract for the Cursor/Grok 4.6 containment canary.
    ///
    /// On the qualified host, Cursor `plan` denied direct file tools but let a
    /// shell delete and create files; `ask` let file creation, replacement and
    /// shell creation execute, prompting only for deletion. Neither mode is an
    /// enforceable read-only boundary. Refusal must therefore happen while the
    /// request is being built, before a transport can dispatch a create-agent
    /// frame or an operator can be asked to decide a mutation.
    #[test]
    fn cursor_consultation_is_refused_before_an_rpc_can_be_constructed() {
        let error = PaseoRpc::consultation_agent_create(
            "request-cursor-canary".to_owned(),
            "wks_1",
            "/w/epic",
            &route("cursor", "grok-4.6", None),
            &template_provenance(),
            "Reviewer",
            &labels(),
            "read only",
            "seat-secret-value",
        )
        .expect_err("Cursor has no enforced non-mutating consultation mode");

        assert!(matches!(
            error,
            RuntimeError::PermissionModeUnsupported { provider } if provider == "cursor"
        ));
    }

    /// Recovery keeps profile lineage and scoped credential transport, but its
    /// permission comes only from an exact immutable fleet policy pin.
    #[test]
    fn cursor_consultation_admits_only_the_exact_operator_accepted_recovery_route() {
        let policy = kontor_fleet::FleetSnapshot::parse_policy(
            &include_str!("../../../tests/fixtures/config/consultation-permissions.yml")
                .replace("review-model", "gpt-5.6-sol"),
        )
        .unwrap();
        let accepted = |source| ConsultationRouteProvenance {
            fleet_permissions: Some(policy.consultation_permissions()),
            permission_policy_hash: Some(policy.hash().clone()),
            legacy_recovery: true,
            source,
            evidence_hash: ContentHash::of(b"recovery profile"),
            fallback_disposition: Some(ConsultationFallbackDisposition::OperatorAccepted),
        };
        let create = |rung: &ModelRung, provenance: &ConsultationRouteProvenance| {
            PaseoRpc::consultation_agent_create(
                "request-cursor-exception".to_owned(),
                "wks_1",
                "/w/epic",
                rung,
                provenance,
                "Reviewer",
                &labels(),
                "review without mutation",
                "seat-secret-value",
            )
        };
        let exact = route("cursor", "gpt-5.6-sol", Some(EffortLevel::Xhigh));
        for source in [
            ConsultationRouteSource::InitialRecoveryProfile,
            ConsultationRouteSource::MaterializationRecoveryProfile,
            ConsultationRouteSource::SeatRecoveryProfile,
        ] {
            let request = create(&exact, &accepted(source))
                .expect("the operator-accepted Cursor route is constructible");
            assert_eq!(request.message["config"]["provider"], "cursor");
            assert_eq!(request.message["config"]["model"], "gpt-5.6-sol");
            assert_eq!(request.message["config"]["thinkingOptionId"], "xhigh");
            assert_eq!(request.message["config"]["modeId"], "plan");
            assert!(request.message.get("env").is_none());
            assert!(!format!("{request:?}").contains("seat-secret-value"));
            assert_eq!(
                request.envelope()["message"]["env"]["KONTOR_AUTH"],
                "seat-secret-value"
            );
        }

        let recovery = accepted(ConsultationRouteSource::SeatRecoveryProfile);
        let cases = [
            (exact.clone(), template_provenance(), "template route"),
            (
                exact.clone(),
                ConsultationRouteProvenance {
                    fallback_disposition: Some(ConsultationFallbackDisposition::Rejected),
                    ..recovery.clone()
                },
                "unaccepted fallback",
            ),
            (
                exact.clone(),
                ConsultationRouteProvenance {
                    fallback_disposition: None,
                    ..recovery.clone()
                },
                "missing disposition",
            ),
            (
                route("cursor", "gpt-5.6-sol", Some(EffortLevel::High)),
                recovery.clone(),
                "other effort",
            ),
            (
                route("cursor", "gpt-5.6-sol", None),
                recovery.clone(),
                "missing effort",
            ),
            (
                route("cursor", "auto-smart", Some(EffortLevel::Xhigh)),
                recovery.clone(),
                "other model",
            ),
            (
                route("cursor-b", "gpt-5.6-sol", Some(EffortLevel::Xhigh)),
                recovery,
                "provider alias",
            ),
        ];
        for (rung, provenance, case) in cases {
            let error = create(&rung, &provenance).expect_err(case);
            assert!(
                matches!(error, RuntimeError::PermissionModeUnsupported { .. }),
                "{case}: {error:?}"
            );
        }
    }

    /// Fleet exceptions are exact permissions, never a provider-wide grant.
    #[test]
    fn a_fleet_route_runs_cursor_and_opencode_consultations_in_plan_mode() {
        let policy = kontor_fleet::FleetSnapshot::parse_policy(include_str!(
            "../../../tests/fixtures/config/consultation-permissions.yml"
        ))
        .unwrap();
        let mut fleet = ConsultationRouteProvenance::fleet_configuration(policy.hash().clone());
        fleet.fleet_permissions = Some(policy.consultation_permissions());
        let create = |rung: &ModelRung, provenance: &ConsultationRouteProvenance| {
            PaseoRpc::consultation_agent_create(
                "request-fleet-route".to_owned(),
                "wks_1",
                "/w/epic",
                rung,
                provenance,
                "Reviewer",
                &labels(),
                "review without mutation",
                "seat-secret-value",
            )
        };
        for (rung, case) in [
            (
                route("cursor", "review-model", Some(EffortLevel::Xhigh)),
                "a Cursor fleet route",
            ),
            (
                route("opencode", "example/review", Some(EffortLevel::Max)),
                "an OpenCode fleet route",
            ),
            (
                route("opencode-secondary", "example/default", None),
                "an OpenCode fleet route under a per-service alias",
            ),
        ] {
            let request = create(&rung, &fleet).unwrap_or_else(|error| panic!("{case}: {error:?}"));
            assert_eq!(request.message["config"]["modeId"], "plan", "{case}");
            assert!(request.message.get("env").is_none());
        }
        // A suffix identifies the same harness, but only an explicit exact
        // allowance admits that account; the neighboring unlisted suffix refuses.
        let text = include_str!("../../../tests/fixtures/config/consultation-permissions.yml")
            .replacen("account: cursor,", "account: cursor-secondary,", 1);
        let suffixed = kontor_fleet::FleetSnapshot::parse_policy(&text).unwrap();
        let mut provenance =
            ConsultationRouteProvenance::fleet_configuration(suffixed.hash().clone());
        provenance.fleet_permissions = Some(suffixed.consultation_permissions());
        let request = create(
            &route("cursor-secondary", "review-model", Some(EffortLevel::Xhigh)),
            &provenance,
        )
        .unwrap();
        assert_eq!(request.message["config"]["modeId"], "plan");
        assert!(
            create(
                &route("cursor-guessed", "review-model", Some(EffortLevel::Xhigh)),
                &provenance
            )
            .is_err()
        );
        assert!(
            create(
                &route(
                    "unknown-secondary",
                    "review-model",
                    Some(EffortLevel::Xhigh)
                ),
                &provenance
            )
            .is_err()
        );
        for (rung, provenance, case) in [
            (
                route("cursor", "auto-smart", Some(EffortLevel::Xhigh)),
                fleet.clone(),
                "Cursor Auto has no vendor and is never eligible",
            ),
            (
                route("cursor", "review-model", Some(EffortLevel::Xhigh)),
                template_provenance(),
                "a template route keeps the fail-closed posture",
            ),
        ] {
            let error = create(&rung, &provenance).expect_err(case);
            assert!(
                matches!(error, RuntimeError::PermissionModeUnsupported { .. }),
                "{case}: {error:?}"
            );
        }
        let mut wrong_hash = fleet.clone();
        wrong_hash.evidence_hash = ContentHash::of(b"unrelated-policy");
        let mut missing = fleet.clone();
        missing.fleet_permissions = None;
        for (rung, provenance) in [
            (
                route("cursor-secondary", "review-model", Some(EffortLevel::Xhigh)),
                fleet.clone(),
            ),
            (
                route("cursor", "other-model", Some(EffortLevel::Xhigh)),
                fleet.clone(),
            ),
            (
                route("cursor", "review-model", Some(EffortLevel::High)),
                fleet.clone(),
            ),
            (route("cursor", "review-model", None), fleet.clone()),
            (
                route("cursor", "review-model", Some(EffortLevel::Xhigh)),
                wrong_hash,
            ),
            (
                route("cursor", "review-model", Some(EffortLevel::Xhigh)),
                missing,
            ),
        ] {
            assert!(matches!(
                create(&rung, &provenance),
                Err(RuntimeError::PermissionModeUnsupported { .. })
            ));
        }
        for (rung, expected) in [
            (
                route("claude", "claude-opus-5", Some(EffortLevel::Xhigh)),
                "default",
            ),
            (
                route("codex", "gpt-5.6-sol", Some(EffortLevel::Xhigh)),
                "auto-review",
            ),
        ] {
            let request = create(&rung, &fleet)
                .unwrap_or_else(|error| panic!("{}: {error:?}", rung.provider.0));
            assert_eq!(
                request.message["config"]["modeId"], expected,
                "{} keeps its ordinary consultation mode under a fleet route",
                rung.provider.0
            );
        }
    }

    #[test]
    fn fleet_permission_cannot_override_the_existing_automatic_model_exclusion() {
        let text = include_str!("../../../tests/fixtures/config/consultation-permissions.yml")
            .replace("id: review-model", "id: auto-smart")
            .replacen("permission_eligible: true", "permission_eligible: false", 1);
        assert!(
            kontor_fleet::FleetSnapshot::parse_policy(&text).is_err(),
            "the model data excludes automatic selection before a permission projection exists"
        );
    }

    #[test]
    fn profile_permission_pin_is_independent_of_profile_hash_and_exactly_enforced() {
        let policy = kontor_fleet::FleetSnapshot::parse_policy(include_str!(
            "../../../tests/fixtures/config/consultation-permissions.yml"
        ))
        .unwrap();
        let rung = route("cursor", "review-model", Some(EffortLevel::Xhigh));
        let mut profile = ConsultationRouteProvenance::operator_accepted_initial_recovery_profile(
            ContentHash::of(b"canonical profile evidence"),
        );
        profile.source = ConsultationRouteSource::SeatRecoveryProfile;
        profile.permission_policy_hash = Some(policy.hash().clone());
        profile.fleet_permissions = Some(policy.consultation_permissions());
        assert!(
            consultation_route_permission_mode(&rung, &profile).is_err(),
            "new admission cannot assert recovery authority"
        );
        profile = profile.for_legacy_recovery();
        assert_ne!(
            profile.permission_policy_hash.as_ref(),
            Some(&profile.evidence_hash)
        );
        assert_eq!(
            consultation_route_permission_mode(&rung, &profile).unwrap(),
            Some("plan")
        );
        profile.permission_policy_hash = Some(ContentHash::of(b"unrelated policy"));
        assert!(consultation_route_permission_mode(&rung, &profile).is_err());
        profile.permission_policy_hash = None;
        assert!(
            consultation_route_permission_mode(&rung, &profile).is_err(),
            "a profile hash is not a policy pin"
        );
    }

    #[test]
    fn historical_recovery_permissions_cannot_admit_new_consultations() {
        for (rung, source) in [
            (
                route("cursor", "gpt-5.6-sol", Some(EffortLevel::Xhigh)),
                ConsultationRouteSource::InitialRecoveryProfile,
            ),
            (
                route(
                    "opencode",
                    "deepseek/deepseek-flash",
                    Some(EffortLevel::Max),
                ),
                ConsultationRouteSource::InitialRecoveryProfile,
            ),
        ] {
            let mut provenance =
                ConsultationRouteProvenance::operator_accepted_initial_recovery_profile(
                    ContentHash::of(b"profile"),
                );
            provenance.source = source;
            assert!(consultation_route_permission_mode(&rung, &provenance).is_err());
            assert!(
                consultation_route_permission_mode(&rung, &provenance.for_legacy_recovery())
                    .is_err()
            );
        }
    }

    /// A leadership seat launches under the autonomy it was *given*, and its
    /// credential still travels only in the frame.
    ///
    /// The mode assertion is ASMA-8193. This create used to call
    /// [`paseo_mode`] with a hardcoded [`SeatAutonomy::Supervised`], so an LSA
    /// seat launched `auto` — asking the operator per guarded call — no matter
    /// what `runtimes.json` declared. The epic's own architect was the one seat
    /// configuration could not reach.
    ///
    /// Both arms are asserted from one table rather than one arm being pinned:
    /// a mutant that ignores the argument and returns the old constant passes a
    /// single-value test whenever that value is the one chosen.
    #[test]
    fn hosted_leadership_launches_under_its_declared_autonomy() {
        for (autonomy, expected) in [
            (SeatAutonomy::Supervised, "auto"),
            (SeatAutonomy::Bounded, "bypassPermissions"),
            (SeatAutonomy::Advisory, "plan"),
        ] {
            let request = PaseoRpc::hosted_seat_agent_create(
                "request-1".to_owned(),
                "wks_1",
                "/w/epic",
                &route("claude-a", "claude-opus-5", None),
                "LSA",
                &labels(),
                "continue governed leadership",
                None,
                "leadership-seat-secret",
                autonomy,
            )
            .expect("a hosted Claude account route");
            assert_eq!(
                request.message["config"]["modeId"], expected,
                "a {autonomy} leadership seat must launch {expected}"
            );
            assert!(request.message.get("env").is_none());
            assert!(!format!("{request:?}").contains("leadership-seat-secret"));
            assert_eq!(
                request.envelope()["message"]["env"]["KONTOR_AUTH"],
                "leadership-seat-secret"
            );
        }
    }

    #[test]
    fn hosted_leadership_mcp_has_exact_scope_and_keeps_credentials_out_of_config() {
        for (provider, model) in [
            ("claude", "claude-opus-5"),
            ("claude-a", "claude-opus-5"),
            ("claude-b", "claude-opus-5"),
            ("codex", "gpt-5.6-sol"),
            ("codex-a", "gpt-5.6-sol"),
            ("codex-b", "gpt-5.6-sol"),
            ("opencode", "deepseek/deepseek-flash"),
        ] {
            let mut request = PaseoRpc::hosted_seat_agent_create(
                "request-1".to_owned(),
                "wks_1",
                "/w/epic",
                &route(provider, model, None),
                "LSA",
                &labels(),
                "continue governed leadership",
                None,
                "leadership-seat-secret",
                SeatAutonomy::Bounded,
            )
            .unwrap();
            request.with_leadership_mcp(&crate::seat_mcp::SeatMcp {
                command: "/realm/bin/kontor-mcp".to_owned(),
                state_root: "/realm/state".into(),
            });
            let config = &request.message["config"];
            assert_eq!(config["provider"], provider);
            assert_eq!(
                config["mcpServers"],
                serde_json::json!({"kontor": {
                    "type": "stdio", "command": "/realm/bin/kontor-mcp",
                    "args": ["--state-root", "/realm/state", "--credential-tier", "operator",
                        "--serve-profile", "leadership"]
                }})
            );
            assert_eq!(
                config["toolPolicy"],
                serde_json::json!({"preapproved": [
                    {"kind":"mcp", "server":"kontor", "tool":"kontor_completion_get"},
                    {"kind":"mcp", "server":"kontor", "tool":"kontor_completion_remediate"},
                    {"kind":"mcp", "server":"kontor", "tool":"kontor_open_questions_list"},
                    {"kind":"mcp", "server":"kontor", "tool":"kontor_open_question_record"},
                    {"kind":"mcp", "server":"kontor", "tool":"kontor_committee_permissions_inspect"},
                    {"kind":"mcp", "server":"kontor", "tool":"kontor_committee_permission_respond"}
                ]})
            );
            assert!(
                !request
                    .message
                    .to_string()
                    .contains("leadership-seat-secret")
            );
            assert!(!format!("{request:?}").contains("leadership-seat-secret"));
            assert_eq!(
                request.envelope()["message"]["env"]["KONTOR_AUTH"],
                "leadership-seat-secret"
            );
            assert!(request.envelope()["message"]["config"].get("env").is_none());
        }
    }

    /// The destructive floor reaches a leadership seat, on the one harness that
    /// reads a block rather than a mode.
    ///
    /// This is the half of ASMA-8193 that is a security fix rather than a
    /// configuration one. The hosted create called [`paseo_mode`] directly, and
    /// only [`render_posture`](crate::posture::render_posture) emits the
    /// `permission` block that carries [`DESTRUCTIVE_BASH_DENIES`] — so an
    /// OpenCode LSA was created with no floor at all. Every pattern is asserted,
    /// because a block naming only some of them leaves the rest to whatever an
    /// operator's global config said.
    #[test]
    fn a_leadership_seat_carries_the_destructive_floor() {
        let request = PaseoRpc::hosted_seat_agent_create(
            "request-1".to_owned(),
            "wks_1",
            "/w/epic",
            &route("opencode", "deepseek/deepseek-v4-flash", None),
            "LSA",
            &labels(),
            "continue governed leadership",
            None,
            "leadership-seat-secret",
            SeatAutonomy::Bounded,
        )
        .expect("a hosted OpenCode route");
        let bash = &request.message["config"]["providerOptions"]["permission"]["bash"];
        for pattern in crate::posture::DESTRUCTIVE_BASH_DENIES {
            assert_eq!(
                bash[*pattern], "deny",
                "a bounded leadership seat must still refuse `{pattern}`"
            );
        }
    }

    /// Every launch states the authority it runs under, and the three intents
    /// reach Paseo as three different modes.
    ///
    /// This is the whole of the "hundreds of permission prompts" fix. Before it,
    /// `agent run` carried no `--mode` at all, so every seat inherited whatever
    /// the provider defaulted to and asked the operator about every guarded tool
    /// call — a question Kontor had already answered by arming the work. The
    /// mutant this kills is the tempting one: omitting the flag for `supervised`
    /// because "that is the default anyway". It is only the default until it
    /// isn't, and a seat's authority may not depend on a provider's release
    /// notes.
    #[test]
    fn every_launch_declares_the_authority_it_runs_under() {
        let mode_of = |autonomy| {
            let command = PaseoCommand::agent_run(
                "wks_1",
                "/w/task-1",
                &route("claude", "claude-opus-5", None),
                autonomy,
                "t",
                &labels(),
                Some("agt_p"),
                "p",
            )
            .expect("the autonomy maps to a Paseo mode");
            let argv = command.argv().to_vec();
            let index = argv
                .iter()
                .position(|arg| arg == "--mode")
                .unwrap_or_else(|| panic!("{autonomy} declared no mode: {argv:?}"));
            argv[index + 1].clone()
        };

        assert_eq!(mode_of(SeatAutonomy::Supervised), "auto");
        assert_eq!(mode_of(SeatAutonomy::Bounded), "bypassPermissions");
        assert_eq!(mode_of(SeatAutonomy::Advisory), "plan");

        // Three intents, three spellings: a mapping that collapsed two of them
        // would silently give one seat another's authority.
        let modes: std::collections::BTreeSet<String> = [
            SeatAutonomy::Supervised,
            SeatAutonomy::Bounded,
            SeatAutonomy::Advisory,
        ]
        .into_iter()
        .map(mode_of)
        .collect();
        assert_eq!(modes.len(), 3, "two autonomy levels share one Paseo mode");
    }

    #[test]
    fn the_ledger_route_never_quotes_the_operators_work() {
        let command = PaseoCommand::agent_run(
            "wks_1",
            "/private/worktrees/secret-project",
            &route("codex", "gpt-5.6-sol", None),
            SeatAutonomy::Supervised,
            "KON-MVP-11 Implement",
            &labels(),
            Some("agt_orchestrator"),
            "the actual prompt",
        )
        .expect("Codex has a pinned permission mode");
        assert_eq!(command.route(), "agent run");
        assert!(!command.route().contains("the actual prompt"));
        assert!(!command.route().contains("secret-project"));
        // …while the dispatched argv, which only the transport sees, still
        // carries them.
        assert!(
            command
                .dispatched_argv()
                .iter()
                .any(|arg| arg == "the actual prompt")
        );
    }

    #[test]
    fn a_parent_agent_travels_in_the_environment_rather_than_a_flag() {
        let command = PaseoCommand::agent_run(
            "wks_1",
            "/w/task-1",
            &route("codex", "gpt-5.6-sol", None),
            SeatAutonomy::Supervised,
            "t",
            &labels(),
            Some("agt_orchestrator"),
            "p",
        )
        .expect("Codex has a pinned permission mode");
        assert_eq!(
            command.env(),
            [(PARENT_AGENT_ENV.to_owned(), "agt_orchestrator".to_owned())]
        );
    }

    /// Kontor already selected and attested the exact workspace. Its runtime
    /// configuration may still contain a caller left by another epic, but a
    /// top-level launch must not inherit it or create cross-epic parentage.
    #[test]
    fn a_top_level_launch_carries_no_ambient_caller() {
        let command = PaseoCommand::agent_run(
            "wks_1",
            "/w/task-1",
            &route("claude-b", "claude-opus-5", Some(EffortLevel::Xhigh)),
            SeatAutonomy::Supervised,
            "Architect · ASMA-7681",
            &labels(),
            None,
            "architect the task",
        )
        .expect("Claude Work has a pinned permission mode");

        assert!(command.env().is_empty());
        assert!(
            !command
                .argv()
                .iter()
                .any(|argument| { argument == "619d6f8a-0bbc-4b8d-a3ad-8e38a0cd8234" })
        );
    }

    #[test]
    fn a_missing_caller_refusal_preserves_only_the_exact_actionable_identity() {
        let caller = "619d6f8a-0bbc-4b8d-a3ad-8e38a0cd8234";
        let output = PaseoOutput::with_stderr(
            1,
            "stdout may also quote a credential-bearing host or prompt".to_owned(),
            format!(
                "credential-bearing host and prompt must disappear\nFailed to create agent: Caller agent {caller} not found"
            ),
        );
        let debug = format!("{output:?}");
        assert!(!debug.contains("credential-bearing"));
        assert!(!debug.contains("stdout may"));
        assert!(!debug.contains(caller));
        let refusal = output
            .parse::<serde_json::Value>("PaseoCliAgentStarted")
            .expect_err("Paseo refused the caller before creating an agent");

        assert_eq!(
            refusal,
            RuntimeError::CallerAgentNotFound {
                caller_agent_id: ExternalId::parse(caller).expect("a native caller id"),
            }
        );
        let rendered = refusal.to_string();
        assert!(rendered.contains(caller));
        assert!(!rendered.contains("credential-bearing"));
        assert!(!rendered.contains("prompt"));
    }

    #[test]
    fn a_flag_shaped_identifier_cannot_become_another_option() {
        // Paseo ids are opaque foreign strings. `--force` interpolated where a
        // workspace id belongs is an option, not a value.
        assert!(
            PaseoCommand::agent_archive("--force")
                .ensure_dispatchable()
                .is_err()
        );
        assert!(
            PaseoCommand::workspace_create("--isolation", "prj_1", "t")
                .ensure_dispatchable()
                .is_err()
        );
        // …and a command whose own flags sit next to each other is fine, which
        // a whole-argv scan would have refused.
        PaseoCommand::agent_run(
            "wks_1",
            "/w/task-1",
            &route("codex", "gpt-5.6-sol", None),
            SeatAutonomy::Supervised,
            "t",
            &labels(),
            Some("agt_p"),
            "p",
        )
        .expect("Codex has a pinned permission mode")
        .ensure_dispatchable()
        .expect("`--background --workspace wks_1` is an ordinary command");
        PaseoCommand::agent_stop("agt_1")
            .ensure_dispatchable()
            .expect("an ordinary id dispatches");
    }

    #[test]
    fn only_writes_are_counted_as_mutations() {
        assert!(!PaseoCommand::version().mutates());
        assert!(
            PaseoCommand::agent_run(
                "w",
                "/w/t",
                &route("codex", "gpt-5.6-sol", None),
                SeatAutonomy::Supervised,
                "t",
                &labels(),
                Some("agt_p"),
                "p",
            )
            .expect("Codex has a pinned permission mode")
            .mutates()
        );
        assert!(PaseoCommand::workspace_create("/w/t", "p", "t").mutates());
        assert!(PaseoCommand::agent_update_labels("agt_1", &labels()).mutates());
        assert!(!PaseoRpc::project_list("req-1".to_owned()).mutates);
        assert!(!PaseoRpc::daemon_status("req-1".to_owned()).mutates);
        assert!(PaseoRpc::project_add("req-1".to_owned(), "/w").mutates);
        assert!(PaseoRpc::send_message("req-1".to_owned(), "agt_1", "msg", "body").mutates);
    }

    #[test]
    fn every_request_carries_its_type_and_correlation_id_in_the_session_envelope() {
        let request = PaseoRpc::agent_fetch("req-1".to_owned(), "agt_1");
        let envelope = request.envelope();
        assert_eq!(envelope["type"], "session");
        assert_eq!(envelope["message"]["type"], "fetch_agent_request");
        assert_eq!(envelope["message"]["requestId"], "req-1");
        assert_eq!(envelope["message"]["agentId"], "agt_1");
        assert_eq!(request.response_type, "fetch_agent_response");
        assert_eq!(request.route(), "rpc fetch_agent_request");
    }

    /// ASMA-8433: the shape the Paseo 0.11.1 app sends (`invokePluginRpc`).
    #[test]
    fn the_zerosub_state_read_is_one_plugin_rpc() {
        let request = PaseoRpc::zerosub_state("req-1".to_owned());
        let message = &request.envelope()["message"];
        assert_eq!(message["type"], "plugin.rpc.invoke.request");
        assert_eq!(message["requestId"], "req-1");
        assert_eq!(message["pluginId"], "zerosub");
        assert_eq!(message["method"], "zerosub.state");
        assert_eq!(message["input"], serde_json::json!({}));
        assert_eq!(request.response_type, "plugin.rpc.invoke.response");
        assert!(!request.mutates);
    }

    #[test]
    fn the_hello_announces_protocol_and_capabilities_without_a_client_version() {
        let hello = PaseoLiveTransport::hello("kontor-plane-1");
        assert_eq!(hello["type"], "hello");
        assert_eq!(hello["clientId"], "kontor-plane-1");
        assert_eq!(hello["clientType"], "cli");
        assert_eq!(hello["protocolVersion"], 1);
        assert!(hello.get("appVersion").is_none());
        // The daemon's capability table spells this one snake_case; the
        // camelCase spelling is silently ignored, which is worse than an error.
        assert_eq!(hello["capabilities"]["selective_agent_timeline"], true);
        assert_eq!(
            hello["capabilities"]["timeline_replacement_invalidation"],
            true
        );
    }

    #[test]
    fn an_answer_for_another_request_or_of_another_type_is_refused_rather_than_read() {
        let request = PaseoRpc::agent_fetch("req-1".to_owned(), "agt_1");
        let mine = PaseoFrame::ok(
            "fetch_agent_response",
            "req-1".to_owned(),
            serde_json::json!({ "agent": null }),
        );
        mine.resolve::<serde_json::Value>(&request, "PaseoAgentAnswer")
            .expect("my own answer resolves");

        let theirs = PaseoFrame::ok(
            "fetch_agent_response",
            "req-2".to_owned(),
            serde_json::json!({ "agent": null }),
        );
        assert_eq!(
            theirs
                .resolve::<serde_json::Value>(&request, "PaseoAgentAnswer")
                .expect_err("another request's answer is not mine"),
            RuntimeError::Transport {
                rule: "answer carried another request's correlation id"
            }
        );

        // Same id, wrong kind of answer. This is the one an id-only check lets
        // through, and it is the one that decides a placement rule from a
        // frame about something else.
        let wrong_kind = PaseoFrame::ok(
            "fetch_workspaces_response",
            "req-1".to_owned(),
            serde_json::json!({ "entries": [] }),
        );
        assert_eq!(
            wrong_kind
                .resolve::<serde_json::Value>(&request, "PaseoAgentAnswer")
                .expect_err("a workspace page does not answer an agent fetch"),
            RuntimeError::Transport {
                rule: "answer was not the response type this request declared"
            }
        );
    }

    #[test]
    fn a_daemon_refusal_carries_no_payload() {
        let request = PaseoRpc::agent_fetch("req-1".to_owned(), "agt_1");
        let refused = PaseoFrame::failed(
            "req-1".to_owned(),
            "/Users/someone/secret-project".to_owned(),
        );
        let error = refused
            .resolve::<serde_json::Value>(&request, "PaseoAgentAnswer")
            .expect_err("a refusal is not an answer");
        assert!(!format!("{error:?}").contains("secret-project"));
    }

    #[test]
    fn a_non_zero_exit_is_a_channel_fact_and_reads_no_output() {
        let refused = PaseoOutput::new(1, "{\"agentId\":\"agt_1\"}".to_owned());
        assert_eq!(
            refused
                .parse::<serde_json::Value>("PaseoCliAgentStarted")
                .expect_err("a non-zero exit is not an answer"),
            RuntimeError::Transport {
                rule: "runtime refused the command"
            }
        );
        assert!(refused.version().is_err());
        assert_eq!(
            PaseoOutput::new(0, "0.8.0\n".to_owned())
                .version()
                .expect("a bare version string"),
            "0.8.0"
        );
    }

    #[test]
    fn a_live_transport_needs_an_executable_a_host_an_endpoint_and_a_client_id() {
        let host = || SecretString::from("127.0.0.1:6767".to_owned());
        assert!(
            PaseoLiveTransport::new("paseo", host(), PASEO_DEFAULT_ENDPOINT, "kon-1", 30).is_ok()
        );
        assert!(PaseoLiveTransport::new("", host(), PASEO_DEFAULT_ENDPOINT, "kon-1", 30).is_err());
        assert!(PaseoLiveTransport::new("paseo", host(), "", "kon-1", 30).is_err());
        assert!(PaseoLiveTransport::new("paseo", host(), PASEO_DEFAULT_ENDPOINT, "", 30).is_err());
        assert!(
            PaseoLiveTransport::new(
                "paseo",
                SecretString::from(String::new()),
                PASEO_DEFAULT_ENDPOINT,
                "kon-1",
                30
            )
            .is_err()
        );
    }

    #[test]
    fn a_live_transport_never_prints_its_host_target() {
        let transport = PaseoLiveTransport::new(
            "paseo",
            SecretString::from("tcp://u:p@host?password=secret".to_owned()),
            PASEO_DEFAULT_ENDPOINT,
            "kon-1",
            30,
        )
        .expect("a valid transport");
        let printed = format!("{transport:?}");
        assert!(!printed.contains("password=secret"), "got {printed}");
        assert!(!printed.contains("u:p@host"), "got {printed}");
    }

    #[tokio::test]
    async fn proof_stop_while_connecting_prevents_the_request_frame() {
        let dir = tempfile::tempdir().unwrap();
        let stop = dir.path().join("STOP");
        let marker = stop.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            ws.next().await.unwrap().unwrap();
            std::fs::write(marker, b"").unwrap();
            let info: serde_json::Value = serde_json::from_str(include_str!(
                "../tests/fixtures/paseo-0.8.0/protocol/server-info.json"
            ))
            .unwrap();
            ws.send(Message::Text(
                serde_json::json!({"type":"session","message":{"type":"status","payload":info}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            matches!(ws.next().await, Some(Ok(Message::Text(_))))
        });
        let transport = PaseoLiveTransport::new(
            "paseo",
            SecretString::from(address.to_string()),
            &format!("ws://{address}/ws"),
            "stop-on-connect",
            3,
        )
        .unwrap();
        let req = PaseoRpc::send_message("id".into(), "chat", "message", "test");
        assert!(!stop.exists());
        let outcome = transport.request_unless_stopped(&req, &stop).await;
        assert!(stop.exists());
        drop(transport);
        assert!(
            !tokio::time::timeout(Duration::from_secs(4), server)
                .await
                .unwrap()
                .unwrap()
        );
        assert!(outcome.unwrap().is_none());
    }

    #[tokio::test]
    async fn opening_a_live_connection_bumps_the_epoch() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("loopback listener");
        let address = listener.local_addr().expect("loopback address");
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.expect("client connection");
            let mut socket = tokio_tungstenite::accept_async(socket)
                .await
                .expect("WebSocket handshake");
            socket.next().await.expect("hello").expect("hello frame");
            let info: serde_json::Value = serde_json::from_str(include_str!(
                "../tests/fixtures/paseo-0.8.0/protocol/server-info.json"
            ))
            .expect("server identity fixture");
            socket
                .send(Message::Text(
                    serde_json::json!({
                        "type": "session",
                        "message": { "type": "status", "payload": info },
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .expect("server identity");
            let _ = socket.next().await;
        });
        let transport = PaseoLiveTransport::new(
            "paseo",
            SecretString::from(address.to_string()),
            &format!("ws://{address}/ws"),
            "epoch-bump-test",
            30,
        )
        .expect("test transport");
        assert_eq!(transport.connection_epoch(), 0);
        transport.server_identity().await.expect("the identity");
        assert_eq!(
            transport.connection_epoch(),
            1,
            "connect() publishes a new epoch so a mid-walk reconnect is visible"
        );
        server.abort();
    }

    /// A real socket is necessary here: the recorded transport never passes
    /// through the live reader's frame bound or its pending-request routing.
    async fn read_canonical_socket_answer(output_bytes: usize) -> RuntimeResult<PaseoFrame> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("loopback listener");
        let address = listener.local_addr().expect("loopback address");
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.expect("client connection");
            let mut socket = tokio_tungstenite::accept_async(socket)
                .await
                .expect("WebSocket handshake");
            socket.next().await.expect("hello").expect("hello frame");
            let info: serde_json::Value = serde_json::from_str(include_str!(
                "../tests/fixtures/paseo-0.8.0/protocol/server-info.json"
            ))
            .expect("server identity fixture");
            socket
                .send(Message::Text(
                    serde_json::json!({
                        "type": "session",
                        "message": { "type": "status", "payload": info },
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .expect("server identity");
            let request = socket
                .next()
                .await
                .expect("request")
                .expect("request frame");
            let request: serde_json::Value =
                serde_json::from_str(request.to_text().expect("text request"))
                    .expect("request JSON");
            assert_eq!(request["message"]["projection"], "canonical");
            socket
                .send(Message::Text(
                    serde_json::json!({
                        "type": "session",
                        "message": {
                            "type": "fetch_agent_timeline_response",
                            "payload": {
                                "requestId": request["message"]["requestId"],
                                "entries": [{ "item": { "type": "tool_call", "output": "x".repeat(output_bytes) } }],
                            },
                        },
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .expect("canonical answer");
            // Keep the connection open: an ignored reply must not look like a
            // fast disconnect. Production stayed connected and waited forever.
            let _ = socket.next().await;
        });
        let transport = PaseoLiveTransport::new(
            "paseo",
            SecretString::from(address.to_string()),
            &format!("ws://{address}/ws"),
            "canonical-frame-test",
            30,
        )
        .expect("test transport");
        let request = PaseoRpc::timeline_fetch(
            "canonical-frame-request".to_owned(),
            "agt_1",
            PaseoProjection::Canonical,
            PaseoDirection::Tail,
            None,
            1,
        );
        let answer =
            tokio::time::timeout(Duration::from_secs(2), transport.request(&request)).await;
        server.abort();
        answer.expect("a reply or explicit refusal must arrive before the request deadline")
    }

    #[tokio::test]
    async fn a_canonical_tool_output_over_one_megabyte_is_read_without_truncation() {
        // Live ASMA-8189 evidence contained a 1,146,605-byte tool event. Page
        // size 1 cannot make that event fit beneath the former 1 MiB ceiling.
        let output_bytes = 1_146_605;
        let answer = read_canonical_socket_answer(output_bytes)
            .await
            .expect("the canonical tool result is within the supported bound");
        let payload = answer.payload.expect("canonical payload");
        assert_eq!(
            payload["entries"][0]["item"]["output"].as_str(),
            Some("x".repeat(output_bytes).as_str())
        );
    }

    #[tokio::test]
    async fn an_oversized_canonical_socket_answer_fails_without_waiting_for_timeout() {
        assert_eq!(
            read_canonical_socket_answer(MAX_FRAME_BYTES + 1)
                .await
                .expect_err("a frame beyond the bound remains refused"),
            RuntimeError::Transport {
                rule: "frame exceeded the bounded frame size",
            }
        );
    }

    #[test]
    fn the_reader_routes_answers_by_id_and_streams_by_agent() {
        let multiplex = Multiplex::default();
        let (sender, mut receiver) = oneshot::channel();
        multiplex
            .pending
            .lock()
            .expect("lock")
            .insert("req-1".to_owned(), sender);

        // An unsolicited frame that arrives *before* the answer must not be
        // handed to the request that is waiting.
        multiplex.route(&serde_json::json!({
            "type": "agent_stream",
            "payload": { "agentId": "agt_1", "event": { "type": "timeline" }, "seq": 2 },
        }));
        assert!(
            receiver.try_recv().is_err(),
            "a pushed frame is not an answer"
        );

        multiplex.route(&serde_json::json!({
            "type": "fetch_agent_response",
            "payload": { "requestId": "req-1", "agent": null },
        }));
        let frame = receiver
            .try_recv()
            .expect("the answer arrives")
            .expect("the frame is within the bound");
        assert_eq!(frame.response_type, "fetch_agent_response");
        assert_eq!(frame.request_id, "req-1");

        // …and agent B's frame never lands in agent A's queue.
        multiplex.route(&serde_json::json!({
            "type": "agent_stream",
            "payload": { "agentId": "agt_2", "event": { "type": "timeline" }, "seq": 9 },
        }));
        assert_eq!(multiplex.drain_stream("agt_1").len(), 1);
        assert_eq!(multiplex.drain_stream("agt_2").len(), 1);
    }

    #[test]
    fn the_stream_queue_is_bounded() {
        let multiplex = Multiplex::default();
        for seq in 0..(MAX_STREAM_QUEUE + 10) {
            multiplex.route(&serde_json::json!({
                "type": "agent_stream",
                "payload": { "agentId": "agt_1", "event": { "type": "timeline" }, "seq": seq },
            }));
        }
        assert_eq!(multiplex.drain_stream("agt_1").len(), MAX_STREAM_QUEUE);
    }

    #[test]
    fn timeline_replacement_survives_overflow_and_coalesces_per_agent() {
        let multiplex = Multiplex::default();
        let replacement = |agent: &str, epoch: &str| {
            serde_json::json!({
                "type": "agent.timeline.replacement",
                "payload": { "agentId": agent, "epoch": epoch },
            })
        };
        multiplex.route(&replacement("agt_1", "first"));
        multiplex.route(&replacement("agt_2", "other"));
        for seq in 0..(MAX_STREAM_QUEUE + 10) {
            multiplex.route(&serde_json::json!({
                "type": "agent_stream",
                "payload": { "agentId": "agt_1", "event": { "type": "timeline" }, "seq": seq },
            }));
        }
        multiplex.route(&replacement("agt_1", "latest"));
        assert_eq!(
            multiplex.drain_stream("agt_1"),
            vec![replacement("agt_1", "latest")]
        );
        assert!(multiplex.drain_stream("agt_1").is_empty());
        assert_eq!(
            multiplex.drain_stream("agt_2"),
            vec![replacement("agt_2", "other")]
        );
        multiplex.route(&serde_json::json!({
            "type": "agent_stream", "payload": { "agentId": "agt_1", "seq": 1 },
        }));
        assert_eq!(multiplex.drain_stream("agt_1").len(), 1);
    }

    #[test]
    fn timeline_replacement_is_not_evicted_by_later_content() {
        let multiplex = Multiplex::default();
        let replacement = serde_json::json!({
            "type": "agent.timeline.replacement",
            "payload": { "agentId": "agt_1", "epoch": "new" },
        });
        multiplex.route(&replacement);
        for seq in 0..(MAX_STREAM_QUEUE + 10) {
            multiplex.route(&serde_json::json!({
                "type": "agent_stream", "payload": { "agentId": "agt_1", "seq": seq },
            }));
        }
        assert_eq!(multiplex.drain_stream("agt_1"), vec![replacement]);
    }

    #[test]
    fn an_rpc_error_is_a_refusal_rather_than_an_answer() {
        let multiplex = Multiplex::default();
        let (sender, mut receiver) = oneshot::channel();
        multiplex
            .pending
            .lock()
            .expect("lock")
            .insert("req-1".to_owned(), sender);
        multiplex.route(&serde_json::json!({
            "type": "rpc_error",
            "payload": { "requestId": "req-1", "error": "/Users/someone/secret" },
        }));
        let frame = receiver
            .try_recv()
            .expect("a refusal is delivered")
            .expect("the RPC refusal is a valid frame");
        assert!(frame.payload.is_none());
        assert!(!format!("{frame:?}").contains("secret"));
    }

    #[test]
    fn a_binary_or_malformed_or_oversized_frame_decodes_to_nothing() {
        assert!(decode_session_frame(&Message::Binary(vec![1, 2, 3].into())).is_none());
        assert!(decode_session_frame(&Message::Text("not json".into())).is_none());
        assert!(
            decode_session_frame(&Message::Text(
                serde_json::json!({ "type": "pong" }).to_string().into()
            ))
            .is_none()
        );
        let oversized = format!(
            "{{\"type\":\"session\",\"message\":{{\"pad\":\"{}\"}}}}",
            "x".repeat(MAX_FRAME_BYTES + 1)
        );
        assert!(decode_session_frame(&Message::Text(oversized.into())).is_none());
        assert!(
            decode_session_frame(&Message::Text(
                serde_json::json!({ "type": "session", "message": { "type": "status" } })
                    .to_string()
                    .into()
            ))
            .is_some()
        );
    }

    /// The delivery create speaks the envelope the live daemon already answers.
    ///
    /// No fixture can catch this. The recorded transport builds its reply from
    /// whatever `response_type` the request declared, so a create that declared
    /// the wrong one passes every test here and fails correlation against the
    /// real daemon — the same shape of blind spot as a permission field that is
    /// accepted and never applied. So it is pinned against
    /// [`PaseoRpc::hosted_seat_agent_create`], which is evidenced in production.
    #[test]
    fn the_delivery_create_matches_the_evidenced_create_envelope() {
        let rung = route("opencode", "deepseek/deepseek-v4-flash", None);
        let labels: BTreeMap<String, String> =
            [("kontor.role".to_owned(), "implement-a".to_owned())]
                .into_iter()
                .collect();
        let evidenced = PaseoRpc::hosted_seat_agent_create(
            "req-1".to_owned(),
            "wks_1",
            "/w/task-1",
            &route("claude", "claude-opus-5", None),
            "Lead",
            &labels,
            "go",
            None,
            "secret",
            SeatAutonomy::Supervised,
        )
        .expect("the evidenced create builds");

        let delivery = PaseoRpc::delivery_agent_create(DeliveryCreate {
            resolved_route: None,
            request_id: "req-1",
            workspace_id: "wks_1",
            canonical_cwd: "/w/task-1",
            model_rung: &rung,
            autonomy: SeatAutonomy::Bounded,
            title: "Implement",
            labels: &labels,
            allowances: &[],
            seat_mcp: None,
            serve_profile: "worker",
            binding_id: "bind-1",
            agent_run_id: "run-1",
            role_slot_id: "implement-a",
            prompt: "go",
            idempotent: false,
        })
        .expect("the delivery create builds");

        assert_eq!(
            delivery.rpc.request_type, evidenced.request_type,
            "same request type"
        );
        assert_eq!(
            delivery.rpc.response_type, evidenced.response_type,
            "and the same answer is expected: a create that declares a response \
             type the daemon never sends fails correlation on every launch"
        );

        // The fields the daemon reads from the top level, not from `config`.
        for key in ["workspaceId", "config", "initialPrompt", "labels"] {
            assert!(
                evidenced.message.get(key).is_some(),
                "the evidenced create carries `{key}` at the top level"
            );
            assert!(
                delivery.rpc.message.get(key).is_some(),
                "so the delivery create must too: `{key}`"
            );
        }
        assert_eq!(delivery.rpc.message["initialPrompt"], "go");
        assert_eq!(
            delivery.rpc.message["clientMessageId"], "bind-1",
            "derived from the launch, so a retry asks about the same turn"
        );
        assert!(
            delivery.rpc.message["config"]["providerOptions"]["permission"].is_object(),
            "and the posture rides in the session config"
        );
    }

    #[test]
    fn a_leading_operator_notice_does_not_stop_the_json_being_read() {
        // The CLI prints `Using workspace wks_…` on stdout before a launch's JSON,
        // so a whole-stream parse fails against the very build this adapter is
        // pinned to.
        let noisy = PaseoOutput::new(
            0,
            "Using workspace wks_1\n{\"agentId\":\"agt_1\",\"status\":\"created\"}\n".to_owned(),
        );
        let started: crate::wire::PaseoCliAgentStarted = noisy
            .parse("PaseoCliAgentStarted")
            .expect("the document is read");
        assert_eq!(started.agent_id, "agt_1");

        // …and a body that is not JSON from the first brace on is still a
        // refusal, so the tolerance is for the notice and nothing else.
        let broken = PaseoOutput::new(0, "Using workspace wks_1\n{not json".to_owned());
        assert!(
            broken
                .parse::<crate::wire::PaseoCliAgentStarted>("x")
                .is_err()
        );
        let empty = PaseoOutput::new(0, "Using workspace wks_1\n".to_owned());
        assert!(
            empty
                .parse::<crate::wire::PaseoCliAgentStarted>("x")
                .is_err()
        );
    }

    #[test]
    fn review_containment_supported_answers_claude_opencode_and_codex() {
        assert!(review_containment_supported("claude"));
        assert!(review_containment_supported("opencode"));
        assert!(!review_containment_supported("codex"));
    }
}
