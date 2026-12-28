//! Models for the reviewer and the advisors, resolved from the fleet and this
//! computer's host routes every round.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use jiff::Timestamp;
use kontor_fleet::host_routes::{HostRoutes, QualificationSet, RuntimeMatrix};
use kontor_fleet::{FleetError, FleetSnapshot};

use crate::probe;
use crate::settings::{Model, Settings, check_companies};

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

/// The fleet policy and the route authority it was activated with.
#[derive(Debug)]
pub struct Policy {
    /// The validated policy.
    pub snapshot: FleetSnapshot,
    /// The runtime pairs this project allows.
    pub matrix: RuntimeMatrix,
    /// The qualified routes, when the activation carries them.
    pub qualifications: Option<QualificationSet>,
}

/// Read the fleet policy of one folder: a draft with its own runtime matrix and
/// qualifications, or the activated policy bundle when `state_root` is given.
///
/// # Errors
/// Names the file or verification that failed.
pub fn load_policy(folder: &Path, state_root: Option<&Path>) -> Result<Policy, String> {
    match state_root {
        Some(root) => {
            let activated = kontor_fleet_activation::load(root)
                .map_err(|error| format!("the active fleet policy could not be read: {error}"))?;
            let bundle = activated.bundle.as_ref().ok_or(
                "the active fleet policy has no bundle for its route matrix and qualifications",
            )?;
            let matrix = kontor_fleet_activation::routes::read_matrix(root, &bundle.manifest)
                .map_err(|error| {
                    format!("the active fleet route matrix could not be read: {error}")
                })?;
            let qualifications = kontor_fleet_activation::routes::read_qualifications(
                root,
                &bundle.manifest,
                &activated.policy,
                &activated.record,
            )
            .map_err(|error| {
                format!("the active fleet route qualifications could not be read: {error}")
            })?;
            Ok(Policy {
                snapshot: activated.policy,
                matrix,
                qualifications,
            })
        }
        None => {
            let text = fs::read_to_string(folder.join("orchestration/fleet.yml"))
                .map_err(|error| format!("orchestration/fleet.yml: {error}"))?;
            let snapshot = FleetSnapshot::parse_policy(&text)
                .map_err(|error| format!("orchestration/fleet.yml: {error}"))?;
            let text = fs::read_to_string(folder.join("orchestration/orchestration.yml"))
                .map_err(|error| format!("orchestration/orchestration.yml: {error}"))?;
            let matrix = RuntimeMatrix::parse(&text)
                .map_err(|error| format!("orchestration/orchestration.yml: {error}"))?;
            let qualification_file = folder.join("orchestration/route-qualifications.yml");
            let qualifications = if qualification_file.exists() {
                let text = fs::read_to_string(&qualification_file)
                    .map_err(|error| format!("orchestration/route-qualifications.yml: {error}"))?;
                Some(
                    QualificationSet::parse(&text, &snapshot).map_err(|error| {
                        format!("orchestration/route-qualifications.yml: {error}")
                    })?,
                )
            } else {
                None
            };
            Ok(Policy {
                snapshot,
                matrix,
                qualifications,
            })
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

/// Check exactly the inputs a draft desk would use, without spending a session.
///
/// # Errors
/// Returns the parser diagnostic or the unbound role. Temporary loss of a
/// company is advisory and never prevents a configuration change.
pub fn check_folder(folder: &Path) -> Result<Vec<String>, String> {
    let config = crate::roles::DeskConfig::from_folder(folder)?;
    let policy = load_policy(folder, None)?;
    let settings = &config.settings;
    for key in std::iter::once(settings.reviewer.clone()).chain(
        settings
            .advisors
            .iter()
            .map(|name| format!("advisor/{name}")),
    ) {
        if policy.snapshot.resolve(&key).is_none() {
            return Err(format!("orchestration/fleet.yml has no binding for {key}"));
        }
    }
    let plan = models(settings, &policy, &load_host(folder)?, Timestamp::now());
    Ok(coverage_warnings(settings, &plan.models))
}

fn coverage_warnings(settings: &Settings, models: &Models) -> Vec<String> {
    let mut warnings = Vec::new();
    let companies: BTreeSet<_> = models
        .reviewer
        .iter()
        .chain(models.advisors.values().flatten())
        .map(|m| m.company.as_str())
        .collect();
    for outage in std::iter::once(None).chain(companies.into_iter().map(Some)) {
        let keep = |list: &[Model]| {
            list.iter()
                .filter(|m| Some(m.company.as_str()) != outage)
                .cloned()
                .collect::<Vec<_>>()
        };
        let reviewers = keep(&models.reviewer);
        let advisors = models
            .advisors
            .iter()
            .map(|(key, list)| (key.clone(), keep(list)))
            .collect();
        let scope = outage.map_or_else(
            || "Review desk".to_owned(),
            |c| format!("Review desk without {c}"),
        );
        if reviewers.is_empty() {
            warnings.push(format!("{scope} has no eligible reviewer."));
        } else if paired_reviewers(settings, &reviewers, &advisors).is_empty() {
            let missing = missing_advisors(settings, &reviewers, &advisors);
            if missing.is_empty() {
                warnings.push(format!("{scope} has no reviewer covering every specialty."));
            } else {
                warnings.push(format!(
                    "{scope} lacks independent advice for {}.",
                    missing.join(", ")
                ));
            }
        }
    }
    warnings
}

/// Build one round's model lists from the fleet policy and host routes.
#[must_use]
pub fn models(settings: &Settings, policy: &Policy, host: &HostRoutes, now: Timestamp) -> Plan {
    let mut plan = Plan::default();
    plan.models.reviewer = list(
        "reviewer",
        &settings.reviewer,
        settings,
        policy,
        host,
        now,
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
            now,
            &mut plan.omitted,
        );
        plan.models.advisors.insert(advisor.clone(), models);
    }
    plan
}

fn omit(omitted: &mut Vec<Omitted>, role: &str, route: &str, reason: String) {
    omitted.push(Omitted {
        role: role.to_owned(),
        route: route.to_owned(),
        reason,
    });
}

fn list(
    role: &str,
    key: &str,
    settings: &Settings,
    policy: &Policy,
    host: &HostRoutes,
    now: Timestamp,
    omitted: &mut Vec<Omitted>,
) -> Vec<Model> {
    let Some(resolution) = policy.snapshot.resolve(key) else {
        omit(
            omitted,
            role,
            key,
            "the fleet binds no chain to this role".to_owned(),
        );
        return Vec::new();
    };
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut models = Vec::new();
    for route in resolution.routes {
        let company = route.vendor.clone();
        let account = &route.rung.provider.0;
        let canonical_model = &route.rung.model.0;
        let route_name = format!("{company}/{canonical_model} on {account}");
        if let Err(reason) = check_companies(&settings.companies, &company, canonical_model) {
            omit(omitted, role, &route_name, reason);
            continue;
        }
        let resolved = match host.resolve(
            &policy.snapshot,
            &route.rung,
            &policy.matrix,
            policy.qualifications.as_ref(),
            now,
        ) {
            Ok(resolved) => resolved,
            Err(FleetError::Invalid { rule }) => {
                omit(omitted, role, &route_name, rule.to_owned());
                continue;
            }
            Err(error) => {
                omit(omitted, role, &route_name, error.to_string());
                continue;
            }
        };
        let company = resolved.canonical_vendor.clone();
        if let Err(reason) =
            check_companies(&settings.companies, &company, &resolved.route_model_id)
        {
            omit(omitted, role, &route_name, reason);
            continue;
        }
        if !kontor_runtime_paseo::review_containment_supported(&resolved.native_alias) {
            omit(
                omitted,
                role,
                &route_name,
                format!(
                    "provider `{}` cannot be limited to reading",
                    resolved.native_alias
                ),
            );
            continue;
        }
        let provider = resolved.native_alias.clone();
        let model = resolved.route_model_id.clone();
        if seen.insert((provider.clone(), model.clone())) {
            models.push(Model {
                company,
                provider,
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

/// Pick the reviewers one round may launch: fully covered reviewers first as
/// before, otherwise only passed eligible reviewers for a general review.
/// Every model here already passed its limits test and may run now.
#[must_use]
pub fn select_reviewers(
    settings: &Settings,
    passed_reviewers: &[Model],
    passed_advisors: &BTreeMap<String, Vec<Model>>,
) -> (Vec<Model>, bool) {
    let covered = paired_reviewers(settings, passed_reviewers, passed_advisors);
    if covered.is_empty() {
        (passed_reviewers.to_vec(), false)
    } else {
        (covered, true)
    }
}

/// Listed advisors that no selected reviewer can consult from another company
/// with the passed advisor models. An advisor irrelevant to a change is still
/// never required by the review itself.
#[must_use]
pub fn missing_advisors(
    settings: &Settings,
    reviewers: &[Model],
    passed_advisors: &BTreeMap<String, Vec<Model>>,
) -> Vec<String> {
    settings
        .advisors
        .iter()
        .filter(|name| {
            !reviewers.iter().any(|reviewer| {
                passed_advisors
                    .get(*name)
                    .is_some_and(|models| models.iter().any(|model| model.independent_of(reviewer)))
            })
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use crate::test_support::{ORCHESTRATION, SETTINGS, activate, activate_routes};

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
  code: {domain: codex, id: openai/gpt, vendor: openai}
  son: {domain: claude, id: anthropic/son, vendor: anthropic}
  gated: {domain: deepseek, id: gateway/flash, vendor: deepseek}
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
  gateway:
    - [gated]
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
    harness: opencode
    native_alias: opencode-primary
    credential: env:EXAMPLE_A
    serves:
      flash: deepseek/flash
      gated: gateway/flash
  opencode-deepseek2:
    provider: opencode
    harness: opencode
    native_alias: opencode-primary
    credential: env:EXAMPLE_A2
    serves:
      flash: deepseek/flash
      gated: gateway/flash
  opencode-missing:
    provider: opencode
    harness: opencode
    native_alias: opencode-missing
    credential: env:EXAMPLE_M
    serves:
      flash: deepseek/flash
  opencode-meta:
    provider: opencode
    harness: opencode
    native_alias: opencode-secondary
    credential: env:EXAMPLE_B
    serves:
      ember: meta/ember
  codex-x:
    provider: codex
    harness: paseo
    native_alias: codex-main
    credential: env:EXAMPLE_C
    serves:
      code: openai/gpt
  claude-x:
    provider: claude
    harness: paseo
    native_alias: claude-main
    credential: env:EXAMPLE_D
    serves:
      son: anthropic/son
  claude-disabled:
    provider: claude
    harness: paseo
    native_alias: claude-disabled
    credential: env:EXAMPLE_E
    serves:
      son: anthropic/son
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

    fn policy(yaml: &str) -> Policy {
        let snapshot = FleetSnapshot::parse_policy(yaml).unwrap();
        Policy {
            snapshot,
            matrix: RuntimeMatrix::parse(ORCHESTRATION).unwrap(),
            qualifications: None,
        }
    }

    fn plan_with(settings: &str, yaml: &str, host: &str) -> Plan {
        let settings = Settings::parse(settings).unwrap();
        let policy = policy(yaml);
        let host = HostRoutes::parse(host).unwrap();
        models(&settings, &policy, &host, Timestamp::now())
    }

    fn plan() -> Plan {
        plan_with(SETTINGS, FLEET, HOST)
    }

    fn described(list: &[Model]) -> Vec<(&str, &str, &str, Option<&str>)> {
        list.iter()
            .map(|model| {
                (
                    model.company.as_str(),
                    model.provider.as_str(),
                    model.model.as_str(),
                    model.effort.as_deref(),
                )
            })
            .collect()
    }

    #[test]
    fn models_follow_the_fleet_chains_with_native_alias_and_model_id() {
        let plan = plan();
        assert_eq!(
            described(&plan.models.reviewer),
            [
                (
                    "deepseek",
                    "opencode-primary",
                    "deepseek/flash",
                    Some("max")
                ),
                ("meta", "opencode-secondary", "meta/ember", None),
                ("anthropic", "claude-main", "anthropic/son", None),
            ]
        );
        assert_eq!(
            described(&plan.models.advisors["security"]),
            [
                ("meta", "opencode-secondary", "meta/ember", None),
                ("anthropic", "claude-main", "anthropic/son", None),
                (
                    "deepseek",
                    "opencode-primary",
                    "deepseek/flash",
                    Some("max")
                ),
            ]
        );
        assert_eq!(
            described(&plan.models.advisors["database"]),
            [
                ("anthropic", "claude-main", "anthropic/son", None),
                (
                    "deepseek",
                    "opencode-primary",
                    "deepseek/flash",
                    Some("max")
                ),
            ]
        );
        let omitted: Vec<String> = plan.omitted.iter().map(Omitted::line).collect();
        assert!(
            omitted.iter().any(|line| line.contains("reviewer")
                && line.contains("opencode-missing")
                && line.contains("host_route_slot_unavailable")),
            "{omitted:?}"
        );
        assert!(
            omitted.iter().any(|line| line.contains("reviewer")
                && line.contains("openai/openai/gpt")
                && line.contains("cannot be limited to reading")),
            "{omitted:?}"
        );
        assert!(
            omitted.iter().any(|line| line.contains("reviewer")
                && line.contains("claude-disabled")
                && line.contains("host_route_slot_unavailable")),
            "{omitted:?}"
        );
        assert!(kontor_runtime_paseo::review_containment_supported(
            "opencode"
        ));
        assert!(kontor_runtime_paseo::review_containment_supported("claude"));
        assert!(!kontor_runtime_paseo::review_containment_supported("codex"));
    }

    #[test]
    fn containment_uses_the_native_alias_started_by_paseo() {
        let host = HOST.replace(
            "    native_alias: claude-main\n",
            "    native_alias: desk-laptop\n",
        );
        let plan = plan_with(SETTINGS, FLEET, &host);
        assert!(
            plan.omitted.iter().any(|omitted| {
                omitted.role == "reviewer"
                    && omitted.route.contains("anthropic/son")
                    && omitted
                        .reason
                        .contains("provider `desk-laptop` cannot be limited to reading")
            }),
            "{:?}",
            plan.omitted
        );
        assert!(
            plan.models
                .reviewer
                .iter()
                .all(|model| model.provider != "desk-laptop"),
            "{:?}",
            plan.models.reviewer
        );
    }

    #[test]
    fn runtime_matrix_comes_from_the_active_bundle_or_the_draft_file() {
        let folder = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("orchestration")).unwrap();
        std::fs::write(folder.path().join("orchestration/fleet.yml"), FLEET).unwrap();
        std::fs::write(
            folder.path().join("orchestration/orchestration.yml"),
            ORCHESTRATION,
        )
        .unwrap();
        let claude_only = "schema_version: 1\nproject:\n  runtime:\n    matrix:\n      - {harness: paseo, provider: claude}\n";
        activate_routes(state.path(), FLEET, claude_only, None);
        let settings = Settings::parse(SETTINGS).unwrap();
        let host = HostRoutes::parse(HOST).unwrap();
        let active = load_policy(folder.path(), Some(state.path())).unwrap();
        let active_plan = models(&settings, &active, &host, Timestamp::now());
        assert!(
            active_plan.omitted.iter().any(|omitted| {
                omitted.role == "reviewer"
                    && omitted.route.contains("deepseek/flash")
                    && omitted.reason == "runtime_pair_not_allowed"
            }),
            "{:?}",
            active_plan.omitted
        );
        assert!(
            active_plan
                .models
                .reviewer
                .iter()
                .all(|model| model.provider == "claude-main"),
            "{:?}",
            active_plan.models.reviewer
        );

        let draft = load_policy(folder.path(), None).unwrap();
        let draft_plan = models(&settings, &draft, &host, Timestamp::now());
        assert!(
            draft_plan
                .models
                .reviewer
                .iter()
                .any(|model| model.provider == "opencode-primary"),
            "{:?}",
            draft_plan.models.reviewer
        );
    }

    #[test]
    fn a_host_refusal_names_its_rule_and_a_missing_serve_is_not_started() {
        let host = HOST.replace("      son: anthropic/son\n", "");
        let plan = plan_with(SETTINGS, FLEET, &host);
        assert!(
            plan.omitted.iter().any(|omitted| {
                omitted.role == "reviewer"
                    && omitted.route.contains("anthropic/son")
                    && omitted.reason == "route_not_served"
            }),
            "{:?}",
            plan.omitted
        );
        assert!(
            plan.models
                .reviewer
                .iter()
                .all(|model| model.model != "anthropic/son")
        );
        let matrix = "schema_version: 1\nproject:\n  runtime:\n    matrix:\n      - {harness: paseo, provider: claude}\n";
        let host = HostRoutes::parse(HOST).unwrap();
        let snapshot = FleetSnapshot::parse_policy(FLEET).unwrap();
        let policy = Policy {
            snapshot,
            matrix: RuntimeMatrix::parse(matrix).unwrap(),
            qualifications: None,
        };
        let settings = Settings::parse(SETTINGS).unwrap();
        let plan = models(&settings, &policy, &host, Timestamp::now());
        assert!(
            plan.omitted.iter().any(|omitted| {
                omitted.role == "reviewer"
                    && omitted.route.contains("deepseek/flash")
                    && omitted.reason == "runtime_pair_not_allowed"
            }),
            "{:?}",
            plan.omitted
        );
        assert!(
            plan.models
                .reviewer
                .iter()
                .all(|model| model.company != "deepseek")
        );
    }

    #[test]
    fn host_effort_and_qualification_checks_are_used() {
        let host = HOST
            .replace(
                "  opencode-deepseek:\n    provider: opencode\n    harness: opencode\n    native_alias: opencode-primary\n    credential: env:EXAMPLE_A\n    serves:",
                "  opencode-deepseek:\n    provider: opencode\n    harness: opencode\n    native_alias: opencode-primary\n    credential: env:EXAMPLE_A\n    efforts: [high]\n    serves:",
            )
            .replace(
                "  opencode-deepseek2:\n    provider: opencode\n    harness: opencode\n    native_alias: opencode-primary\n    credential: env:EXAMPLE_A2\n    serves:",
                "  opencode-deepseek2:\n    provider: opencode\n    harness: opencode\n    native_alias: opencode-primary\n    credential: env:EXAMPLE_A2\n    efforts: [high]\n    serves:",
            );
        let plan = plan_with(SETTINGS, FLEET, &host);
        assert!(
            plan.omitted.iter().any(|omitted| {
                omitted.role == "reviewer"
                    && omitted.route.contains("deepseek/flash")
                    && omitted.reason == "route_effort_unsupported"
            }),
            "{:?}",
            plan.omitted
        );

        let folder = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let qualified = HOST.replace(
            "      flash: deepseek/flash\n      gated: gateway/flash\n",
            "      flash: deepseek-flash-qualified\n      gated: gateway/flash\n",
        );
        let qualified = qualified.replace(
            "    native_alias: opencode-primary\n    credential: env:EXAMPLE_A\n    serves:",
            "    native_alias: opencode-primary\n    credential: env:EXAMPLE_A\n    qualification: 'opencode@1'\n    serves:",
        );
        let qualified = qualified.replace(
            "  deepseek: [opencode-deepseek, opencode-deepseek2]",
            "  deepseek: [opencode-deepseek]",
        );
        let hash = kontor_core::id::ContentHash::of(
            b"route=opencode\nharness=opencode\nmodel=flash\ncanonical_model_id=deepseek/flash\ncanonical_vendor=deepseek\nroute_model_id=deepseek-flash-qualified\nefforts=max\nrevision=1",
        );
        let qualification = format!(
            "schema_version: 1\nrecords:\n  - route: opencode\n    harness: opencode\n    model: flash\n    canonical_model_id: deepseek/flash\n    canonical_vendor: deepseek\n    route_model_id: deepseek-flash-qualified\n    efforts: [max]\n    revision: '1'\n    record_hash: '{hash}'\n"
        );
        let fleet = FLEET;
        std::fs::create_dir_all(folder.path().join("orchestration")).unwrap();
        std::fs::write(folder.path().join("orchestration/fleet.yml"), fleet).unwrap();
        std::fs::write(
            folder.path().join("orchestration/orchestration.yml"),
            ORCHESTRATION,
        )
        .unwrap();
        std::fs::write(
            folder.path().join("orchestration/route-qualifications.yml"),
            &qualification,
        )
        .unwrap();
        let host_routes = HostRoutes::parse(&qualified).unwrap();
        let settings = Settings::parse(SETTINGS).unwrap();
        let draft = load_policy(folder.path(), None).unwrap();
        let plan = models(&settings, &draft, &host_routes, Timestamp::now());
        assert!(
            plan.omitted.iter().any(|omitted| {
                omitted.role == "reviewer" && omitted.reason == "route_qualification_unproven"
            }),
            "{:?}",
            plan.omitted
        );
        activate_routes(state.path(), fleet, ORCHESTRATION, Some(&qualification));
        let active = load_policy(folder.path(), Some(state.path())).unwrap();
        let plan = models(&settings, &active, &host_routes, Timestamp::now());
        assert_eq!(
            described(&plan.models.reviewer)[0],
            (
                "deepseek",
                "opencode-primary",
                "deepseek-flash-qualified",
                Some("max")
            )
        );
    }

    #[test]
    fn a_gateway_service_must_also_be_allowed() {
        let fleet = FLEET.replace(
            "  advisor/security: security",
            "  advisor/security: gateway",
        );
        let maker_only = plan_with(SETTINGS, &fleet, HOST);
        assert!(maker_only.models.advisors["security"].is_empty());
        assert!(
            maker_only.omitted.iter().any(|omitted| {
                omitted.role == "advisor security"
                    && omitted.route.contains("gateway/flash")
                    && omitted
                        .reason
                        .contains("service `gateway` is not in companies")
            }),
            "{:?}",
            maker_only.omitted
        );
        let both_settings = SETTINGS.replace(
            "companies: [deepseek, meta, openai, anthropic]",
            "companies: [deepseek, meta, openai, anthropic, gateway]",
        );
        let both = plan_with(&both_settings, &fleet, HOST);
        assert_eq!(
            described(&both.models.advisors["security"]),
            [("deepseek", "opencode-primary", "gateway/flash", None)]
        );
    }

    #[test]
    fn a_qualified_served_name_service_must_also_be_allowed() {
        let qualified = HOST
            .replace(
                "      flash: deepseek/flash\n      gated: gateway/flash\n",
                "      flash: gateway/flash-qualified\n      gated: gateway/flash\n",
            )
            .replace(
                "    native_alias: opencode-primary\n    credential: env:EXAMPLE_A\n    serves:",
                "    native_alias: opencode-primary\n    credential: env:EXAMPLE_A\n    qualification: 'opencode@1'\n    serves:",
            )
            .replace(
                "  deepseek: [opencode-deepseek, opencode-deepseek2]",
                "  deepseek: [opencode-deepseek]",
            );
        let hash = kontor_core::id::ContentHash::of(
            b"route=opencode\nharness=opencode\nmodel=flash\ncanonical_model_id=deepseek/flash\ncanonical_vendor=deepseek\nroute_model_id=gateway/flash-qualified\nefforts=max\nrevision=1",
        );
        let qualification = format!(
            "schema_version: 1\nrecords:\n  - route: opencode\n    harness: opencode\n    model: flash\n    canonical_model_id: deepseek/flash\n    canonical_vendor: deepseek\n    route_model_id: gateway/flash-qualified\n    efforts: [max]\n    revision: '1'\n    record_hash: '{hash}'\n"
        );
        let folder = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("orchestration")).unwrap();
        std::fs::write(folder.path().join("orchestration/fleet.yml"), FLEET).unwrap();
        std::fs::write(
            folder.path().join("orchestration/orchestration.yml"),
            ORCHESTRATION,
        )
        .unwrap();
        std::fs::write(
            folder.path().join("orchestration/route-qualifications.yml"),
            &qualification,
        )
        .unwrap();
        activate_routes(state.path(), FLEET, ORCHESTRATION, Some(&qualification));
        let active = load_policy(folder.path(), Some(state.path())).unwrap();
        let host = HostRoutes::parse(&qualified).unwrap();
        let settings = Settings::parse(SETTINGS).unwrap();
        let plan = models(&settings, &active, &host, Timestamp::now());
        assert!(
            plan.omitted.iter().any(|omitted| {
                omitted.role == "reviewer"
                    && omitted.reason == "service `gateway` is not in companies"
            }),
            "{:?}",
            plan.omitted
        );
        assert!(
            plan.models
                .reviewer
                .iter()
                .all(|model| model.model != "gateway/flash-qualified"),
            "{:?}",
            plan.models.reviewer
        );

        let allowed_settings = SETTINGS.replace(
            "companies: [deepseek, meta, openai, anthropic]",
            "companies: [deepseek, meta, openai, anthropic, gateway]",
        );
        let settings = Settings::parse(&allowed_settings).unwrap();
        let plan = models(&settings, &active, &host, Timestamp::now());
        assert_eq!(
            described(&plan.models.reviewer)[0],
            (
                "deepseek",
                "opencode-primary",
                "gateway/flash-qualified",
                Some("max")
            )
        );
    }

    #[test]
    fn companies_are_checked_before_any_route_is_used() {
        let settings = SETTINGS.replace(
            "companies: [deepseek, meta, openai, anthropic]",
            "companies: [deepseek]",
        );
        let plan = plan_with(&settings, FLEET, HOST);
        assert_eq!(
            plan.models.reviewer,
            [Model {
                company: "deepseek".to_owned(),
                provider: "opencode-primary".to_owned(),
                model: "deepseek/flash".to_owned(),
                effort: Some("max".to_owned()),
            }]
        );
        for advisor in ["security", "database", "contracts"] {
            assert_eq!(
                plan.models.advisors[advisor],
                [Model {
                    company: "deepseek".to_owned(),
                    provider: "opencode-primary".to_owned(),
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
        let policy_yaml = FLEET.replace("  advisor/database: database\n", "");
        let settings = Settings::parse(SETTINGS).unwrap();
        let parsed = policy(&policy_yaml);
        let plan = models(
            &settings,
            &parsed,
            &HostRoutes::parse(HOST).unwrap(),
            Timestamp::now(),
        );
        assert!(plan.models.advisors["database"].is_empty());
        assert!(plan.omitted.iter().any(|omitted| {
            omitted.role == "advisor database"
                && omitted.reason.contains("binds no chain")
                && omitted.route == "advisor/database"
        }));
        let no_reviewer = policy(&FLEET.replace("  team/pr-review-desk/reviewer: reviewer\n", ""));
        let plan = models(
            &settings,
            &no_reviewer,
            &HostRoutes::parse(HOST).unwrap(),
            Timestamp::now(),
        );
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
            ["deepseek/flash", "meta/ember", "anthropic/son"]
        );
        let mut advisors = plan.models.advisors.clone();
        advisors.insert(
            "database".to_owned(),
            vec![model("deepseek", "opencode-primary", "deepseek/flash")],
        );
        let paired = paired_reviewers(&settings, &plan.models.reviewer, &advisors);
        assert!(
            paired.iter().all(|model| model.company != "deepseek"),
            "{paired:?}"
        );
        assert_eq!(paired.len(), 2);
        let resting = [model("anthropic", "claude-main", "anthropic/son")];
        assert!(pair_left(&settings, &plan.models, &resting));
        let resting = [
            model("anthropic", "claude-main", "anthropic/son"),
            model("deepseek", "opencode-primary", "deepseek/flash"),
            model("meta", "opencode-secondary", "meta/ember"),
        ];
        assert!(!pair_left(&settings, &plan.models, &resting));
    }

    #[test]
    fn outage_forecast_is_scoped_to_the_missing_specialty() {
        let settings = Settings::parse(SETTINGS).unwrap();
        let a = model("a", "p", "review");
        let b = model("b", "p", "other");
        let c = model("c", "p", "third");
        let choices = Models {
            reviewer: vec![a.clone(), b.clone()],
            advisors: BTreeMap::from([
                ("database".to_owned(), vec![a, b]),
                ("security".to_owned(), vec![c.clone()]),
                ("contracts".to_owned(), vec![c]),
            ]),
        };
        assert!(
            coverage_warnings(&settings, &choices).contains(
                &"Review desk without b lacks independent advice for database.".to_owned()
            )
        );
    }

    #[test]
    fn fallback_cannot_return_to_the_reviewers_maker_or_serving_company() {
        let checker = model("a", "opencode", "gateway/first");
        assert!(!model("a", "other", "new").independent_of(&checker));
        assert!(!model("b", "other", "a/new").independent_of(&checker));
        assert!(!model("b", "other", "gateway/new").independent_of(&checker));
        assert!(!model("gateway", "other", "new").independent_of(&checker));
        assert!(model("b", "opencode", "b/new").independent_of(&checker));
    }

    #[test]
    fn general_reviewers_are_used_only_without_a_fully_covered_reviewer() {
        let settings = Settings::parse(SETTINGS).unwrap();
        let first = model("a", "p", "first");
        let second = model("b", "p", "second");
        let foreign_for_first = model("b", "p", "foreign-first");
        let foreign_for_second = model("a", "p", "foreign-second");
        let mut all_foreign = BTreeMap::new();
        for advisor in ["security", "database", "contracts"] {
            all_foreign.insert(advisor.to_owned(), vec![foreign_for_first.clone()]);
        }
        let (selected, covered) =
            select_reviewers(&settings, &[first.clone(), second.clone()], &all_foreign);
        assert!(covered);
        assert_eq!(selected, std::slice::from_ref(&first));

        let mut split = BTreeMap::new();
        split.insert("security".to_owned(), vec![foreign_for_second.clone()]);
        split.insert("database".to_owned(), vec![foreign_for_first.clone()]);
        split.insert("contracts".to_owned(), vec![first.clone(), second.clone()]);
        let (selected, covered) =
            select_reviewers(&settings, &[first.clone(), second.clone()], &split);
        assert!(!covered);
        assert_eq!(selected, [first.clone(), second.clone()]);
        assert!(missing_advisors(&settings, &selected, &split).is_empty());

        let mut same_company = BTreeMap::new();
        same_company.insert("security".to_owned(), vec![first.clone()]);
        same_company.insert("database".to_owned(), vec![foreign_for_first.clone()]);
        same_company.insert("contracts".to_owned(), vec![foreign_for_first]);
        let (selected, covered) =
            select_reviewers(&settings, std::slice::from_ref(&first), &same_company);
        assert!(!covered);
        assert_eq!(selected, std::slice::from_ref(&first));
        assert_eq!(
            missing_advisors(&settings, &selected, &same_company),
            ["security"]
        );
    }

    #[test]
    fn policy_comes_from_the_activation_in_the_server_and_the_draft_by_hand() {
        let folder = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("orchestration")).unwrap();
        std::fs::write(folder.path().join("orchestration/fleet.yml"), FLEET).unwrap();
        std::fs::write(
            folder.path().join("orchestration/orchestration.yml"),
            ORCHESTRATION,
        )
        .unwrap();
        let draft = load_policy(folder.path(), None).unwrap();
        assert_eq!(
            draft
                .snapshot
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
                .snapshot
                .resolve("team/pr-review-desk/reviewer")
                .unwrap()
                .routes
                .iter()
                .map(|route| route.rung.model.0.as_str())
                .collect::<Vec<_>>(),
            ["anthropic/son", "anthropic/son", "meta/ember"]
        );
        // Active matrix authority is not the draft file.
        std::fs::write(
            folder.path().join("orchestration/orchestration.yml"),
            "not: [valid",
        )
        .unwrap();
        assert!(load_policy(folder.path(), Some(state.path())).is_ok());
        let error = load_policy(folder.path(), None).unwrap_err();
        assert!(error.contains("orchestration.yml"), "{error}");
        std::fs::write(
            folder.path().join("orchestration/orchestration.yml"),
            ORCHESTRATION,
        )
        .unwrap();

        let next_yaml = active_yaml.replace(
            "  reviewer:\n    - [son]\n    - [ember]",
            "  reviewer:\n    - [flash@max]",
        );
        activate(state.path(), &next_yaml);
        let next = load_policy(folder.path(), Some(state.path())).unwrap();
        assert_eq!(
            next.snapshot
                .resolve("team/pr-review-desk/reviewer")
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
        let parsed = HostRoutes::parse(HOST).unwrap();
        assert_eq!(
            host.resolve(
                &FleetSnapshot::parse_policy(FLEET).unwrap(),
                &kontor_core::spec::ModelRung {
                    provider: kontor_core::spec::ProviderRef("claude-x".to_owned()),
                    model: kontor_core::spec::ModelRef("anthropic/son".to_owned()),
                    effort: None,
                },
                &RuntimeMatrix::parse(ORCHESTRATION).unwrap(),
                None,
                Timestamp::now(),
            )
            .unwrap()
            .native_alias,
            parsed
                .resolve(
                    &FleetSnapshot::parse_policy(FLEET).unwrap(),
                    &kontor_core::spec::ModelRung {
                        provider: kontor_core::spec::ProviderRef("claude-x".to_owned()),
                        model: kontor_core::spec::ModelRef("anthropic/son".to_owned()),
                        effort: None,
                    },
                    &RuntimeMatrix::parse(ORCHESTRATION).unwrap(),
                    None,
                    Timestamp::now(),
                )
                .unwrap()
                .native_alias
        );
        std::fs::remove_file(folder.path().join("host.yml")).unwrap();
        assert!(load_host(folder.path()).unwrap_err().contains("host.yml"));
    }
}
