//! The shipped neutral example parses through the desk's own readers.

use std::path::Path;

use kontor_fleet::FleetSnapshot;
use kontor_fleet::host_routes::HostRoutes;
use kontor_review_desk::plan;
use kontor_review_desk::roles::DeskConfig;

fn examples() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/examples")
}

#[test]
fn the_example_desk_settings_roles_fleet_and_host_agree() {
    let root = examples();
    let config = DeskConfig::from_folder(&root).unwrap();
    assert_eq!(config.settings.reviewer, "team/pr-review-desk/reviewer");
    assert_eq!(
        config.settings.advisors,
        ["security", "database", "contracts"]
    );
    assert_eq!(config.settings.max_advisors, 3);
    assert_eq!(config.settings.companies, ["deepseek", "meta"]);
    assert!(config.book.advisors["security"].skills.is_empty());
    assert!(config.settings.rules.len() == 3);
    for rule in &config.settings.rules {
        assert!(config.settings.advisors.contains(&rule.advisor));
    }

    let fleet = std::fs::read_to_string(root.join("orchestration/fleet.yml")).unwrap();
    let policy = FleetSnapshot::parse_policy(&fleet).unwrap();
    let host = std::fs::read_to_string(root.join("host.example.yml")).unwrap();
    let host = HostRoutes::parse(&host).unwrap();
    let plan = plan::models(&config.settings, &policy, &host);
    assert!(
        !plan.models.reviewer.is_empty(),
        "reviewer has usable models: {:?}",
        plan.omitted
    );
    for advisor in &config.settings.advisors {
        assert!(
            !plan.models.advisors[advisor].is_empty(),
            "{advisor} has usable models: {:?}",
            plan.omitted
        );
    }
    for advisor in &config.settings.advisors {
        assert!(
            plan.models.advisors[advisor]
                .iter()
                .all(|model| config.settings.companies.contains(&model.company)),
            "{advisor} only names allowed companies"
        );
    }
    for reviewer in &plan.models.reviewer {
        for advisor in &config.settings.advisors {
            assert!(
                plan.models.advisors[advisor]
                    .iter()
                    .any(|model| model.company != reviewer.company),
                "{advisor} has a model from another company than {}",
                reviewer.company
            );
        }
    }
}
