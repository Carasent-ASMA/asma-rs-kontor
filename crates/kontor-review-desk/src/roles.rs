//! The role file: who the reviewer and advisors are in words, and the skills
//! they receive. Nothing here names a model.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::Deserialize;
use serde_yaml_ng::Value;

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
        let raw: RawFile = serde_yaml_ng::from_value(value)
            .map_err(|error| format!("packs/advisors.yml: {error}"))?;
        if raw.schema_version != 1 {
            return Err("packs/advisors.yml: schema_version must be 1".to_owned());
        }
        let reviewer = parse_reviewer(raw.reviewer, skills_folder)?;
        let mut seats = BTreeMap::new();
        let mut advisors = BTreeMap::new();
        for (name, value) in raw.advisors {
            check_name(&name, "advisor name")?;
            let path = format!("advisor `{name}`");
            let role = parse_advisor(value, &path, skills_folder)?;
            if let Some(other) = seats.insert(role.seat.clone(), name.clone()) {
                return Err(format!(
                    "advisors `{other}` and `{name}` share seat `{}`",
                    role.seat
                ));
            }
            advisors.insert(name, role);
        }
        Ok(Book { reviewer, advisors })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    schema_version: u32,
    reviewer: Value,
    advisors: BTreeMap<String, Value>,
}

/// The fields the reviewer and an advisor share, plus the advisor-only keys.
/// Each role is checked alone, so the error names the entry.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRole {
    #[serde(default)]
    personality: Option<String>,
    #[serde(default)]
    looks_for: Option<String>,
    #[serde(default)]
    skills: Option<Vec<String>>,
    #[serde(default)]
    seat: Option<String>,
    #[serde(default)]
    settles: Option<String>,
    #[serde(default)]
    harms: Option<Vec<Harm>>,
}

fn decode(value: Value, path: &str) -> Result<RawRole, String> {
    serde_yaml_ng::from_value(value).map_err(|error| format!("{path}: {error}"))
}

fn parse_reviewer(value: Value, skills_folder: Option<&Path>) -> Result<Role, String> {
    let path = "reviewer";
    let raw = decode(value, path)?;
    for (name, present) in [
        ("seat", raw.seat.is_some()),
        ("settles", raw.settles.is_some()),
        ("harms", raw.harms.is_some()),
    ] {
        if present {
            return Err(format!("{path}: unknown key `{name}`"));
        }
    }
    let personality = required_text(raw.personality, "personality", path)?;
    let looks_for = optional_text(raw.looks_for, "looks_for", path)?;
    let skills = skill_names(raw.skills, false, path)?;
    let skills = load_list(&skills, skills_folder, path)?;
    Ok(Role {
        personality,
        looks_for,
        skills,
    })
}

fn parse_advisor(
    value: Value,
    path: &str,
    skills_folder: Option<&Path>,
) -> Result<AdvisorRole, String> {
    let raw = decode(value, path)?;
    let seat = required_text(raw.seat, "seat", path)?;
    let settles = required_text(raw.settles, "settles", path)?;
    let harms = raw
        .harms
        .ok_or_else(|| format!("{path}: `harms` is required"))?;
    let harms = check_harms(harms, path)?;
    let personality = required_text(raw.personality, "personality", path)?;
    let looks_for = required_text(raw.looks_for, "looks_for", path)?;
    let skills = skill_names(raw.skills, true, path)?;
    let skills = load_list(&skills, skills_folder, path)?;
    Ok(AdvisorRole {
        seat,
        settles,
        harms,
        personality,
        looks_for,
        skills,
    })
}

fn skill_names(
    values: Option<Vec<String>>,
    required: bool,
    path: &str,
) -> Result<Vec<String>, String> {
    let Some(names) = values else {
        if required {
            return Err(format!("{path}: `skills` is required"));
        }
        return Ok(Vec::new());
    };
    for name in &names {
        check_name(name, "skill name").map_err(|error| format!("{path}: {error}"))?;
    }
    Ok(names)
}

fn check_harms(harms: Vec<Harm>, path: &str) -> Result<Vec<Harm>, String> {
    let mut checked = Vec::new();
    for harm in harms {
        if harm == Harm::None {
            return Err(format!(
                "{path}: harm `none` must be leak, data, user_error or broken_service"
            ));
        }
        if checked.contains(&harm) {
            return Err(format!(
                "{path}: harm `{}` is listed twice",
                harm_name(harm)
            ));
        }
        checked.push(harm);
    }
    Ok(checked)
}

fn required_text(value: Option<String>, key: &str, path: &str) -> Result<String, String> {
    let value = value.ok_or_else(|| format!("{path}: `{key}` is required"))?;
    check_text(&value, &format!("{path}: {key}"))
}

