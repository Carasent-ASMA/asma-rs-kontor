//! Models for the reviewer and the advisors, resolved from the fleet and this
//! computer's host routes every round.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use kontor_fleet::FleetSnapshot;
use kontor_fleet::host_routes::HostRoutes;

use crate::probe;
use crate::settings::{Model, Settings};

/// One route that was left out, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Omitted {
    /// The role it was resolved for.
    pub role: String,
    /// The model and account, or the role key when no chain is bound.
    pub route: String,
    /// Why it cannot receive code.
    pub reason: String,
}

impl Omitted {
    /// One log line.
    #[must_use]
    pub fn line(&self) -> String {
        format!("{}: {}: {}", self.role, self.route, self.reason)
    }
}

/// Ordered model lists for one round.
#[derive(Debug, Clone, Default)]
pub struct Models {
    /// Reviewer models, in chain order.
    pub reviewer: Vec<Model>,
    /// Advisor models by listed advisor name, in chain order.
    pub advisors: BTreeMap<String, Vec<Model>>,
}

/// The models of one round and every route left out.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    /// The models that may be used.
    pub models: Models,
    /// Routes left out with their reasons.
    pub omitted: Vec<Omitted>,
}

/// Read the fleet policy of one folder: a draft, or the activated policy when
/// `state_root` is given.
///
/// # Errors
/// Names the file or verification that failed.
pub fn load_policy(folder: &Path, state_root: Option<&Path>) -> Result<FleetSnapshot, String> {
    match state_root {
        Some(root) => kontor_fleet_activation::load(root)
            .map(|activated| activated.policy)
            .map_err(|error| format!("the active fleet policy could not be read: {error}")),
        None => {
            let text = fs::read_to_string(folder.join("orchestration/fleet.yml"))
                .map_err(|error| format!("orchestration/fleet.yml: {error}"))?;
            FleetSnapshot::parse_policy(&text)
                .map_err(|error| format!("orchestration/fleet.yml: {error}"))
        }
    }
}

/// Read this computer's host routes from the selected folder.
///
/// # Errors
/// Names the file or the invalid host entry.
pub fn load_host(folder: &Path) -> Result<HostRoutes, String> {
    let text = fs::read_to_string(folder.join("host.yml"))
        .map_err(|error| format!("host.yml: {error}"))?;
    HostRoutes::parse(&text).map_err(|error| format!("host.yml: {error}"))
}

/// Build one round's model lists from the fleet policy and host routes.
#[must_use]
pub fn models(settings: &Settings, policy: &FleetSnapshot, host: &HostRoutes) -> Plan {
    let mut plan = Plan::default();
    plan.models.reviewer = list(
        "reviewer",
        &settings.reviewer,
        settings,
        policy,
        host,
        &mut plan.omitted,
    );
    for advisor in &settings.advisors {
        let key = format!("advisor/{advisor}");
        let models = list(
            &format!("advisor {advisor}"),
            &key,
            settings,
            policy,
            host,
            &mut plan.omitted,
        );
        plan.models.advisors.insert(advisor.clone(), models);
    }
    plan
}

fn list(
    role: &str,
    key: &str,
    settings: &Settings,
    policy: &FleetSnapshot,
    host: &HostRoutes,
    omitted: &mut Vec<Omitted>,
) -> Vec<Model> {
    let Some(resolution) = policy.resolve(key) else {
        omitted.push(Omitted {
            role: role.to_owned(),
            route: key.to_owned(),
            reason: "the fleet binds no chain to this role".to_owned(),
        });
        return Vec::new();
    };
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut models = Vec::new();
    for route in resolution.routes {
        let company = route.vendor;
        let account = route.rung.provider.0;
        let model = route.rung.model.0;
        let route_name = format!("{company}/{model} on {account}");
        if !settings.companies.iter().any(|allowed| allowed == &company) {
            omitted.push(Omitted {
                role: role.to_owned(),
                route: route_name,
                reason: format!("company `{company}` is not in companies"),
            });
            continue;
        }
        let Some(provider) = host.provider_of(&account) else {
            omitted.push(Omitted {
                role: role.to_owned(),
                route: route_name,
                reason: format!("account `{account}` is not on this computer"),
            });
            continue;
        };
        if !kontor_runtime_paseo::review_containment_supported(provider) {
            omitted.push(Omitted {
                role: role.to_owned(),
                route: route_name,
                reason: format!("provider `{provider}` cannot be limited to reading"),
            });
            continue;
        }
        if seen.insert((provider.to_owned(), model.clone())) {
            models.push(Model {
                company: company.clone(),
                provider: provider.to_owned(),
                model,
                effort: route.rung.effort.map(|effort| effort.as_str().to_owned()),
            });
        }
    }
    models
}

