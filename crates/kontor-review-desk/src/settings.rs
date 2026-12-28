//! The project's own choices: roles, companies, limits and risk rules.

use std::path::PathBuf;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// Everything a project selects for its desk.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The reviewer's role in the fleet.
    pub reviewer: String,
    /// The advisors who may be called, first one first. Their roles are
    /// `advisor/<name>` in the fleet.
    pub advisors: Vec<String>,
    /// The most advisors one reviewed commit may get.
    pub max_advisors: usize,
    /// Only these companies may receive code.
    pub companies: Vec<String>,
    /// Where the skill files are. Needed only when a role names a skill.
    #[serde(default)]
    pub skills_folder: Option<PathBuf>,
    /// How long one session may work before the desk gives up on it.
    pub timeout_minutes: u64,
    /// Paths the risk rules skip, such as documentation and tests. They are
    /// still reviewed.
    pub rules_skip: Pattern,
    /// Files without text that need no reader, such as pictures and fonts. Any
    /// other changed file that cannot be read stops the review.
    pub no_text: Pattern,
    /// What needs an advisor.
    pub rules: Vec<Rule>,
    /// Where the desk works by itself. Without it the desk only answers to a
    /// command.
    #[serde(default)]
    pub live: Option<Live>,
}

/// Where the desk works by itself.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Live {
    /// The id of the one Paseo server this desk works with. The same settings on
    /// another computer do nothing, so there are never two desks.
    pub server: String,
    /// The `paseo` command.
    pub paseo: PathBuf,
    /// The `gh` command, logged in with the desk's account.
    pub gh: PathBuf,
    /// The Paseo project that shows the review rooms.
    pub project: String,
    /// The desk's own folder. It must exist, and never inside a repository.
    pub folder: PathBuf,
    /// The reviewed repositories, as `owner/name`.
    pub repositories: Vec<String>,
    /// The most model sessions in 24 hours.
    pub sessions_per_day: usize,
    /// How many pull requests are reviewed at the same time.
    pub at_once: usize,
    /// The scheduled job of the desk that this one replaces. This desk does
    /// nothing while that job is still loaded. Empty when there is no other desk.
    pub replaces: String,
}

/// Whether a route may receive code: its company and any `service/...` prefix
/// in the model name must both be allowed.
///
/// # Errors
/// Names the company or service that is not in the settings.
pub(crate) fn check_companies(
    companies: &[String],
    company: &str,
    model: &str,
) -> Result<(), String> {
    let allowed = |name: &str| companies.iter().any(|allowed| allowed == name);
    if !allowed(company) {
        return Err(format!("company `{company}` is not in companies"));
    }
    if let Some((service, _)) = model.split_once('/')
        && !allowed(service)
    {
        return Err(format!("service `{service}` is not in companies"));
    }
    Ok(())
}

impl Settings {
    /// Read and check one settings document.
    ///
    /// # Errors
    /// Names what is wrong with the document.
    pub fn parse(text: &str) -> Result<Self, String> {
        let settings: Self = serde_yaml_ng::from_str(text).map_err(|e| e.to_string())?;
        if settings.reviewer.trim().is_empty()
            || settings.advisors.is_empty()
            || settings.timeout_minutes == 0
        {
            return Err(
                "the desk needs a reviewer, at least one advisor and a time limit".to_owned(),
            );
        }
        if settings.companies.is_empty() {
            return Err("the desk needs at least one company that may receive code".to_owned());
        }
        let mut seen = std::collections::BTreeSet::new();
        for name in &settings.advisors {
            crate::roles::check_name(name, "advisor name")?;
            if !seen.insert(name.as_str()) {
                return Err(format!("the advisor `{name}` is listed twice"));
            }
        }
        for rule in &settings.rules {
            if rule.path.is_none() && rule.code.is_none() {
                return Err(format!("the rule `{}` matches nothing", rule.reason));
            }
        }
        Ok(settings)
    }
}

/// One model route, and the company that receives the code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    /// The company, which is what independence is judged on.
    pub company: String,
    /// The Paseo provider id.
    pub provider: String,
    /// The model id inside that provider.
    pub model: String,
    /// The reasoning effort.
    #[serde(default)]
    pub effort: Option<String>,
}

impl Model {
    /// Neither the maker nor a named serving company can advise its own review.
    pub(crate) fn independent_of(&self, other: &Self) -> bool {
        let service = |m: &Self| m.model.split_once('/').map(|(s, _)| s.to_ascii_lowercase());
        let (a, b) = (service(self), service(other));
        !self.company.eq_ignore_ascii_case(&other.company)
            && !a
                .as_ref()
                .is_some_and(|s| s.eq_ignore_ascii_case(&other.company))
            && !b
                .as_ref()
                .is_some_and(|s| s.eq_ignore_ascii_case(&self.company))
            && (a.is_none() || a != b)
    }
}

/// One fixed risk rule. It fires on a path, on a changed line, or on either.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Who must look.
    pub advisor: String,
    /// Why, in words an author understands.
    pub reason: String,
    /// Fires when a changed path matches.
    #[serde(default)]
    pub path: Option<Pattern>,
    /// Fires when an added or removed line matches.
    #[serde(default)]
    pub code: Option<Pattern>,
}

/// A regular expression that was compiled when the settings were read.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "String")]
pub struct Pattern(pub Regex);

impl TryFrom<String> for Pattern {
    type Error = regex::Error;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Regex::new(&text).map(Self)
    }
}