fn optional_text(value: Option<String>, key: &str, path: &str) -> Result<Option<String>, String> {
    match value {
        Some(value) => check_text(&value, &format!("{path}: {key}")).map(Some),
        None => Ok(None),
    }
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
    use crate::test_support::{ROLES, SETTINGS};
    use std::os::unix::fs::symlink;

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
            "reviewer:\n  personality: Calm and careful.\n  looks_for: Look for whole-change failures.\n  skills: []",
            "reviewer:\n  personality: Calm and careful.\n  looks_for: Look for whole-change failures.\n  skills: [read-first]",
        );
        let roles = roles.replace(
            "  security:\n    seat: REV SEC\n    settles: login, permissions, personal data\n    harms: [leak]\n    personality: Suspicious by default.\n    looks_for: Your subject is security and personal data.\n    skills: []",
            "  security:\n    seat: REV SEC\n    settles: login, permissions, personal data\n    harms: [leak]\n    personality: Suspicious by default.\n    looks_for: Your subject is security and personal data.\n    skills: [read-first]",
        );
        let config = DeskConfig::parse(&settings, &roles).unwrap();
        assert_eq!(config.book.reviewer.personality, "Calm and careful.");
        assert_eq!(
            config.book.reviewer.looks_for.as_deref(),
            Some("Look for whole-change failures.")
        );
        assert_eq!(config.book.reviewer.skill_text(), "Read the change first.");
        let security = &config.book.advisors["security"];
        assert_eq!(security.seat, "REV SEC");
        assert_eq!(security.settles, "login, permissions, personal data");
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
                "reviewer:\n  personality: Calm and careful.\n  looks_for: Look for whole-change failures.\n  skills: []",
                "reviewer:\n  personality: Calm and careful.\n  looks_for: Look for whole-change failures.\n  skills: [review]",
            ),
        );
        let config = DeskConfig::from_folder(root.path()).unwrap();
        assert_eq!(config.book.reviewer.skill_text(), "Skill body.");
    }

    #[test]
    fn role_text_must_be_present_and_short_enough() {
        let config = DeskConfig::parse(SETTINGS, ROLES).unwrap();
        assert_eq!(config.book.reviewer.personality, "Calm and careful.");
        for (roles, expected) in [
            (
                ROLES.replace("personality: Calm and careful.", "personality: '   '"),
                "must not be empty",
            ),
            (
                ROLES.replace(
                    "personality: Calm and careful.",
                    &format!("personality: '{}'", "x".repeat(MAX_ROLE_TEXT + 1)),
                ),
                "longer than",
            ),
            (
                ROLES.replace("    seat: REV SEC\n", ""),
                "`seat` is required",
            ),
            (
                ROLES.replace("    settles: login, permissions, personal data\n", ""),
                "`settles` is required",
            ),
            (
                ROLES.replace("    harms: [leak]\n", ""),
                "`harms` is required",
            ),
            (
                ROLES.replace("    personality: Suspicious by default.\n", ""),
                "`personality` is required",
            ),
            (
                ROLES.replace(
                    "    looks_for: Your subject is security and personal data.\n",
                    "",
                ),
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
                "unknown field `extra`",
            ),
            (
                ROLES.replace(
                    "    personality: Suspicious by default.",
                    "    extra: 1\n    personality: Suspicious by default.",
                ),
                "unknown field `extra`",
            ),
            (
                ROLES.replace("    harms: [leak]", "    harms: [leak, leak]"),
                "listed twice",
            ),
            (
                ROLES.replace("    harms: [leak]", "    harms: [other]"),
                "unknown variant `other`",
            ),
        ] {
            let error = DeskConfig::parse(SETTINGS, &roles).unwrap_err();
            assert!(error.contains(expected), "{expected}: {error}");
        }
        let entry_error =
            DeskConfig::parse(SETTINGS, &ROLES.replace("    seat: REV SEC\n", "")).unwrap_err();
        assert!(entry_error.contains("advisor `security`"), "{entry_error}");
        let unknown_error = DeskConfig::parse(
            SETTINGS,
            &ROLES.replace(
                "    personality: Suspicious by default.",
                "    extra: 1\n    personality: Suspicious by default.",
            ),
        )
        .unwrap_err();
        assert!(
            unknown_error.contains("advisor `security`") && unknown_error.contains("extra"),
            "{unknown_error}"
        );
        let root_error = DeskConfig::parse(
            SETTINGS,
            &ROLES.replace("schema_version: 1", "schema_version: 1\nextra: 1"),
        )
        .unwrap_err();
        assert!(
            root_error.contains("packs/advisors.yml") && root_error.contains("extra"),
            "{root_error}"
        );
        // A reviewer's looks_for and skills may be absent; the example omits looks_for.
        let roles = ROLES.replace("  looks_for: Look for whole-change failures.\n", "");
        let config = DeskConfig::parse(SETTINGS, &roles).unwrap();
        assert!(config.book.reviewer.looks_for.is_none());
        let no_skills = ROLES.replace(
            "  looks_for: Look for whole-change failures.\n  skills: []\n",
            "  looks_for: Look for whole-change failures.\n",
        );
        assert!(DeskConfig::parse(SETTINGS, &no_skills).is_ok());
    }

    #[test]
    fn duplicate_yaml_keys_are_refused_before_a_map_can_drop_one() {
        let duplicate_root =
            ROLES.replace("schema_version: 1", "schema_version: 1\nschema_version: 1");
        let error = DeskConfig::parse(SETTINGS, &duplicate_root).unwrap_err();
        assert!(error.contains("packs/advisors.yml"), "{error}");
        let duplicate_advisor = ROLES.replace("  security:\n", "  security:\n  security:\n");
        let error = DeskConfig::parse(SETTINGS, &duplicate_advisor).unwrap_err();
        assert!(error.contains("packs/advisors.yml"), "{error}");
        assert!(error.contains("security"), "{error}");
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
                "  security:\n    seat: REV SEC\n    settles: login, permissions, personal data\n    harms: [leak]\n    personality: Suspicious by default.\n    looks_for: Your subject is security and personal data.\n    skills: []",
                &format!(
                    "  security:\n    seat: REV SEC\n    settles: login, permissions, personal data\n    harms: [leak]\n    personality: Suspicious by default.\n    looks_for: Your subject is security and personal data.\n    skills: [{name}]"
                ),
            )
        };
        let error = DeskConfig::parse(&settings, &with_skill("missing")).unwrap_err();
        assert!(
            error.contains("advisor `security` skill `missing`"),
            "{error}"
        );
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
        write(&root.path().join("skills/plain/SKILL.md"), "Plain text.\n");
        let config = DeskConfig::parse(&settings, &with_skill("plain")).unwrap();
        assert_eq!(config.book.advisors["security"].skill_text(), "Plain text.");
        write(
            &root.path().join("skills/unclosed/SKILL.md"),
            "---\ntitle: x\n",
        );
        assert!(
            DeskConfig::parse(&settings, &with_skill("unclosed"))
                .unwrap_err()
                .contains("no closing")
        );
        write(
            &root.path().join("skills/long/SKILL.md"),
            &"ä".repeat(MAX_SKILL_CHARS + 1),
        );
        assert!(
            DeskConfig::parse(&settings, &with_skill("long"))
                .unwrap_err()
                .contains("longer than")
        );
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
        assert!(
            DeskConfig::parse(SETTINGS, &with_skill("good"))
                .unwrap_err()
                .contains("no skills_folder")
        );
    }

    #[test]
    fn settings_and_roles_must_agree() {
        let missing_definition = ROLES.replace(
            "  database:\n    seat: REV DB\n    settles: schema, migrations, stored data\n    harms: [data]\n    personality: Conservative and concrete.\n    looks_for: Your subject is the database and stored data.\n    skills: []\n",
            "",
        );
        let error = DeskConfig::parse(SETTINGS, &missing_definition).unwrap_err();
        assert!(
            error.contains("database") && error.contains("not defined"),
            "{error}"
        );

        let undefined_rule = SETTINGS.replace(
            "  - {advisor: security, reason: auth, path: 'auth'}",
            "  - {advisor: other, reason: auth, path: 'auth'}",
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
                "  - {advisor: security, reason: auth, path: 'auth'}",
                "  - {advisor: contracts, reason: auth, path: 'auth'}",
            );
        let error = DeskConfig::parse(&unlisted_rule, ROLES).unwrap_err();
        assert!(error.contains("not listed"), "{error}");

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
        let extra = format!(
            "{ROLES}  billing:\n    seat: REV BILL\n    settles: bills\n    harms: [leak]\n    personality: Exact.\n    looks_for: Bills.\n    skills: []\n"
        );
        assert!(DeskConfig::parse(SETTINGS, &extra).is_ok());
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
                SETTINGS.replace(
                    "companies: [deepseek, meta, openai, anthropic]",
                    "companies: []",
                ),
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
        let live_without_rules =
            format!("{}rules: []\n", SETTINGS.split("rules:\n").next().unwrap());
        assert!(
            Settings::parse(&live_without_rules).is_ok(),
            "{live_without_rules:?}"
        );
    }
}
