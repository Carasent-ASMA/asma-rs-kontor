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
        let mut replacing = false;
        if let Some(bound) = &ps.origin {
            ensure(
                bound.reference.eq_ignore_ascii_case(&key)
                    && bound.ticket == ticket
                    && bound.branch == pr.branch,
                LEAD_UNPROVEN,
            )?;
            let current = fetch_exact(self.paseo, &bound.lead.chat, &self.cfg.folder).await?;
            match current {
                Some(a) if a.archived_at.is_none() => {
                    ensure(
                        !ps.retired.contains(&a.id) && bound.matches(&a, ticket, &key),
                        LEAD_UNPROVEN,
                    )?;
                    if bound.head == pr.head {
                        return self.check_competing_lead(&key, &bound.lead).await;
                    }
                }
                // An incomplete native lookup returns an error above. Only a
                // confirmed departure permits a different implementation parent.
                _ => replacing = true,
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
        let mut historical = false;
        let mut exact = false;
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
            if ps.retired.contains(parent) {
                historical = true;
                continue;
            }
            let Some(lead) = fetch_exact(self.paseo, parent, folder).await? else {
                historical = true;
                continue;
            };
            if lead.archived_at.is_some() {
                historical = true;
                continue;
            }
            if !checkout(&builder, &lead, ticket, pr) {
                historical = true;
                continue;
            }
            ensure(role_allowed(&lead), LEAD_UNPROVEN)?;
            exact |= owns_pull(&lead, ticket, &key);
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
                    && ps.origin.as_ref().is_none_or(|o| {
                        o.epic == binding.epic
                            && o.lead.role == binding.lead.role
                            && (o.lead == binding.lead || replacing)
                    })
                    && proof
                        .as_ref()
                        .is_none_or(|o| o.lead == binding.lead && o.epic == binding.epic),
                LEAD_UNPROVEN,
            )?;
            proof.get_or_insert(binding);
        }
        let Some(binding) = proof else {
            // A stale checkout is not evidence against a verified PR label.
            // Never downgrade an existing origin to labels after it changes.
            ensure(ps.origin.is_none(), LEAD_UNPROVEN)?;
            if historical {
                let (choice, _) = find_lead(self.paseo, ticket, &key, None, &ps, folder)
                    .await?
                    .ok_or(LEAD_UNPROVEN)?;
                let active = fetch_exact(self.paseo, &choice.chat, folder)
                    .await?
                    .ok_or(LEAD_UNPROVEN)?;
                ensure(
                    active.archived_at.is_none()
                        && owns_pull(&active, ticket, &key)
                        && choice == LeadBinding::from_agent(&active),
                    LEAD_UNPROVEN,
                )?;
                self.check_competing_lead(&key, &choice).await?;
            }
            return Ok(());
        };
        // Never choose by recency. When a parent has gone, its successor
        // must have both the checkout proof above and an explicit PR claim.
        let renewed = ps.origin.as_ref().is_some_and(|o| o.lead == binding.lead);
        ensure(
            (!historical && !replacing) || renewed || exact,
            LEAD_UNPROVEN,
        )?;
        ensure(!replacing || !renewed, LEAD_UNPROVEN)?;
        self.check_competing_lead(&key, &binding.lead).await?;
        self.set(&key, |p| {
            if replacing && let Some(old) = p.origin.take() {
                p.retired.insert(old.lead.chat);
                p.selected = Some(binding.lead.clone());
            }
            // Leave the old pending send and chat intact. The normal gone
            // path accounts for the original delivery before any handover.
            p.origin = Some(binding)
        })
    }

    async fn check_competing_lead(&mut self, key: &str, binding: &LeadBinding) -> Res<()> {
        // Paseo label filters compare exact strings, while GitHub repository
        // names are case-insensitive. Build the active claim index once per poll.
        if self.lead_claims.is_none() {
            let mut claims = BTreeMap::<String, BTreeSet<String>>::new();
            for role in ["LSA", "TPM"] {
                for other in agents(
                    self.paseo,
                    &label_map(&[("role", role)]),
                    false,
                    &self.cfg.folder,
                )
                .await?
                {
                    if let Some(pr) = other.labels.get("pr") {
                        claims
                            .entry(pr.to_ascii_lowercase())
                            .or_default()
                            .insert(other.id);
                    }
                }
            }
            self.lead_claims = Some(claims);
        }
        let claims = self
            .lead_claims
            .as_ref()
            .and_then(|m| m.get(&key.to_ascii_lowercase()));
        ensure(
            claims.is_none_or(|ids| ids.iter().all(|id| id == &binding.chat)),
            LEAD_UNPROVEN,
        )
    }
}
