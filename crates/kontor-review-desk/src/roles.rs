//! The role file: who the reviewer and advisors are in words, and the skills
//! they receive. Nothing here names a model.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_yaml_ng::{Mapping, Value};

use crate::report::Harm;
use crate::settings::Settings;

/// The most characters one role text may hold.
pub const MAX_ROLE_TEXT: usize = 20_000;
/// The most characters one skill file may hold, including front matter.
pub const MAX_SKILL_CHARS: usize = 30_000;

/// One skill file and its text without front matter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    /// The skill's name, which is its folder name.
    pub name: String,
    /// The text copied into the session's instructions.
    pub text: String,
}

/// The reviewer's role text.
#[derive(Debug, Clone, Default)]
pub struct Role {
    /// How it works.
    pub personality: String,
    /// What it looks for, when given.
    pub looks_for: Option<String>,
    /// The skills whose text it receives.
    pub skills: Vec<Skill>,
}

impl Role {
    /// The skill texts joined for the prompt.
    #[must_use]
    pub fn skill_text(&self) -> String {
        self.skills
            .iter()
            .map(|skill| skill.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// One advisor's role text.
#[derive(Debug, Clone)]
pub struct AdvisorRole {
    /// The name shown in the room and in the post.
    pub seat: String,
    /// Who can settle its kind of question, for the reviewer's list.
    pub settles: String,
    /// The harms this advisor owns.
    pub harms: Vec<Harm>,
    /// How it works.
    pub personality: String,
    /// What it looks for.
    pub looks_for: String,
    /// The skills whose text it receives.
    pub skills: Vec<Skill>,
}

impl AdvisorRole {
    /// The skill texts joined for the prompt.
    #[must_use]
    pub fn skill_text(&self) -> String {
        self.skills
            .iter()
            .map(|skill| skill.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// The role file, checked and with skill text loaded.
#[derive(Debug, Clone)]
pub struct Book {
    /// The reviewer.
    pub reviewer: Role,
    /// Every defined advisor, by name.
    pub advisors: BTreeMap<String, AdvisorRole>,
}

impl Book {
    /// The seat name shown for an advisor.
    #[must_use]
    pub fn seat<'a>(&'a self, advisor: &'a str) -> &'a str {
        self.advisors
            .get(advisor)
            .map_or(advisor, |role| role.seat.as_str())
    }

    /// Parse and validate one role file.
    ///
    /// # Errors
    /// Names the wrong entry, key, text or skill.
    pub fn parse(text: &str, skills_folder: Option<&Path>) -> Result<Self, String> {
        let value: Value = serde_yaml_ng::from_str(text)
            .map_err(|error| format!("packs/advisors.yml: {error}"))?;
        let root = expect_map(&value, "packs/advisors.yml")?;
        allowed(
            root,
            "packs/advisors.yml",
            &["schema_version", "reviewer", "advisors"],
        )?;
        if root.get("schema_version").and_then(Value::as_u64) != Some(1) {
            return Err("packs/advisors.yml: schema_version must be 1".to_owned());
        }
        let reviewer_map = root
            .get("reviewer")
            .ok_or_else(|| "packs/advisors.yml: `reviewer` is required".to_owned())?;
        let reviewer_map = expect_map(reviewer_map, "reviewer")?;
        let reviewer = parse_role(reviewer_map)?;
        let advisor_maps = root
            .get("advisors")
            .ok_or_else(|| "packs/advisors.yml: `advisors` is required".to_owned())?;
        let advisor_maps = expect_map(advisor_maps, "advisors")?;
        let mut seats = BTreeMap::new();
        let mut raw_advisors = BTreeMap::new();
        for (name, value) in advisor_maps {
            let name = name
                .as_str()
                .ok_or("packs/advisors.yml: an advisor name must be text")?;
            check_name(name, "advisor name")?;
            let path = format!("advisor `{name}`");
            let map = expect_map(value, &path)?;
            let role = parse_advisor(map, &path)?;
            if let Some(other) = seats.insert(role.seat.clone(), name.to_owned()) {
                return Err(format!(
                    "advisors `{other}` and `{name}` share seat `{}`",
                    role.seat
                ));
            }
            raw_advisors.insert(name.to_owned(), role);
        }
        let reviewer = Role {
            personality: reviewer.personality,
            looks_for: reviewer.looks_for,
            skills: load_list(&reviewer.skills, skills_folder, "reviewer")?,
        };
        let mut advisors = BTreeMap::new();
        for (name, role) in raw_advisors {
            let owner = format!("advisor `{name}`");
            let skills = load_list(&role.skills, skills_folder, &owner)?;
            advisors.insert(
                name,
                AdvisorRole {
                    seat: role.seat,
                    settles: role.settles,
                    harms: role.harms,
                    personality: role.personality,
                    looks_for: role.looks_for,
                    skills,
                },
            );
        }
        Ok(Book { reviewer, advisors })
    }
}

struct RawRole {
    personality: String,
    looks_for: Option<String>,
    skills: Vec<String>,
}

struct RawAdvisor {
    seat: String,
    settles: String,
    harms: Vec<Harm>,
    personality: String,
    looks_for: String,
    skills: Vec<String>,
}

fn parse_role(map: &Mapping) -> Result<RawRole, String> {
    let path = "reviewer";
    allowed(map, path, &["personality", "looks_for", "skills"])?;
    let personality = required_text(map, "personality", path)?;
    let looks_for = optional_text(map, "looks_for", path)?;
    let skills = parse_skill_names(map, path, false)?;
    Ok(RawRole {
        personality,
        looks_for,
        skills,
    })
}

fn parse_advisor(map: &Mapping, path: &str) -> Result<RawAdvisor, String> {
    allowed(
        map,
        path,
        &[
            "seat",
            "settles",
            "harms",
            "personality",
            "looks_for",
            "skills",
        ],
    )?;
    let seat = required_text(map, "seat", path)?;
    let settles = required_text(map, "settles", path)?;
    let harms = parse_harms(map, path)?;
    let personality = required_text(map, "personality", path)?;
    let looks_for = required_text(map, "looks_for", path)?;
    let skills = parse_skill_names(map, path, true)?;
    Ok(RawAdvisor {
        seat,
        settles,
        harms,
        personality,
        looks_for,
        skills,
    })
}

fn parse_skill_names(map: &Mapping, path: &str, required: bool) -> Result<Vec<String>, String> {
    let Some(value) = map.get("skills") else {
        if required {
            return Err(format!("{path}: `skills` is required"));
        }
        return Ok(Vec::new());
    };
    let sequence = value
        .as_sequence()
        .ok_or_else(|| format!("{path}: `skills` must be a list"))?;
    let mut names = Vec::new();
    for item in sequence {
        let name = item
            .as_str()
            .ok_or_else(|| format!("{path}: a skill name must be text"))?;
        check_name(name, "skill name")?;
        names.push(name.to_owned());
    }
    Ok(names)
}

fn parse_harms(map: &Mapping, path: &str) -> Result<Vec<Harm>, String> {
    let value = map
        .get("harms")
        .ok_or_else(|| format!("{path}: `harms` is required"))?;
    let sequence = value
        .as_sequence()
        .ok_or_else(|| format!("{path}: `harms` must be a list"))?;
    let mut harms = Vec::new();
    for item in sequence {
        let text = item
            .as_str()
            .ok_or_else(|| format!("{path}: a harm must be text"))?;
        let harm = match text {
            "leak" => Harm::Leak,
            "data" => Harm::Data,
            "user_error" => Harm::UserError,
            "broken_service" => Harm::BrokenService,
            _ => {
                return Err(format!(
                    "{path}: harm `{text}` must be leak, data, user_error or broken_service"
                ));
            }
        };
        if harms.contains(&harm) {
            return Err(format!("{path}: harm `{text}` is listed twice"));
        }
        harms.push(harm);
    }
    Ok(harms)
}

fn required_text(map: &Mapping, key: &str, path: &str) -> Result<String, String> {
    let value = map
        .get(key)
        .ok_or_else(|| format!("{path}: `{key}` is required"))?
        .as_str()
        .ok_or_else(|| format!("{path}: `{key}` must be text"))?;
    check_text(value, &format!("{path}: {key}"))
}

fn optional_text(map: &Mapping, key: &str, path: &str) -> Result<Option<String>, String> {
    let Some(value) = map.get(key) else {
        return Ok(None);
    };
    let value = value
        .as_str()
        .ok_or_else(|| format!("{path}: `{key}` must be text"))?;
    check_text(value, &format!("{path}: {key}")).map(Some)
}

fn check_text(value: &str, what: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        return Err(format!("{what} must not be empty"));
    }
    if value.chars().count() > MAX_ROLE_TEXT {
        return Err(format!("{what} is longer than {MAX_ROLE_TEXT} characters"));
    }
    Ok(value.to_owned())
}

fn expect_map<'a>(value: &'a Value, path: &str) -> Result<&'a Mapping, String> {
    value
        .as_mapping()
        .ok_or_else(|| format!("{path}: must be a mapping"))
}

fn allowed(map: &Mapping, path: &str, keys: &[&str]) -> Result<(), String> {
    for key in map.keys() {
        let key = key.as_str().unwrap_or_default();
        if !keys.contains(&key) {
            return Err(format!("{path}: unknown key `{key}`"));
        }
    }
    Ok(())
}

/// Check one role or skill name.
///
/// # Errors
/// Says which name breaks the rule.
pub fn check_name(name: &str, what: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let first = chars.next();
    let valid = first.is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= 31
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if valid {
        Ok(())
    } else {
        Err(format!(
            "{what} `{name}` must match ^[a-z][a-z0-9-]{{0,30}}$"
        ))
    }
}

fn load_list(names: &[String], folder: Option<&Path>, owner: &str) -> Result<Vec<Skill>, String> {
    let mut skills = Vec::new();
    for name in names {
        let folder = folder.ok_or_else(|| {
            format!("{owner} names skill `{name}` but the settings have no skills_folder")
        })?;
        skills.push(load_skill(folder, name, owner)?);
    }
    Ok(skills)
}

fn load_skill(folder: &Path, name: &str, owner: &str) -> Result<Skill, String> {
    let context = format!("{owner} skill `{name}`");
    let directory = folder.join(name);
    let metadata =
        fs::symlink_metadata(&directory).map_err(|error| format!("{context}: {error}"))?;
    if metadata.file_type().is_symlink() {
        return Err(format!("{context} is a link"));
    }
    if !metadata.is_dir() {
        return Err(format!(
            "{context}: {} is not a folder",
            directory.display()
        ));
    }
    let file = directory.join("SKILL.md");
    let metadata =
        fs::symlink_metadata(&file).map_err(|error| format!("{context}: SKILL.md: {error}"))?;
    if metadata.file_type().is_symlink() {
        return Err(format!("{context} is a link"));
    }
    if !metadata.is_file() {
        return Err(format!("{context}: SKILL.md is not a regular file"));
    }
    if metadata.len() > (MAX_SKILL_CHARS as u64) * 4 {
        return Err(format!(
            "{context} is longer than {MAX_SKILL_CHARS} characters"
        ));
    }
    let text = fs::read_to_string(&file).map_err(|error| format!("{context}: {error}"))?;
    if text.chars().count() > MAX_SKILL_CHARS {
        return Err(format!(
            "{context} is longer than {MAX_SKILL_CHARS} characters"
        ));
    }
    let text = without_front_matter(&text).map_err(|error| format!("{context}: {error}"))?;
    Ok(Skill {
        name: name.to_owned(),
        text,
    })
}

fn without_front_matter(text: &str) -> Result<String, String> {
    let Some(first) = text.split_inclusive('\n').next() else {
        return Ok(String::new());
    };
    if first.trim_end_matches(['\r', '\n']) != "---" {
        return Ok(text.to_owned());
    }
    let mut rest = &text[first.len()..];
    loop {
        if rest.is_empty() {
            return Err("front matter has no closing `---`".to_owned());
        }
        let Some((line, after)) = rest.split_once('\n') else {
            if rest.trim_end_matches('\r') == "---" {
                return Ok(String::new());
            }
            return Err("front matter has no closing `---`".to_owned());
        };
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line == "---" {
            return Ok(after.to_owned());
        }
        rest = after;
    }
}

/// Which listed advisors may be asked, and who owns each harm.
#[derive(Debug, Clone, Default)]
pub struct AdvisorRules {
    /// The listed advisor names, in calling order.
    pub names: Vec<String>,
    /// The one listed advisor that owns each harm.
    pub harm_owner: BTreeMap<Harm, String>,
}

impl AdvisorRules {
    /// The listed advisor that owns a harm.
    #[must_use]
    pub fn owner(&self, harm: Harm) -> Option<&str> {
        self.harm_owner.get(&harm).map(String::as_str)
    }

    /// Whether a name is a listed advisor.
    #[must_use]
    pub fn knows(&self, name: &str) -> bool {
        self.names.iter().any(|listed| listed == name)
    }
}

/// The settings and role file together, checked against each other.
#[derive(Debug, Clone)]
pub struct DeskConfig {
    /// The desk's own settings.
    pub settings: Settings,
    /// The role file with skill text.
    pub book: Book,
    /// The listed advisors and harm owners.
    pub rules: AdvisorRules,
}

impl DeskConfig {
    /// Parse settings and role file together.
    ///
    /// # Errors
    /// Names the wrong setting, role, harm or skill.
    pub fn parse(settings_text: &str, roles_text: &str) -> Result<Self, String> {
        Self::parse_with_base(settings_text, roles_text, None)
    }

    fn parse_with_base(
        settings_text: &str,
        roles_text: &str,
        base: Option<&Path>,
    ) -> Result<Self, String> {
        let settings = Settings::parse(settings_text)?;
        let skills = settings.skills_folder.as_ref().map(|folder| {
            if folder.is_absolute() {
                folder.clone()
            } else {
                base.unwrap_or_else(|| Path::new(".")).join(folder)
            }
        });
        let book = Book::parse(roles_text, skills.as_deref())?;
        for name in &settings.advisors {
            if !book.advisors.contains_key(name) {
                return Err(format!(
                    "advisor `{name}` is listed in the settings but not defined in packs/advisors.yml"
                ));
            }
        }
        for rule in &settings.rules {
            if !book.advisors.contains_key(&rule.advisor) {
                return Err(format!(
                    "rule `{}`: advisor `{}` is not defined in packs/advisors.yml",
                    rule.reason, rule.advisor
                ));
            }
            if !settings.advisors.contains(&rule.advisor) {
                return Err(format!(
                    "rule `{}`: advisor `{}` is not listed in the settings",
                    rule.reason, rule.advisor
                ));
            }
        }
        let mut harm_owner: BTreeMap<Harm, String> = BTreeMap::new();
        for name in &settings.advisors {
            for harm in &book.advisors[name].harms {
                if let Some(other) = harm_owner.get(harm) {
                    return Err(format!(
                        "harm `{}` belongs to more than one listed advisor: {other}, {name}",
                        harm_name(*harm)
                    ));
                }
                harm_owner.insert(*harm, name.clone());
            }
        }
        for harm in [Harm::Leak, Harm::Data, Harm::UserError, Harm::BrokenService] {
            if !harm_owner.contains_key(&harm) {
                return Err(format!(
                    "harm `{}` must belong to exactly one listed advisor",
                    harm_name(harm)
                ));
            }
        }
        let rules = AdvisorRules {
            names: settings.advisors.clone(),
            harm_owner,
        };
        Ok(Self {
            settings,
            book,
            rules,
        })
    }

    /// Read the selected config folder's settings and role file.
    ///
    /// # Errors
    /// Names the unreadable file or the wrong entry.
    pub fn from_folder(folder: &Path) -> Result<Self, String> {
        let settings = fs::read_to_string(folder.join("orchestration/review-desk.yml"))
            .map_err(|error| format!("orchestration/review-desk.yml: {error}"))?;
        let roles = fs::read_to_string(folder.join("packs/advisors.yml"))
            .map_err(|error| format!("packs/advisors.yml: {error}"))?;
        Self::parse_with_base(&settings, &roles, Some(folder))
    }
}

/// The settings name of a harm.
#[must_use]
pub fn harm_name(harm: Harm) -> &'static str {
    match harm {
        Harm::Leak => "leak",
        Harm::Data => "data",
        Harm::UserError => "user_error",
        Harm::BrokenService => "broken_service",
        Harm::None => "none",
    }
}

#[cfg(test)]
pub(crate) fn test_book() -> Book {
    let mut advisors = BTreeMap::new();
    for (name, seat) in [
        ("security", "REV SEC"),
        ("database", "REV DB"),
        ("contracts", "REV API"),
    ] {
        advisors.insert(
            name.to_owned(),
            AdvisorRole {
                seat: seat.to_owned(),
                settles: "the thing".to_owned(),
                harms: Vec::new(),
                personality: "Careful.".to_owned(),
                looks_for: "The thing.".to_owned(),
                skills: Vec::new(),
            },
        );
    }
    Book {
        reviewer: Role {
            personality: "Careful.".to_owned(),
            looks_for: None,
            skills: Vec::new(),
        },
        advisors,
    }
}

#[cfg(test)]
pub(crate) fn test_rules() -> AdvisorRules {
    AdvisorRules {
        names: ["security", "database", "contracts"]
            .map(str::to_owned)
            .to_vec(),
        harm_owner: BTreeMap::from([
            (Harm::Leak, "security".to_owned()),
            (Harm::Data, "database".to_owned()),
            (Harm::UserError, "contracts".to_owned()),
            (Harm::BrokenService, "contracts".to_owned()),
        ]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::Harm;
    use std::os::unix::fs::symlink;

    const SETTINGS: &str = r"
reviewer: team/pr-review-desk/reviewer
advisors: [security, database, contracts]
max_advisors: 3
companies: [a, b]
timeout_minutes: 5
rules_skip: '\.md$'
no_text: '\.png$'
rules:
  - {advisor: security, reason: auth, path: 'auth'}
  - {advisor: database, reason: db, code: 'SELECT'}
";

    const ROLES: &str = r#"
schema_version: 1
reviewer:
  personality: Calm.
  looks_for: Look for whole-change failures.
  skills: []
advisors:
  security:
    seat: REV SEC
    settles: login and permissions
    harms: [leak]
    personality: Suspicious.
    looks_for: Security matters.
    skills: []
  database:
    seat: REV DB
    settles: schema and migrations
    harms: [data]
    personality: Conservative.
    looks_for: Database matters.
    skills: []
  contracts:
    seat: REV API
    settles: shared contracts
    harms: [user_error, broken_service]
    personality: Literal.
    looks_for: Contract matters.
    skills: []
"#;

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    #[test]
    fn parses_roles_skills_and_harm_owners() {
        let root = tempfile::tempdir().unwrap();
        write(
            &root.path().join("skills/read-first/SKILL.md"),
            "---\nname: read-first\n---\nRead the change first.\n",
        );
        let settings = format!(
            "{SETTINGS}skills_folder: {}\n",
            root.path().join("skills").display()
        );
        let roles = ROLES.replace(
            "reviewer:\n  personality: Calm.\n  looks_for: Look for whole-change failures.\n  skills: []",
            "reviewer:\n  personality: Calm.\n  looks_for: Look for whole-change failures.\n  skills: [read-first]",
        );
        // One advisor also receives the skill; both roles share its text.
        let roles = roles.replace(
            "  security:\n    seat: REV SEC\n    settles: login and permissions\n    harms: [leak]\n    personality: Suspicious.\n    looks_for: Security matters.\n    skills: []",
            "  security:\n    seat: REV SEC\n    settles: login and permissions\n    harms: [leak]\n    personality: Suspicious.\n    looks_for: Security matters.\n    skills: [read-first]",
        );
        let config = DeskConfig::parse(&settings, &roles).unwrap();
        assert_eq!(config.book.reviewer.personality, "Calm.");
        assert_eq!(
            config.book.reviewer.looks_for.as_deref(),
            Some("Look for whole-change failures.")
        );
        assert_eq!(config.book.reviewer.skill_text(), "Read the change first.");
        let security = &config.book.advisors["security"];
        assert_eq!(security.seat, "REV SEC");
        assert_eq!(security.settles, "login and permissions");
        assert_eq!(security.harms, vec![Harm::Leak]);
        assert_eq!(security.skill_text(), "Read the change first.");
        assert_eq!(config.book.seat("security"), "REV SEC");
        assert_eq!(config.book.seat("unknown"), "unknown");
        assert_eq!(config.rules.names, ["security", "database", "contracts"]);
        assert_eq!(config.rules.owner(Harm::Leak), Some("security"));
        assert_eq!(config.rules.owner(Harm::Data), Some("database"));
        assert_eq!(config.rules.owner(Harm::UserError), Some("contracts"));
        assert_eq!(config.rules.owner(Harm::BrokenService), Some("contracts"));
        assert!(config.rules.knows("database"));
        assert!(!config.rules.knows("other"));
    }

    #[test]
    fn relative_skills_folder_is_read_from_the_config_folder() {
        let root = tempfile::tempdir().unwrap();
        write(
            &root.path().join("packs/skills/review/SKILL.md"),
            "Skill body.\n",
        );
        write(
            &root.path().join("orchestration/review-desk.yml"),
            &format!("{SETTINGS}skills_folder: packs/skills\n"),
        );
        write(
            &root.path().join("packs/advisors.yml"),
            &ROLES.replace(
                "reviewer:\n  personality: Calm.\n  looks_for: Look for whole-change failures.\n  skills: []",
                "reviewer:\n  personality: Calm.\n  looks_for: Look for whole-change failures.\n  skills: [review]",
            ),
        );
        let config = DeskConfig::from_folder(root.path()).unwrap();
        assert_eq!(config.book.reviewer.skill_text(), "Skill body.");
    }

    #[test]
    fn role_text_must_be_present_and_short_enough() {
        let config = DeskConfig::parse(SETTINGS, ROLES).unwrap();
        assert_eq!(config.book.reviewer.personality, "Calm.");
        for (roles, expected) in [
            (
                ROLES.replace("personality: Calm.", "personality: '   '"),
                "must not be empty",
            ),
            (
                ROLES.replace(
                    "personality: Calm.",
                    &format!("personality: '{}'", "x".repeat(MAX_ROLE_TEXT + 1)),
                ),
                "longer than",
            ),
            (
                ROLES.replace("    seat: REV SEC\n", ""),
                "`seat` is required",
            ),
            (
                ROLES.replace("    settles: login and permissions\n", ""),
                "`settles` is required",
            ),
            (
                ROLES.replace("    harms: [leak]\n", ""),
                "`harms` is required",
            ),
            (
                ROLES.replace("    personality: Suspicious.\n", ""),
                "`personality` is required",
            ),
            (
                ROLES.replace("    looks_for: Security matters.\n", ""),
                "`looks_for` is required",
            ),
            (
                ROLES.replace("    skills: []\n", ""),
                "`skills` is required",
            ),
            (
                ROLES.replace("schema_version: 1", "schema_version: 2"),
                "schema_version must be 1",
            ),
            (
                ROLES.replace("schema_version: 1\n", ""),
                "schema_version must be 1",
            ),
            (
                ROLES.replace("schema_version: 1", "schema_version: 1\nextra: 1"),
                "unknown key `extra`",
            ),
            (
                ROLES.replace("    harms: [leak]", "    harms: [leak, leak]"),
                "listed twice",
            ),
            (
                ROLES.replace("    harms: [leak]", "    harms: [other]"),
                "must be leak",
            ),
        ] {
            let error = DeskConfig::parse(SETTINGS, &roles).unwrap_err();
            assert!(error.contains(expected), "{expected}: {error}");
        }
        // A reviewer's looks_for and skills may be absent; the example omits looks_for.
        let roles = ROLES.replace("  looks_for: Look for whole-change failures.\n", "");
        let config = DeskConfig::parse(SETTINGS, &roles).unwrap();
        assert!(config.book.reviewer.looks_for.is_none());
    }

    #[test]
    fn names_are_lowercase_slugs_only() {
        for good in ["a", "a1", "a-b-2", &"a".repeat(31)] {
            assert!(check_name(good, "name").is_ok(), "{good}");
        }
        for bad in ["", "A", "1a", "a_b", "a/b", "../x", "/x", &"a".repeat(32)] {
            assert!(check_name(bad, "name").is_err(), "{bad}");
        }
        let bad = ROLES.replace("  security:", "  Security:");
        assert!(
            DeskConfig::parse(SETTINGS, &bad)
                .unwrap_err()
                .contains("must match")
        );
        let bad = ROLES.replace("security:\n", "../security:\n");
        assert!(DeskConfig::parse(SETTINGS, &bad).is_err());
        let duplicate_seats = ROLES.replace("    seat: REV DB", "    seat: REV SEC");
        assert!(
            DeskConfig::parse(SETTINGS, &duplicate_seats)
                .unwrap_err()
                .contains("share seat")
        );
    }

    #[test]
    fn skills_must_be_regular_short_files_with_closed_front_matter() {
        let root = tempfile::tempdir().unwrap();
        let settings = format!(
            "{SETTINGS}skills_folder: {}\n",
            root.path().join("skills").display()
        );
        let with_skill = |name: &str| {
            ROLES.replace(
                "  security:\n    seat: REV SEC\n    settles: login and permissions\n    harms: [leak]\n    personality: Suspicious.\n    looks_for: Security matters.\n    skills: []",
                &format!(
                    "  security:\n    seat: REV SEC\n    settles: login and permissions\n    harms: [leak]\n    personality: Suspicious.\n    looks_for: Security matters.\n    skills: [{name}]"
                ),
            )
        };
        // Missing skill folder.
        let error = DeskConfig::parse(&settings, &with_skill("missing")).unwrap_err();
        assert!(
            error.contains("advisor `security` skill `missing`"),
            "{error}"
        );

        // A skill name cannot leave the folder or be a path.
        for name in ["../outside", "a/b", "/tmp/x", "Upper"] {
            assert!(
                DeskConfig::parse(&settings, &with_skill(name)).is_err(),
                "{name}"
            );
        }
        write(
            &root.path().join("skills/good/SKILL.md"),
            "---\ntitle: hidden\n---\nVisible body.\n",
        );
        let config = DeskConfig::parse(&settings, &with_skill("good")).unwrap();
        assert_eq!(
            config.book.advisors["security"].skill_text(),
            "Visible body."
        );
        // A file without front matter is all text.
        write(&root.path().join("skills/plain/SKILL.md"), "Plain text.\n");
        let config = DeskConfig::parse(&settings, &with_skill("plain")).unwrap();
        assert_eq!(config.book.advisors["security"].skill_text(), "Plain text.");
        // Missing closing front matter is refused.
        write(
            &root.path().join("skills/unclosed/SKILL.md"),
            "---\ntitle: x\n",
        );
        assert!(
            DeskConfig::parse(&settings, &with_skill("unclosed"))
                .unwrap_err()
                .contains("no closing")
        );
        // Too long, counting characters.
        write(
            &root.path().join("skills/long/SKILL.md"),
            &"ä".repeat(MAX_SKILL_CHARS + 1),
        );
        assert!(
            DeskConfig::parse(&settings, &with_skill("long"))
                .unwrap_err()
                .contains("longer than")
        );
        // A linked folder or file is refused.
        let outside = root.path().join("outside");
        write(&outside.join("SKILL.md"), "Outside.\n");
        symlink(&outside, root.path().join("skills/linked")).unwrap();
        assert!(
            DeskConfig::parse(&settings, &with_skill("linked"))
                .unwrap_err()
                .contains("is a link")
        );
        fs::create_dir_all(root.path().join("skills/linked-file")).unwrap();
        symlink(
            outside.join("SKILL.md"),
            root.path().join("skills/linked-file/SKILL.md"),
        )
        .unwrap();
        assert!(
            DeskConfig::parse(&settings, &with_skill("linked-file"))
                .unwrap_err()
                .contains("is a link")
        );
        fs::create_dir_all(root.path().join("skills/no-file")).unwrap();
        assert!(
            DeskConfig::parse(&settings, &with_skill("no-file"))
                .unwrap_err()
                .contains("SKILL.md")
        );
        fs::create_dir_all(root.path().join("skills/directory/SKILL.md")).unwrap();
        assert!(
            DeskConfig::parse(&settings, &with_skill("directory"))
                .unwrap_err()
                .contains("not a regular file")
        );
        // A skill needs the folder setting.
        let without_folder = SETTINGS;
        assert!(
            DeskConfig::parse(without_folder, &with_skill("good"))
                .unwrap_err()
                .contains("no skills_folder")
        );
    }

    #[test]
    fn settings_and_roles_must_agree() {
        let missing_definition = ROLES.replace(
            "  database:\n    seat: REV DB\n    settles: schema and migrations\n    harms: [data]\n    personality: Conservative.\n    looks_for: Database matters.\n    skills: []\n",
            "",
        );
        let error = DeskConfig::parse(SETTINGS, &missing_definition).unwrap_err();
        assert!(
            error.contains("database") && error.contains("not defined"),
            "{error}"
        );

        let undefined_rule = SETTINGS.replace(
            "  - {advisor: database, reason: db, code: 'SELECT'}",
            "  - {advisor: other, reason: db, code: 'SELECT'}",
        );
        let error = DeskConfig::parse(&undefined_rule, ROLES).unwrap_err();
        assert!(error.contains("not defined"), "{error}");

        let unlisted_rule = SETTINGS
            .replace("max_advisors: 3", "max_advisors: 2")
            .replace(
                "advisors: [security, database, contracts]",
                "advisors: [security, database]",
            )
            .replace(
                "  - {advisor: database, reason: db, code: 'SELECT'}",
                "  - {advisor: contracts, reason: contracts, code: 'SELECT'}",
            );
        let error = DeskConfig::parse(&unlisted_rule, ROLES).unwrap_err();
        assert!(error.contains("not listed"), "{error}");

        // Every one of the four harms must have exactly one listed owner.
        let without_owner = ROLES.replace("harms: [leak]", "harms: []");
        let error = DeskConfig::parse(SETTINGS, &without_owner).unwrap_err();
        assert!(
            error.contains("leak") && error.contains("must belong"),
            "{error}"
        );
        let two_owners = ROLES.replace("harms: [data]", "harms: [data, leak]");
        let error = DeskConfig::parse(SETTINGS, &two_owners).unwrap_err();
        assert!(
            error.contains("more than one") && error.contains("leak"),
            "{error}"
        );
        // An advisor defined but not listed does not own harms.
        let extra = format!(
            "{ROLES}  billing:\n    seat: REV BILL\n    settles: bills\n    harms: [leak]\n    personality: Exact.\n    looks_for: Bills.\n    skills: []\n"
        );
        assert!(DeskConfig::parse(SETTINGS, &extra).is_ok());
        // Listing the extra advisor without moving the harm makes two owners.
        let listed = SETTINGS.replace(
            "advisors: [security, database, contracts]",
            "advisors: [security, database, contracts, billing]",
        );
        let error = DeskConfig::parse(&listed, &extra).unwrap_err();
        assert!(
            error.contains("more than one") && error.contains("leak"),
            "{error}"
        );
    }

    #[test]
    fn old_settings_keys_are_refused() {
        for old in ["checkers: []", "specialists: []", "max_specialists: 2"] {
            let settings = format!("{SETTINGS}{old}\n");
            let error = Settings::parse(&settings).unwrap_err();
            assert!(error.contains("unknown field"), "{old}: {error}");
            assert!(DeskConfig::parse(&settings, ROLES).is_err(), "{old}");
        }
        let old_rule = SETTINGS.replace(
            "  - {advisor: security, reason: auth, path: 'auth'}",
            "  - {specialist: security, reason: auth, path: 'auth'}",
        );
        let error = Settings::parse(&old_rule).unwrap_err();
        assert!(error.contains("unknown field `specialist`"), "{error}");
        let duplicate = SETTINGS.replace(
            "advisors: [security, database, contracts]",
            "advisors: [security, security, database, contracts]",
        );
        assert!(
            Settings::parse(&duplicate)
                .unwrap_err()
                .contains("listed twice")
        );
        for (text, expect) in [
            (
                SETTINGS.replace("reviewer: team/pr-review-desk/reviewer", "reviewer: ''"),
                "needs a reviewer",
            ),
            (
                SETTINGS.replace("advisors: [security, database, contracts]", "advisors: []"),
                "needs a reviewer",
            ),
            (
                SETTINGS.replace("companies: [a, b]", "companies: []"),
                "at least one company",
            ),
            (
                SETTINGS.replace("timeout_minutes: 5", "timeout_minutes: 0"),
                "needs a reviewer",
            ),
            (
                SETTINGS.replace("reason: auth, path: 'auth'", "reason: auth"),
                "matches nothing",
            ),
        ] {
            let error = Settings::parse(&text).unwrap_err();
            assert!(error.contains(expect), "{expect}: {error}");
        }
        let live_without_rules = SETTINGS.replace(
            "rules:\n  - {advisor: security, reason: auth, path: 'auth'}\n  - {advisor: database, reason: db, code: 'SELECT'}\n",
            "rules: []\n",
        );
        assert!(
            Settings::parse(&live_without_rules).is_ok(),
            "{live_without_rules:?}"
        );
    }
}