/// Whether a working reviewer and every listed advisor from another company
/// remain after some models rest.
#[must_use]
pub fn pair_left(settings: &Settings, models: &Models, resting: &[Model]) -> bool {
    let reviewers: Vec<Model> = models
        .reviewer
        .iter()
        .filter(|model| !resting.contains(model))
        .cloned()
        .collect();
    let advisors: Vec<Vec<Model>> = settings
        .advisors
        .iter()
        .map(|name| {
            models
                .advisors
                .get(name)
                .into_iter()
                .flatten()
                .filter(|model| !resting.contains(model))
                .cloned()
                .collect()
        })
        .collect();
    !probe::paired(&reviewers, &advisors).is_empty()
}

/// The reviewer models that have a working model of another company for every
/// listed advisor.
#[must_use]
pub fn paired_reviewers(
    settings: &Settings,
    reviewers: &[Model],
    advisors: &BTreeMap<String, Vec<Model>>,
) -> Vec<Model> {
    let lists: Vec<Vec<Model>> = settings
        .advisors
        .iter()
        .map(|name| advisors.get(name).cloned().unwrap_or_default())
        .collect();
    probe::paired(reviewers, &lists)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const SETTINGS: &str = r"
reviewer: team/pr-review-desk/reviewer
advisors: [security, database, contracts]
max_advisors: 3
companies: [deepseek, meta, openai, anthropic]
timeout_minutes: 5
rules_skip: '\.md$'
no_text: '\.png$'
rules: []
";

    const FLEET: &str = r"
schema_version: 2
domains:
  deepseek: {provider: opencode, accounts: [opencode-deepseek, opencode-missing, opencode-deepseek2]}
  meta: {provider: opencode, accounts: [opencode-meta]}
  codex: {provider: codex, accounts: [codex-x]}
  claude: {provider: claude, accounts: [claude-x, claude-disabled]}
models:
  flash: {domain: deepseek, id: deepseek/flash, vendor: deepseek, efforts: [max]}
  ember: {domain: meta, id: meta/ember, vendor: meta}
  code: {domain: codex, id: codex/gpt, vendor: openai}
  son: {domain: claude, id: claude/son, vendor: anthropic}
chains:
  reviewer:
    - [flash@max]
    - [ember]
    - [code]
    - [son]
  security:
    - [ember]
    - [son]
    - [flash@max]
  database:
    - [son]
    - [flash@max]
  contracts:
    - [flash@max]
    - [ember]
bindings:
  team/pr-review-desk/reviewer: reviewer
  advisor/security: security
  advisor/database: database
  advisor/contracts: contracts
";

    const HOST: &str = r"
schema_version: 1
provider_accounts:
  opencode-deepseek:
    provider: opencode
    harness: paseo
    native_alias: example-a
    credential: env:EXAMPLE_A
    serves: {}
  opencode-deepseek2:
    provider: opencode
    harness: paseo
    native_alias: example-a2
    credential: env:EXAMPLE_A2
    serves: {}
  opencode-meta:
    provider: opencode
    harness: paseo
    native_alias: example-b
    credential: env:EXAMPLE_B
    serves: {}
  codex-x:
    provider: codex
    harness: paseo
    native_alias: example-c
    credential: env:EXAMPLE_C
    serves: {}
  claude-x:
    provider: claude
    harness: paseo
    native_alias: example-d
    credential: env:EXAMPLE_D
    serves: {}
  claude-disabled:
    provider: claude
    harness: paseo
    native_alias: example-e
    credential: env:EXAMPLE_E
    serves: {}
routes:
  deepseek: [opencode-deepseek, opencode-deepseek2]
  meta: [opencode-meta]
  codex: [codex-x]
  claude: [claude-x]
";

    fn model(company: &str, provider: &str, name: &str) -> Model {
        Model {
            company: company.to_owned(),
            provider: provider.to_owned(),
            model: name.to_owned(),
            effort: None,
        }
    }

    fn plan() -> Plan {
        let settings = Settings::parse(SETTINGS).unwrap();
        let policy = FleetSnapshot::parse_policy(FLEET).unwrap();
        let host = HostRoutes::parse(HOST).unwrap();
        models(&settings, &policy, &host)
    }

    #[test]
    fn models_follow_the_fleet_chains_in_order() {
        let plan = plan();
        let names = |list: &[Model]| {
            list.iter()
                .map(|model| {
                    (
                        model.company.clone(),
                        model.provider.clone(),
                        model.model.clone(),
                        model.effort.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&plan.models.reviewer),
            [
                (
                    "deepseek".to_owned(),
                    "opencode".to_owned(),
                    "deepseek/flash".to_owned(),
                    Some("max".to_owned())
                ),
                (
                    "meta".to_owned(),
                    "opencode".to_owned(),
                    "meta/ember".to_owned(),
                    None
                ),
                (
                    "anthropic".to_owned(),
                    "claude".to_owned(),
                    "claude/son".to_owned(),
                    None
                ),
            ]
        );
        assert_eq!(
            names(&plan.models.advisors["security"]),
            [
                (
                    "meta".to_owned(),
                    "opencode".to_owned(),
                    "meta/ember".to_owned(),
                    None
                ),
                (
                    "anthropic".to_owned(),
                    "claude".to_owned(),
                    "claude/son".to_owned(),
                    None
                ),
                (
                    "deepseek".to_owned(),
                    "opencode".to_owned(),
                    "deepseek/flash".to_owned(),
                    Some("max".to_owned())
                ),
            ]
        );
        assert_eq!(
            names(&plan.models.advisors["database"]),
            [
                (
                    "anthropic".to_owned(),
                    "claude".to_owned(),
                    "claude/son".to_owned(),
                    None
                ),
                (
                    "deepseek".to_owned(),
                    "opencode".to_owned(),
                    "deepseek/flash".to_owned(),
                    Some("max".to_owned())
                ),
            ]
        );
        // A missing host account, an unsupported provider and a disabled
        // account are all left out and named with the role and route.
        let omitted: Vec<String> = plan.omitted.iter().map(Omitted::line).collect();
        assert!(
            omitted.iter().any(|line| line.contains("reviewer")
                && line.contains("opencode-missing")
                && line.contains("not on this computer")),
            "{omitted:?}"
        );
        assert!(
            omitted.iter().any(|line| line.contains("reviewer")
                && line.contains("openai/codex/gpt")
                && line.contains("cannot be limited to reading")),
            "{omitted:?}"
        );
        assert!(
            omitted.iter().any(|line| line.contains("reviewer")
                && line.contains("claude-disabled")
                && line.contains("not on this computer")),
            "{omitted:?}"
        );
        assert!(!opencode_supported_false());
    }

    fn opencode_supported_false() -> bool {
        // Guard the provider helper so a second list cannot drift from review_containment.
        !kontor_runtime_paseo::review_containment_supported("opencode")
            || !kontor_runtime_paseo::review_containment_supported("claude")
            || kontor_runtime_paseo::review_containment_supported("codex")
    }

    #[test]
    fn companies_are_checked_before_any_route_is_used() {
        let settings = Settings::parse(&SETTINGS.replace(
            "companies: [deepseek, meta, openai, anthropic]",
            "companies: [deepseek]",
        ))
        .unwrap();
        let plan = models(
            &settings,
            &FleetSnapshot::parse_policy(FLEET).unwrap(),
            &HostRoutes::parse(HOST).unwrap(),
        );
        assert_eq!(
            plan.models.reviewer,
            [Model {
                company: "deepseek".to_owned(),
                provider: "opencode".to_owned(),
                model: "deepseek/flash".to_owned(),
                effort: Some("max".to_owned()),
            }]
        );
        for advisor in ["security", "database", "contracts"] {
            assert_eq!(
                plan.models.advisors[advisor],
                [Model {
                    company: "deepseek".to_owned(),
                    provider: "opencode".to_owned(),
                    model: "deepseek/flash".to_owned(),
                    effort: Some("max".to_owned()),
                }]
            );
        }
        let company_omitted = plan
            .omitted
            .iter()
            .filter(|omitted| omitted.reason.contains("is not in companies"))
            .count();
        assert!(company_omitted >= 4, "{:?}", plan.omitted);
    }

    #[test]
    fn missing_bindings_and_unbound_roles_are_named() {
        let policy =
            FleetSnapshot::parse_policy(&FLEET.replace("  advisor/database: database\n", ""))
                .unwrap();
        let settings = Settings::parse(SETTINGS).unwrap();
        let plan = models(&settings, &policy, &HostRoutes::parse(HOST).unwrap());
        assert!(plan.models.advisors["database"].is_empty());
        assert!(plan.omitted.iter().any(|omitted| {
            omitted.role == "advisor database"
                && omitted.reason.contains("binds no chain")
                && omitted.route == "advisor/database"
        }));
        let no_reviewer = FleetSnapshot::parse_policy(
            &FLEET.replace("  team/pr-review-desk/reviewer: reviewer\n", ""),
        )
        .unwrap();
        let plan = models(&settings, &no_reviewer, &HostRoutes::parse(HOST).unwrap());
        assert!(plan.models.reviewer.is_empty());
        assert!(plan.omitted.iter().any(|omitted| {
            omitted.role == "reviewer"
                && omitted.reason.contains("binds no chain")
                && omitted.route == "team/pr-review-desk/reviewer"
        }));
    }

    #[test]
    fn every_listed_advisor_needs_a_foreign_company_and_resting_one_model_can_break_a_pair() {
        let settings = Settings::parse(SETTINGS).unwrap();
        let plan = plan();
        let all = paired_reviewers(&settings, &plan.models.reviewer, &plan.models.advisors);
        assert_eq!(
            all.iter().map(|m| m.model.as_str()).collect::<Vec<_>>(),
            ["deepseek/flash", "meta/ember", "claude/son"]
        );
        // If database only has the same company as the reviewer, that reviewer is dropped.
        let mut advisors = plan.models.advisors.clone();
        advisors.insert(
            "database".to_owned(),
            vec![model("deepseek", "opencode", "deepseek/flash")],
        );
        let paired = paired_reviewers(&settings, &plan.models.reviewer, &advisors);
        assert!(
            paired.iter().all(|model| model.company != "deepseek"),
            "{paired:?}"
        );
        assert_eq!(paired.len(), 2);
        // Resting the only foreign advisor for a reviewer breaks its pair.
        let resting = [model("anthropic", "claude", "claude/son")];
        assert!(pair_left(&settings, &plan.models, &resting));
        let resting = [
            model("anthropic", "claude", "claude/son"),
            model("deepseek", "opencode", "deepseek/flash"),
            model("meta", "opencode", "meta/ember"),
        ];
        assert!(!pair_left(&settings, &plan.models, &resting));
    }

    #[test]
    fn policy_comes_from_the_activation_in_the_server_and_the_draft_by_hand() {
        let folder = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("orchestration")).unwrap();
        std::fs::write(folder.path().join("orchestration/fleet.yml"), FLEET).unwrap();
        let draft = load_policy(folder.path(), None).unwrap();
        assert_eq!(
            draft
                .resolve("team/pr-review-desk/reviewer")
                .unwrap()
                .routes
                .len(),
            7
        );

        let active_yaml = FLEET.replace(
            "  reviewer:\n    - [flash@max]\n    - [ember]\n    - [code]\n    - [son]",
            "  reviewer:\n    - [son]\n    - [ember]",
        );
        activate(state.path(), &active_yaml);
        let active = load_policy(folder.path(), Some(state.path())).unwrap();
        assert_eq!(
            active
                .resolve("team/pr-review-desk/reviewer")
                .unwrap()
                .routes
                .iter()
                .map(|route| route.rung.model.0.as_str())
                .collect::<Vec<_>>(),
            ["claude/son", "claude/son", "meta/ember"]
        );
        // A changed active policy is read again without touching the draft.
        let next_yaml = active_yaml.replace(
            "  reviewer:\n    - [son]\n    - [ember]",
            "  reviewer:\n    - [flash@max]",
        );
        activate(state.path(), &next_yaml);
        let next = load_policy(folder.path(), Some(state.path())).unwrap();
        assert_eq!(
            next.resolve("team/pr-review-desk/reviewer")
                .unwrap()
                .routes
                .iter()
                .map(|route| route.rung.model.0.as_str())
                .collect::<Vec<_>>(),
            ["deepseek/flash", "deepseek/flash", "deepseek/flash"]
        );
        // Draft and active are independent.
        std::fs::write(folder.path().join("orchestration/fleet.yml"), "not: [valid").unwrap();
        assert!(load_policy(folder.path(), Some(state.path())).is_ok());
        let error = load_policy(folder.path(), None).unwrap_err();
        assert!(error.contains("orchestration/fleet.yml"), "{error}");

        // A broken activation names the active policy read failure.
        std::fs::write(state.path().join("fleet-activation.json"), "{}").unwrap();
        let error = load_policy(folder.path(), Some(state.path())).unwrap_err();
        assert!(error.contains("active fleet policy"), "{error}");

        // Host routes are read from the folder and refuse a missing file.
        std::fs::write(folder.path().join("host.yml"), HOST).unwrap();
        let host = load_host(folder.path()).unwrap();
        assert_eq!(host.provider_of("claude-x"), Some("claude"));
        assert_eq!(host.provider_of("claude-disabled"), None);
        assert_eq!(host.provider_of("missing"), None);
        std::fs::remove_file(folder.path().join("host.yml")).unwrap();
        assert!(load_host(folder.path()).unwrap_err().contains("host.yml"));
    }

    fn activate(state: &Path, yaml: &str) {
        use kontor_fleet_activation::{
            ACTIVATION_V1, FLEET_ACTIVATION_FILE, FLEET_HISTORY_DIR, FleetActivation,
        };
        let snapshot = FleetSnapshot::parse_policy(yaml).unwrap();
        let hash = snapshot.hash().clone();
        let history = state.join(FLEET_HISTORY_DIR);
        std::fs::create_dir_all(&history).unwrap();
        let path = history.join(format!("{hash}.yml"));
        std::fs::write(&path, yaml).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let record = FleetActivation {
            schema_version: ACTIVATION_V1,
            source_bundle_hash: None,
            policy_hash: hash,
            policy_schema_version: 2,
            core_team_revision_hash: None,
            activated_at: "2026-12-26T00:00:00Z".to_owned(),
        };
        let record_path = state.join(FLEET_ACTIVATION_FILE);
        std::fs::write(&record_path, serde_json::to_vec_pretty(&record).unwrap()).unwrap();
        std::fs::set_permissions(&record_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}
