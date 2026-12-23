//! The project's own choices: models, limits and risk rules.

use regex::Regex;
use serde::{Deserialize, Serialize};

/// Everything a project selects for its desk.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Models for the checker, in the order they are tried.
    pub checkers: Vec<Model>,
    /// Models for specialists, in the order they are tried.
    pub specialists: Vec<Model>,
    /// The most specialists one reviewed commit may get.
    pub max_specialists: usize,
    /// How long one session may work before the desk gives up on it.
    pub timeout_minutes: u64,
    /// Paths the risk rules skip, such as documentation and tests. They are
    /// still reviewed.
    pub rules_skip: Pattern,
    /// Files without text that need no reader, such as pictures and fonts. Any
    /// other changed file that cannot be read stops the review.
    pub no_text: Pattern,
    /// What needs a specialist.
    pub rules: Vec<Rule>,
}

impl Settings {
    /// Read and check one settings document.
    ///
    /// # Errors
    /// Names what is wrong with the document.
    pub fn parse(text: &str) -> Result<Self, String> {
        let settings: Self = serde_yaml_ng::from_str(text).map_err(|e| e.to_string())?;
        if settings.checkers.is_empty() || settings.timeout_minutes == 0 {
            return Err("the desk needs a checker and a time limit".to_owned());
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

/// Which specialist a rule or a question asks for. The order is the order in
/// which they are called when there are too many.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Specialist {
    /// Login, permissions and personal data.
    Security,
    /// Schema, migrations and stored data.
    Database,
    /// Contracts other services depend on.
    Contracts,
}

impl Specialist {
    /// The seat name shown in the review room.
    #[must_use]
    pub const fn seat(self) -> &'static str {
        match self {
            Self::Security => "REV SEC",
            Self::Database => "REV DB",
            Self::Contracts => "REV API",
        }
    }
}

/// One fixed risk rule. It fires on a path, on a changed line, or on either.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Who must look.
    pub specialist: Specialist,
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
#[derive(Debug, Deserialize)]
#[serde(try_from = "String")]
pub struct Pattern(pub Regex);

impl TryFrom<String> for Pattern {
    type Error = regex::Error;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Regex::new(&text).map(Self)
    }
}
