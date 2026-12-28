//! A builder can prove its original parent even when the epic lead predates PR labels.
use super::*;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Binding {
    pub(super) lead: LeadBinding,
    builder: String,
    epic: String,
    ticket: String,
    reference: String,
    branch: String,
    head: String,
}

impl Binding {
    pub(super) fn matches(&self, a: &PaseoAgent, ticket: &str, reference: &str) -> bool {
        self.ticket == ticket
            && self.reference.eq_ignore_ascii_case(reference)
            && a.id == self.lead.chat
            && a.archived_at.is_none()
            && role_allowed(a)
            && a.labels["role"] == self.lead.role
            && a.labels.get("task").is_none_or(|t| t == ticket)
            && a.labels.get("epic").is_none_or(|e| e == &self.epic)
            && a.labels
                .get("jira.issue")
                .is_none_or(|j| j == &self.epic || j == ticket)
            && (a.labels.get("jira.issue") == Some(&self.epic)
                || a.labels.get("epic") == Some(&self.epic)
                || a.labels.get("task").is_some_and(|t| t == ticket))
            && a.labels
                .get("pr")
                .is_none_or(|r| r.eq_ignore_ascii_case(reference))
    }
}

fn git(path: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .env_clear()
        .env("PATH", std::env::var_os("PATH")?)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .current_dir(path)
        .arg("--no-replace-objects")
        .args(args)
        .output()
        .ok()?;
    out.status.success().then_some(())?;
    Some(String::from_utf8(out.stdout).ok()?.trim_end().to_owned())
}

fn checkout(builder: &PaseoAgent, lead: &PaseoAgent, ticket: &str, pr: &Pull) -> bool {
    let Some((_, name)) = split_repo(&pr.repository) else {
        return false;
    };
    let Ok(root) = fs::canonicalize(&lead.cwd) else {
        return false;
    };
    let path = root
        .join(".worktrees")
        .join(ticket.to_ascii_lowercase())
        .join(name);
    if fs::canonicalize(&builder.cwd).ok().as_ref() != Some(&path) || !path.join(".git").is_file() {
        return false;
    }
    let Some(remote) = git(&path, &["config", "--local", "--get", "remote.origin.url"]) else {
        return false;
    };
    let repo = remote.strip_suffix(".git").unwrap_or(&remote);
    [
        "git@github.com:",
        "https://github.com/",
        "ssh://git@github.com/",
    ]
    .iter()
    .any(|prefix| {
        repo.strip_prefix(prefix)
            .is_some_and(|r| r.eq_ignore_ascii_case(&pr.repository))
    }) && git(&path, &["symbolic-ref", "--short", "HEAD"]).as_ref() == Some(&pr.branch)
        && git(&path, &["rev-parse", "--verify", "HEAD"]).as_ref() == Some(&pr.head)
}

impl Keeper<'_> {
    pub(super) async fn bind_origin(&mut self, pr: &Pull) -> Res<()> {
        let key = pr.reference();
        let ps = self.ps_or_default(&key);
        let Some(ticket) = find_ticket(&pr.branch, &self.cfg.ticket) else {
            return ensure(ps.origin.is_none(), LEAD_UNPROVEN);
        };
        if let Some(bound) = &ps.origin {
            ensure(
                bound.reference.eq_ignore_ascii_case(&key)
                    && bound.ticket == ticket
                    && bound.branch == pr.branch
                    && !ps.retired.contains(&bound.lead.chat),
                LEAD_UNPROVEN,
            )?;
            if bound.head == pr.head {
                return self.check_competing_lead(&key, bound).await;
            }
        } else if ps.selected.is_some()
            || ps.chat.is_some()
            || ps.pending.is_some()
            || ps.creation.is_some()
            || ps.start_unconfirmed
            || pr.head.len() != 40
            || !pr.head.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Ok(());
        }
        let folder = &self.cfg.folder;
        let builders = agents(
            self.paseo,
            &label_map(&[("task", ticket), ("role", "SWE")]),
            true,
            folder,
        )
        .await?;
        let mut proof: Option<Binding> = None;
        for builder in builders {
            let Some(parent) = builder.parent_agent_id() else {
                continue;
            };
            let Some(epic) = builder.labels.get("epic") else {
                continue;
            };
            if builder.labels.get("orchestration").map(String::as_str) != Some("paseo-direct")
                || builder
                    .labels
                    .get("pr")
                    .is_some_and(|r| !r.eq_ignore_ascii_case(&key))
                || !Path::new(&builder.cwd).ends_with(
                    Path::new(&ticket.to_ascii_lowercase())
                        .join(split_repo(&pr.repository).ok_or(LEAD_UNPROVEN)?.1),
                )
            {
                continue;
            }
            let lead = fetch_exact(self.paseo, parent, folder)
                .await?
                .ok_or(LEAD_UNPROVEN)?;
            if !checkout(&builder, &lead, ticket, pr) {
                continue;
            }
            ensure(
                role_allowed(&lead) && !ps.retired.contains(parent),
                LEAD_UNPROVEN,
            )?;
            let binding = Binding {
                lead: LeadBinding::from_agent(&lead),
                builder: builder.id.clone(),
                epic: epic.clone(),
                ticket: ticket.to_owned(),
                reference: key.clone(),
                branch: pr.branch.clone(),
                head: pr.head.clone(),
            };
            ensure(
                binding.matches(&lead, ticket, &key)
                    && ps
                        .origin
                        .as_ref()
                        .is_none_or(|o| o.lead == binding.lead && o.epic == binding.epic)
                    && proof
                        .as_ref()
                        .is_none_or(|o| o.lead == binding.lead && o.epic == binding.epic),
                LEAD_UNPROVEN,
            )?;
            proof.get_or_insert(binding);
        }
        let Some(binding) = proof else {
            return ensure(ps.origin.is_none(), LEAD_UNPROVEN);
        };
        self.check_competing_lead(&key, &binding).await?;
        self.set(&key, |p| p.origin = Some(binding))
    }

    async fn check_competing_lead(&self, key: &str, binding: &Binding) -> Res<()> {
        for other in agents(
            self.paseo,
            &label_map(&[("pr", key)]),
            false,
            &self.cfg.folder,
        )
        .await?
        {
            ensure(
                !role_allowed(&other) || other.id == binding.lead.chat,
                LEAD_UNPROVEN,
            )?;
        }
        Ok(())
    }
}
