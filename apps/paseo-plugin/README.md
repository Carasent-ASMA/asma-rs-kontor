# Kontor Paseo plugin

The Kontor-owned Paseo plugin. It provides the native Kontor Sessions navigator and
the KR-11 foundation of the Kontor relaunch plan (ASMA-8507): the decided
binding hooks plus the `before("workspace.create")` placement guard. The
navigator reads Paseo directly and works without `kontord`.

The manifest requires Paseo `>=0.19.1`, with no upper version bound. Older
versions are unsupported. Features still require their runtime capabilities;
meeting the version floor alone does not qualify every feature.

## Scoped permission recovery

One operator-owned opt-in file grants bounded automatic recovery for declared
read-only steps without a repeated human request for each routine round. The
file is `$PASEO_HOME/plugin-config/kontor/scoped-permission-goals.json`, mode
`0600` (owner-only, no group or other bits). `$PASEO_HOME` may be a normal
operator-owned private directory or one direct absolute symlink owned by the
current user inside a safe containing directory, resolving to an
operator-owned private physical directory. The plugin validates the raw
`PASEO_HOME` (or normal `~/.paseo` fallback) once at entry before registering
Questions or the permission hook, shares that one validated physical identity
between both, and anchors Questions, pin and goal reads, claims and rechecks
to that same physical path. Invalid startup authority or later identity drift,
untrusted chains, writable intermediates, traversal, or an unavailable,
broken, group/world-writable or unsafe home fails closed as invalid, never
absent, without registering the hook, opening a claim store or bulk-answering
reads. Nested `plugin-config` and `kontor`
directories must remain real operator-owned directories without group or other
write permission, and the policy and pin files keep their owner-only `0600`
controls. The plugin registers its
permission hook when its worker starts only if an operator policy is enabled
then; a first opt-in when neither this file nor the exact pin file is enabled
at startup needs a supported `paseo plugin reload` (or install/restart) before
the hook exists. Once registered, each observation re-reads both operator
files. An absent, disabled, invalid, expired or ended file grants nothing new;
existing v1 `pinned-permission-dispositions.json` exact pins keep their own
behavior and claims. An invalid or contradictory exact pin file (for example
allow and deny for one binding, or unreadable authority) also blocks goal
recovery and manual handoff, because the absence of a denial cannot be
established from an untrusted pin source. The neutral example is
[`scoped-permission-goals.example.json`](scoped-permission-goals.example.json).

An active goal binds its revision, server, project, workspace, agent, provider
session, working directory, parent Paseo envelope, expiry, total step limit
(`maxSteps`) and per-step `maxUses`. It can cover multiple fresh native request
ids for the same exact declared resource until one of those limits is reached.
Each use is claimed durably before dispatch in the same private SQLite store as
the exact pin claims, and the policy, snapshot, workspace, deny conflicts and
claims are rechecked before sending. A replay, restart or overlapping worker
never sends the same request twice; an unknown send remains uncertain and is
never retried automatically. Completion, revocation, expiry or exhaustion ends
the goal.

Only the live Paseo 0.21.5 OpenCode v1 `read` tool projection is accepted:
`kind: "tool"`, `name: "read"`, one exact canonical absolute path in
`input.patterns` and the matching `detail.input` (`type: "unknown"`,
`permission: "read"`, tool `messageID`/`callID`, empty `metadata`, null
`output`), plus exactly one eligible `allow_once` action. V2 action vocabulary
(`once`/`always`/`reject`), other providers, extra fields, non-empty metadata,
alternate target fields, synthetic `path` shorthand, options, relative,
traversal, wildcard or symlink-ambiguous paths are declined and the native
request stays pending. A goal may also declare an optional route to a distinct,
operator-authorized existing executor in the same server and verified project.
The plugin verifies the caller, executor and both workspace placements for the
exact approved step and target and requires the verified project identities to
match. Paseo 0.21.5 sends by agent id and has no atomic conditional dispatch
bound to both the caller's pending request and the executor's exact envelope,
so the plugin never sends the declared `reference` or any delegate message
automatically, and never falls back to a direct allow for a routed goal. It
keeps the request pending, consumes no goal use or claim, and emits one
redacted explanation in the hook log and Questions review:
"Paseo cannot confirm who would receive this request at the moment it is sent.
The request is still waiting. Use the original session to review it." The
Questions list and accept handler share one conservative refusal rule
independent of grant eligibility: any active route on that caller holds bulk
reads even when detail or action eligibility is incomplete, only permanent
allowance is offered, the target is ambiguous or missing, or session, parent
or workspace evidence conflicts or drifts. An invalid or unreadable policy
also holds bulk reads rather than treating them as unrouted. Reads for callers
without an active route and ordinary questions keep their normal rules;
continue routed coordination manually in the original session. The route check
proves only eligibility at observation time, never dispatch, execution or
consumption.

The host can prove the Paseo agent envelope, its provider session identity and
the exact pending request surface; it cannot prove file usage, references,
ownership, backup or that the operation itself succeeded. After an answered
direct permission, arrival of the request at the session only shows that the
request is no longer pending (`operationOutcome: "unverified"`); it is not
proof that the file operation completed. Immediately before a direct response,
the plugin re-reads the exact caller and pending request as its last awaited
step, then synchronously rechecks policy, pins, expiry and cancellation. A
host-side race after that final read, such as a simultaneous manual resolution,
changed or denied request, permission decision or cancellation between the read
and the send, can only be arbitrated by the host; the plugin does not loop
snapshots, retry or send a second answer. Routed goals never dispatch on this
host, so they claim neither execution nor consumption. OpenCode v1
child/subsession permission events projected onto one Paseo parent have no
child id in this surface, so the plugin cannot distinguish them from the
parent's own request: use an isolated Paseo agent and session per subsession or
leave those requests to the operator. No goal grants shell, write, deletion,
broad wildcard, self-approval or permanent authority.

To inspect or revoke, read the operator file and the private claim/evidence
tables under `$PASEO_HOME/plugin-state/kontor/pinned-permission-dispositions-v1/claims.sqlite`.
Set `enabled: false`, set the goal `state` to `"revoked"` (or `"completed"`),
or remove the file; the next observation rechecks and stops using it. Prefer a
new `revision` for any scope edit. If a send is unconfirmed, inspect the native
session and its outcome before any manual action; the plugin never resends the
unknown request.

The Kontor Questions review never offers or bulk-accepts consequential changes,
reads held by an active route or an invalid/unreadable goal policy, or
unknown/effectful tool requests; the server recomputes the same refusal rule on
answer, while the host's own per-request choice remains available.
Read-only shell commands and web lookups stay pending through the native host
when unsupported, without a second question or warning in the review. For an
opaque shell request, the inline reason says that we cannot verify what the
command could change and to leave it paused unless its effect is understood;
it uses no command parsing or raw input. A short plain-language explanation is
shown only for a structured file write/edit/patch/delete. It is goal-aware and
plain: it says why the action is paused, the potential irreversible loss, the
unknowns about need and backup, a safer recommendation and the explicit safe
default if the operator waits, then asks one question about the consequential
action (for example, "Should I change this file?") rather than asking whether
to choose the safe default. It never claims facts about workspace placement,
ownership or other activity, uses operator-owned goal evidence and never
untrusted request titles, commands or raw paths. It names a deletion target
only when its structured path exactly matches an operator-declared path;
otherwise it says the item's identity cannot be confirmed. Decision rows
replace the raw request title with a safe label.

### Goal operations (held)

`server/goal-operations.ts` defines `kontor_goal_inspect` to read one approved
resource or compare it with its approved baseline. A version 2 request specifies
the operation, resource ID and operation key. The installed entry supplies no
authority, so it registers no goal tool. Files, labels, environment variables,
requests and v1 goals cannot enable it.

`withTrustedCapabilities({ goalOperations })` lets trusted code supply a
protected authority. The authority authenticates the caller, checks consent,
tracks the usage budget, handles retries and cancellation, and supplies
confined file snapshots. The tool checks the snapshots and computes the result
without opening files itself. The authority must approve release of each
result, including a replay.

Public holds use a closed set of data-free codes. Unknown authority reasons
become `authority-response-invalid`. Requests, delivered results and recorded
replay values are detached so an alias cannot change a released result. The
test authority binds the exact grant, request and both snapshot digests, and
checks its synthetic caller/session generation at spend and release. These
single-process checks model a protected host generation fence; SDK refreshes
alone cannot provide that fence on a live host.
The fixture's synchronous caller reader is itself a modeled capability;
installed tool contexts do not supply it.

If the authority cannot confirm that the session may use the tool, the
session opens without it. If authorization or release fails during a call,
the tool returns a short reason and withholds the file content.

Activation requires review of three capabilities.

- The host authenticates each invocation and supplies its origin, session
  generation and invocation ID.
- A protected consent path records the operator's approval.
- A protected executor confines access to approved resources.

`test/fixtures/goal-operation-authority.ts` models these capabilities.
Live provider trials remain outstanding.

## AI capacity

**Portfolio → AI capacity** covers all projects on the current host. **More →
Settings** opens the same card. Expand an account for its observed time, used
and remaining percentages, reset times and measured balances. **Refresh** asks
for a new snapshot. It does not force manual sources to refresh in Paseo.

- A window at zero is at its limit. A window with up to 10% left is low.
  A model-specific limit alone cannot establish that a session is blocked.
  Reports may overlap. Never add a Paseo report to a ZeroSub account.
- Cached readings, reports at least 15 minutes old and passed resets suppress
  current amounts. Missing or future timestamps leave freshness unknown.
  The card ages locally without polling. A dash means the value is unknown
  or does not apply. Report numbers and account letters apply to one snapshot.
- The optional public Node connector uses the configured loopback
  `paseoHost` and checks server identity before and after reading
  `listUsageReports`. The host-only `providers.listUsage()` fallback is partial.
  Unknown sources and malformed rows are flagged as gaps. The card accepts
  up to 100 reports with 32 windows and 32 balances each. Z.ai quota windows
  and reported plan credits remain separate from cash balances.
- Optional ZeroSub v1 accounts appear first. **Other reports** retains the
  Paseo rows. Affected sessions require a recent, unambiguous route to a
  restricted account and an exact match in the live directory. Pending moves
  are excluded. Expand the count for up to five sessions per page and choose
  **Details**. Missing routes or an unavailable directory leave impact unknown.
- **Session account** in Sessions and Start or switch uses the exact agent
  filter. A pending move and the last 100 canonical timeline entries can add
  switch history. A continuation requires an explicit `continuedIn.agentId`
  and a matching session. Session token totals remain separate.
- A busy host can take 18 seconds or more to answer `zerosub.state`. Host-wide
  route reads therefore allow 50 seconds connected, a 54-second server outer
  bound and a 56-second client deadline; session-scoped route reads keep their
  short bounds. The capacity summary, controls and History read independently.

### History

Select **History** for used-quota observations over local calendar time. The
chart shares one time axis and one 0–100% used axis; lines break at resets and
at gaps with no observation, and the first single observation renders even when
its timestamp precedes collection coverage. Dense series omit point markers and
share tap targets without hiding points; distinguish them by colour and line
pattern. Legend and tap labels use the same live Accounts name plus a short
stable opaque tag, and never invent a letter for an offline account.
`limitedUntil` remains an account block estimate, never a proven human wait.

- **Last** days, weeks or months is rolling from now. **Days**,
  **Weeks**, **Months** presets, **Custom** dates and **Apply** use the
  inclusive local calendar: each preset ends at exclusive local midnight
  after its last day, with the next day's UTC offset across a DST change.
  The range is capped at 400 days. Invalid dates are rejected, not clamped.
- **Weekly**, **5 hours**, **Models** and **All windows** pick the window
  kind and reset the selected series; provider and account filters narrow it
  further. The default is one plain weekly series per account (filling to eight
  only when weekly series are absent or fewer), and separate model windows stay
  separate series. A live snapshot still shows the current route in
  **Session account**; a changed route is never inferred as a switch.
- In **Capacity & cost**, select **Switch history by chat** to inspect the
  last 100 canonical entries in a chat, within the selected period. Account
  filters use exact private keys. Unmatched provider changes stay visible
  when no account or provider filter is set. A continuation alone proves no
  change of vendor. The timeline can show a switch during a limit without
  establishing why the switch happened.
- **Recorded route evidence** keeps bounded private host-scoped observations
  of route changes, continuations, reasons and observed account readiness
  under `<paseoHome>/plugin-state/kontor/capacity-history-v1/route-evidence.json`.
  It uses opaque chat, account and event references, allowlisted provider
  display names and public model identifiers only: no raw chat content,
  account names, credentials, new hook or permission. Timeline reads and
  host-wide routing observations add to it; observed account route changes
  have cause unknown. Sampled routing and timeline observations of one switch
  reconcile one-to-one in either arrival order and after restart, with
  timestamp precision and UTC offsets normalized the same way; genuine
  repeated A-to-B-to-A-to-B changes stay distinct. It survives worker restart
  and plugin rollback because it is a separate file the prior plugin version
  never reads.
- **Automatic takeover** requires a successful Kontor move, its original
  exhaustion event and a matching host, chat, provider pair and event time.
  The latest 1,024 move receipts are kept in the worker and durably in the
  private route evidence store, so proof survives restart. The period view
  lists saved move receipts without opening their chats and marks which are
  proved by a recorded timeline provider switch. An unmatched receipt is shown
  only as a move receipt, never as an automatic takeover. Native history can
  still prove the move. Model names are limited to recognized public
  identifiers.
- The availability bars distinguish observed coverage from confirmed closed
  limits. Account time adds closed spans; a limit carried in from before the
  period is clipped to the period and not counted as a new hit. A block ending
  at its own observed reset is counted through the ready observation; an
  interior or unproved reset crossing withholds its duration even when another
  quota window observed the account. A continuous same-cycle observation
  bracketing the exclusive period end within the sampling cadence proves
  coverage to that boundary only and never supplies in-period usage, peaks or
  events; a post-period bracketing value is not exposed, and coverage is never
  fabricated after a cadence gap, reset change or unknown reading. Elapsed
  time counts concurrent limits once. Work delayed keeps recorded
  limit-caused and outage-caused waits separate; overlapping waits in one chat
  count once, and a missing start makes the affected delay unknown. A records
  snapshot more than a minute older than the period end leaves a missing tail,
  so its delay totals are marked incomplete. Vendor incidents are linked to accounts and
  route events by matching provider and recorded time only, never shown as a
  cause or inferred from proximity. Shares require historical token
  attribution. Dated fees and metered spend use their recorded currencies.
  Missing evidence stays unknown. No charges are estimated from balances or
  subscription limits. Narrow screens and enlarged text stack the totals,
  account names and rows instead of breaking words mid-token.
- The exact table under **Coverage, gaps and exact values** pages 40
  observations at a time. Coverage is the union of continuous observed
  intervals in the selected series, not the sum of account or source coverage
  and not the first-to-last distance. A reading gap above twice the sampling
  cadence (capped at one hour), an unknown/stale/cached/future reading or a
  reset change breaks the interval. A late contradictory reading also clears
  any carried span that crosses it, including downstream points; the graph
  uses the same cadence rule and never interpolates over a break. Sampler
  heartbeats alone never claim coverage. A sparse series can still have few
  readings inside that union.
- **Limit episodes** lists observed transitions into and out of a limited
  account state. **Account block estimates** shows only what a source reported
  as the blocked-until time. **Recurring use** requires fully elapsed,
  independent reset cycles whose actual observed union covers at least 70% of
  the cycle, with observations near the start and reset, no hole above a
  quarter of the cycle, no current or clipped cycle and no mixed downgrade.
  Eight weekly readings one day apart therefore establish nothing, while
  dense weekly history keeps its evidence through seven-day compaction. Reset
  drift up to five minutes still counts as one cycle.

#### History storage and sampling

History is private to this host and bounded. It lives under
`<paseoHome>/plugin-state/kontor/capacity-history-v1/history.json` with private
permissions and atomic replacement, and restarts from the same file. A
persisted HMAC salt under `capacity-identity-v1/salt` derives stable opaque
report/account and window keys, namespaced so a native source and a ZeroSub
family with the same local id cannot collide; account ids, labels, chat and
secrets are never keys. Known model and window labels are canonicalized before
keying and persistence.
The store keeps 400 days, full resolution for seven days, hourly peak plus
latest from 7–90 days, then daily. Each compacted point keeps a validated
`observedFrom` start for its continuous observed interval, so dense weekly
evidence survives compaction without inferring coverage from an hourly or
daily point alone. The store is capped at 40,000 points and 8,192 per series,
8 MiB, 512 series, 2,000 coverage segments and 2,000 limit events; one read
returns at most 128 series, 4,096 points per series and 1,000 limit
transitions (including carried state as coverage context, never a new hit).
Truncation, reduced resolution and a partial limit set are labelled in the
view. `route-evidence.json` sits beside it with the same owner-only directory
and file checks, atomic replacement, a 1 MiB limit, 400-day retention and
caps of 2,000 events, 1,024 move receipts, 2,048 routes and 512 readiness
records; its read is host-scoped and an unreadable file degrades only the
route-evidence label. `history.json` keeps the prior version's exact schema
and provider vocabulary, so rollback reads and writes continue to work; only
live display names such as OpenCode are kept separate from stored providers.
The background sampler also records observed account route changes and latest
readiness in the separate route store, still using only the loopback
`zerosub.state` read.

The background sampler calls only the loopback `zerosub.state {}` endpoint
every ten minutes (configurable from one minute to one day through
`KONTOR_PLUGIN_CAPACITY_SAMPLE_MS`). Its passive read has a 50-second inner
bound and each sample a 54-second outer deadline. It never lists reports,
forces a vendor refresh or reads OpenCode stats, keeps one sample outstanding,
does not retry or overlap runs and stops on cleanup.
Native Paseo and ZeroSub report observations are stored only as a byproduct of
an existing host-wide capacity read, after the host self-check; a
session-scoped read is never recorded. A duplicate reading at the same
observation instant is deduplicated, and a conflicting duplicate is discarded
rather than overwritten. The 54-second outer sample deadline owns the record:
a reply or connection that finishes later is closed and never stored. A store
is validated before atomic replacement; unsafe individual provider or window
metadata is skipped and the previous valid file is preserved on failure.

### OpenCode usage

Select **OpenCode usage** for today, seven days (default) or 30 days in host
time. Switch the comparison bars between total input, output, estimated cost
and cache reads. Counts use K for thousands, M for millions and B for
billions. Choose **Exact counts** for the full totals and expand a provider
to read exact provider and model counts. Total input
includes new input, cache reads and cache writes. Cached input is the fraction
of that total served by reads. Reasoning appears separately from output.

**API-equivalent cost** sums only positive model estimates in USD. OpenCode
does not establish billed spend. Missing and zero rates remain unpriced.
Incomplete model coverage or unpriced rows make the estimate partial. Global
token counters come directly from the report. Provider totals cover only the
listed rows. **Remaining** shows each provider’s current host balance or
its setup state. Changing the period leaves balances and their observation
times alone. Historical estimates never reduce a displayed balance.

The server uses OpenCode 2.4.5 public CLI metadata from
`auth list --format json` (only top-level integration IDs) and
`stats --days 0|7|30 --models --cost --json --limit 100`. A connection means
listed on the host, without testing access. History can remain after a
connection disappears. The model catalog cannot prove a connection.
Unknown names receive worker-local opaque references. The plugin does not
read credential files, export authentication or run project commands.
It uses the first installed OpenCode executable in the Homebrew, local system,
system or default user OpenCode bin directories, from the filesystem root
with a restricted environment. Custom project settings and alternate data
homes are outside this view. Each command has an eight-second deadline and
a 512 KiB output cap. Concurrent requests for the same read share one run.

### Optional account records

**Capacity & cost** reads an optional, host-local snapshot alongside quota history.
It does not contact billing or status services. Without this source, waits,
account-attributed role shares, fees and outages remain unknown. Use only
records from an authorized export or confirmed manual entries. A usage report
without an account identity cannot supply account shares.

An authorized local data owner can atomically replace
`<paseoHome>/plugin-state/kontor/capacity-history-v1/records.json` with a
private regular file (mode `0600`, one link, at most 1 MiB) in the existing
owner-only history directory. The plugin reads the file on each history
request. It neither creates nor modifies the import. Use the exact server ID
and opaque ZeroSub `accountKey` from that host's capacity history. Do not
supply credentials, names, transcripts, or raw account IDs. The following
example uses fictional values.

```json
{
  "version": 1,
  "hostId": "example-host",
  "asOf": "2026-12-04T22:00:00Z",
  "usage": [{"id":"request1","account":"a1234567890abcdef0","at":"2026-12-04T09:00:00Z","role":"Keeper","tokens":200}],
  "charges": [{"id":"invoice1","account":"a1234567890abcdef0","at":"2026-12-04T08:00:00Z","kind":"subscription","currency":"EUR","minor":3000}],
  "waits": [{"chat":"job1","account":"a1234567890abcdef0","ready":"2026-12-04T09:01:00Z","started":"2026-12-04T09:12:00Z","cause":"limit"}],
  "outages": [{"provider":"Codex","start":"2026-12-04T10:00:00Z","end":"2026-12-04T10:08:00Z"}]
}
```

Give each usage entry and charge a stable identifier. Identical duplicates
count once. Conflicting identifiers invalidate the import. Use a known
Kontor role or `null` for unassigned usage. Subscription and metered charges
use nonnegative minor units and the original ISO currency. A wait records an
explicit `limit` or `outage` cause; only a wait with a recorded start
contributes to observed delay and a missing start leaves that delay unknown.
An `asOf` snapshot more than a minute before the viewed period end marks
recorded delay totals incomplete because later waits may be missing. Record outages independently of
account status. Incidents are linked to
outage waits and route events only when the recorded provider matches and
the times overlap, never as a cause from proximity. Use explicit offsets and
a snapshot time at or after every record. The limits are 4,096 usage entries,
512 charges, 1,024 waits and 256 incidents. The host masks identifiers before
returning records. A missing, mismatched or unreadable import leaves quota
history intact.

### Optional provider balances

Balances are off by default. Only an authorized host administrator can opt in
through the plugin server environment. Keep secrets in the host's secret
management system. Do not enter keys in Kontor or provide inference
credentials to enable these reads. Leave a source disabled unless an
appropriate dedicated secret is already available.

| Source | Host opt-in | Host secret reference | Measure |
| --- | --- | --- | --- |
| [DeepSeek](https://api-docs.deepseek.com/api/get-user-balance/) | `KONTOR_PLUGIN_DEEPSEEK_BALANCE=1` | `KONTOR_PLUGIN_DEEPSEEK_BALANCE_KEY` | Reported USD or CNY total by currency and API availability |
| [OpenRouter](https://openrouter.ai/docs/api/api-reference/credits/get-credits) | `KONTOR_PLUGIN_OPENROUTER_BALANCE=1` | `KONTOR_PLUGIN_OPENROUTER_BALANCE_KEY` | Management key only. USD credits less usage |

Expand a provider for setup help or its individual read time. **Disabled**
means the host has not opted in. **Not configured** means the opt-in lacks
a usable dedicated key. **Unavailable** covers denied access, timeouts,
invalid responses and a clock ahead of the client. **Unsupported** means
there is no balance reader. **Quota only** points to Accounts for any
reported Z.ai Coding Plan windows or credits. A history-only row has a
dash when there is no independent balance evidence.

Each successful balance read preserves zero and the reported currencies.
At 15 minutes it becomes **Stale**. Only current readings can show an
insufficient balance warning. Choose **Refresh** to read again. The balance
belongs to the configured host key. A provider match cannot establish which
account funded a session.

The plugin issues only fixed HTTPS GET requests to the documented endpoints.
Redirects are rejected. Each read has a four-second deadline and 16 KiB
response limit. No credentials, raw responses or service errors are returned
to the client or passed to OpenCode. The plugin makes no account, purchase,
sign-in or routing changes.

## Live dashboard evidence

`live-dashboard.read` is a bounded, read-only RPC that builds the typed
`kontor/live-dashboard@1` evidence model for Mission Control and Portfolio. Its
server handler is registered once by the installed plugin entry. It writes no
files, schedules no work, changes no hooks, permissions or settings. Portfolio
uses it for Delivery, Effort & effectiveness and live Keeper/decision evidence;
Mission Control uses the current-period read for Keeper and cross-source
decisions. Responses that arrive for a switched host, scope or period are
discarded.

### API

Input is `{ "hostId": string, "hours"?: 1..8760, "to"?: ISO-8601 instant, "from"?: ISO-8601 instant }`.
`hours` defaults to 24 and `to` defaults to now. `from` is optional; when present
it requires `to` and selects the exact window (for example a local-calendar day
period across a daylight change), overriding `hours`, with the same maximum
one-year span. The host id must match the current Paseo host; another host is
rejected. The window is `[from, to)`, the same half-open convention as capacity
history: `from` is inclusive and `to` is exclusive, so adjacent reporting periods
share one edge and an instant exactly at that edge counts only in the next
period. A `to` more than five minutes in the future is rejected.

The response contains `schema`, `hostId`, `readAt`, `window`, the selected
project identity, seven `sources` states, `goals`, `chats`, `decisions`,
`events`, `gaps`, `delivery` items and records, `review` items, `desk`, `keeper`
and role `effort`. Each source reports `status` (`ready`, `partial`, `stale`,
`absent`, `unavailable` or `invalid`), a deterministic `confidence`
(`confirmed`, `partial`, `stale` or `unknown`), `stale`, `partial`, `asOf`,
`checkedAt` and bounded `coverage` (`basis`, `from`, `to`, `complete`,
`truncated`, `gaps`). Explicit output truncation booleans cover goals, chats,
decisions, events and gaps. Unknown data is never rendered as zero.

### Sources and joins

| Source | Native reader reused | Projection |
| --- | --- | --- |
| `issues` | configured read sources (`jira`, `plan`, `decisions`) | Jira identity first, historical Jira capture as fallback, canonical plan graph goals, recorded decisions, issue/plan events and explicit conflicts |
| `chats` | Paseo `fetchAgents` on the verified current host | bounded chat directory with safe label allowlist, role, desk, parent, timestamps, goal and PR links; no chat bodies, cwd, options or errors |
| `usage` | Tokenomics usage ledger | role effort and role activity events from ledger facts inside the window; active seconds remain null when the ledger is untimed |
| `git` | live delivery report and configured delivery records | delivery milestones for non-bot PRs, configured records and events; merged is separate from qualified, released and deployed |
| `review` | live review report | review counts by PR; findings and fixes are aggregate-only because their source dates are date-only |
| `desk` | native PR desk snapshot | current rows, stages, limits, events, desk decisions and conflicting-head gaps |
| `keeper` | selected `orchestration/pr-keeper.yml` and its `keeper.json` | bounded PR state, owner questions, pending/unknown delivery, creation, selected/retired chats and events; no sentences, message text, trouble prose or raw comments |

Goal ids are stable join keys: `issue:<KEY>`, `plan:<sourceId>` and
`plan:<sourceId>:<nodeId>`. Chats, decisions, PRs, desk rows and Keeper rows
carry `goalId`/`goalIds` and `chatId`/`chatIds`; a chat may link more than one
goal. PR references canonicalize an organization-qualified ref only when the
owner matches the selected project forge. Events are deduplicated by stable
source, kind, type, subject, instant, revision and discriminator; conflicting
payloads for one id stay visible as gaps.

### Limits and limits of evidence

* A source that is missing, malformed, offline or stale stays explicit as
  `absent`, `invalid`, `unavailable`, `partial` or `stale`. A configured
  revision mismatch, equal-order Jira identity disagreement, duplicate
  disagreeing PR record, plan workstream conflict or desk commit-head mismatch
  fails closed and records a conflict gap.
* Date-only fields (`updated`, finding/fix dates, direct commit dates and Keeper
  state without an exact timestamp) never create events. Missing metadata does
  not create a false zero, a delivery claim or a guessed merge. `st.merged`
  without a valid merge instant leaves merged `unknown`.
* Qualification, release and deployment are not supplied by the current
  readers; those stages stay `unknown` and the gap is marked `unsupported`.
  A configured release record is reported as a record, never as proof that a
  merged PR was released or deployed.
* Keeper `keeper.json` has no state-level observation timestamp. Its reported
  `stateTime` is the newest exact timestamp present in the selected state file,
  not a file-watcher heartbeat. Prose and message bodies are withheld; only
  structured ids, counts, booleans and exact times leave the server.
* Reads are bounded: at most 64 configured sources, 5 chat pages of 200 entries,
  5,000 goals, 1,000 chats, 500 decisions, 2,000 events, 256 gaps, 64 roles,
  1,000 delivery items, 500 delivery records, 500 review rows and 500 Keeper
  PRs. Configured source reads have a per-source budget and failures are
  isolated per source.
* The RPC is read-only and host-scoped. It never reads credential files, opens
  a provider runtime or returns raw chat bodies, user names, cwd, tool options,
  raw desk text or Keeper prose.

The focused synthetic suite is `test/live-dashboard.test.ts`; the installed
entry registration is covered by `test/server-entry.test.ts`.

## When a vendor runs out

**More → Settings → When a vendor runs out** holds one ordered list of vendors
for this host. When ZeroSub reports that every account of a chat's vendor is
used up, Kontor moves that same chat to the first vendor in the list that has
room. The chat keeps its ID, title, labels, workspace and workers. Kontor opens
no new chat. The list is empty, and the move is off, until you add a vendor.

- **Who does what.** ZeroSub switches accounts within one vendor. Kontor acts
  only on ZeroSub's final row, for Claude and ChatGPT chats, and uses Paseo's
  provider switch. Turn off ZeroSub's option to continue on another provider.
  While that option is on, ZeroSub makes its copy and Kontor moves nothing.
- **Kontor's own workers stay out.** A chat with a `fleet` label belongs to
  Kontor's worker continuation, and one with a `kontor.*` label to `kontord`.
  Neither is moved or gets a note.
- **You choose the permissions.** Each vendor in the list has the mode a moved
  chat runs in. Kontor skips a vendor whose mode Paseo ranks looser than the
  chat's own. That ranking has four levels and does not compare the vendors'
  rules: OpenCode's Build follows your OpenCode configuration. It has neither
  the checks of Claude's Auto mode nor the sandbox of ChatGPT's Auto-review.
- **Chats that ask you stay.** Only a chat that already runs without asking a
  person moves: Claude in Auto or Bypass, ChatGPT in Auto-review or Full Access.
  A chat with its own vendor settings, such as blocked tools or a read-only
  sandbox, also stays, because Paseo's switch does not carry them.
- **One attempt per limit.** Kontor skips a vendor whose accounts are used up,
  one it cannot check and one the chat left in the last 30 minutes. It checks
  the chat again just before the move, so a new message from you or a choice at
  ZeroSub's account button wins. If the chat stays, one note in it says why.
- **What the chat loses.** The next model receives the latest part of the
  history and the command that reads all of it. Commands that ran in the
  background may stop with the move; the first message says so.
- **Limits.** Kontor waits up to five minutes for ZeroSub's row. A plugin
  reload during that wait leaves the chat where it stopped. A ZeroSub row that
  Kontor does not recognise never moves a chat. Kontor does not check
  limits that cover one model only, so a chat can move to such a model and stop.

`test/limit-switch.test.ts` covers the decisions and `test/limit-switch-card.test.tsx`
the settings card.

## Host monitor

**More → Settings → Host monitor** adds an optional sidebar footer line for the
machine running the Paseo daemon: CPU, RAM, system disk and, when selected on
macOS, one external drive. Press the line for a popover with uptime, load
average, memory pressure/cache detail and around three minutes of history for
CPU, memory and system/external disk throughput. The footer stays out of the
sidebar until **On** is saved for this host. With several servers in one Paseo
app, the footer follows the server chosen in Kontor's server picker and uses
that server's own monitor readings and settings.

- **Host-scoped settings.** The `host-monitor` settings document is shared by
  every client of the host and is off by default. It stores only the enable
  switch, the selected external volume's UUID and an optional short label. The
  selected short label is shown next to the external-drive icon in the footer
  and in the popover.
- **On-demand discovery.** The Settings card does not list or discover drives
  until **Add drive** or **Change drive** is pressed, or an absolute mount path
  is submitted with **Add by mount path**. Discovery and `diskutil` reads run on
  the host and never probe arbitrary paths; raw volume UUIDs are not shown in
  the UI. Selecting a different drive clears the previous drive's throughput
  history and rates.
- **macOS counters.** Memory details read `vm_stat` and
  `sysctl kern.memorystatus_vm_pressure_level`; CPU uses host CPU times. System
  and external throughput read
  `ioreg -r -c IOBlockStorageDriver -a -l -d 3` and `plutil` converts plist
  output from stdin (no shell, bounded output buffer and 5 s total
  command-plus-`plutil` deadline). Capacity comes from `statfs`. External
  volume listing accepts both APFS containers (`APFSVolumes`) and non-APFS
  formatted `Partitions`, skipping non-volume partitions such as EFI.
  `diskutil info -plist` is checked freshly
  for the selected volume UUID, `Internal: false` and mount path before its
  counters are attributed, so a reused mount cannot hand another volume's I/O
  to the selected drive. Shared or ambiguous physical stores (for example
  multi-store APFS containers) are not attributed to the external drive.
- **Honest states.** A successfully discovered list that lacks the selected
  volume (or reports it unmounted) shows **Offline**; a failed discovery shows
  **Unavailable** and keeps the last valid measurement without presenting it as
  online; an unselected drive is **Unselected**. The footer never replaces a
  valid measurement with an empty zero on a settings read or sample tick. A
  missing counter reports no rate rather than zero.
- **Sampling bounds.** System samples run every two seconds and disk discovery
  every thirty seconds; a transient disk discovery or command timeout retries
  once near-term, while an identity mismatch is not retried, and system and
  external disk reads run independently. History holds 90 samples in memory and
  resets when the plugin reloads, the host restarts, the monitor is disabled or
  the selected drive changes. Samples never overlap: an in-flight sample or disk
  read is reused, command failures and rejections are contained, and stopping
  the plugin clears timers so a late result cannot restart sampling.
- **Live macOS check (opt-in).** Ordinary test runs keep the live test skipped.
  On macOS only, opt in explicitly with
  `KONTOR_HOST_MONITOR_LIVE=1 pnpm --filter @carasent/kontor-paseo-plugin exec vitest run test/host-monitor-live-macos.test.ts`.
- **Privacy.** Only local system counters and local external-volume metadata are
  read, and only while configured. Statistics and the selected drive label are
  shown to every Paseo client connected to the host, including remote ones. The
  plugin contacts no other service. macOS is required for external disks and
  throughput; CPU, RAM and system disk capacity also work on other systems
  where those counters are available.

## Native Tokenomics reports

Open **More → Tokenomics** in the existing Kontor screen. This read-only native
destination reads reports already produced on the selected host. It does not
collect transcripts, schedule work, price usage or require `kontord` or a central
ledger. Kontor's project/epic header does not filter the report; its own controls do.

Configure the host-owned `$PASEO_HOME/plugin-config/kontor/tokenomics.json`:

```json
{ "root": "/srv/example-tokenomics-report" }
```

The root must be absolute. `KONTOR_PLUGIN_TOKENOMICS_ROOT`, when present, takes
precedence; invalid configuration fails visibly. Clients cannot supply paths.
The configured native read RPC reports `sourceKind` as `environment`, `config`,
`unconfigured` or `invalid`. Older responses and direct harness roots have no
attested category. This identifies selection precedence, not the root itself;
installed verification also binds the configuration, current report revision
and released source to the completed reload.
The reader accepts `data.json` (`consumption/data@2`, at most 32 MiB), the
optional private `_stats/live.js` (at most 16 MiB) and the optional private
`_stats/usage.json` (`tokenomics/usage@1`, at most 32 MiB). `live.js` must contain
only `window.ASMA_LIVE = <JSON object>;`; no JavaScript runs. Reads require regular
files, reject file symlinks, check size/change during reading and close descriptors.
The source stays outside this repository. Use synthetic data for public fixtures.

| Group | Native pages | Accounting and controls |
| --- | --- | --- |
| Tokenomics | Overview; Epic progress; Progress between checks; Activity; Roles & models; Pivot; All usage; Coverage & prices | Periods in Oslo time; workstream lifecycle and multi-select dimensions; revision cuts and re-cut deltas; captured progression; timeline metrics/range, parallel work, flags and dates; role shares, Adam lifecycle, model cost splits; four-level pivot with drill-down/presets; local-store categories, epic/Unknown ledger and coverage; original price bases. |
| Code Review | Overview; Fix rate; Submitters; Repositories; PRs | Period only, live desk state; findings/outcomes, decided-finding fix-rate floor, reviewer/file breakdown, review/fix/coordination costs and finding details. |
| Delivery | Overview; People; Repositories; Jira vs GitHub; Bugs & code quality; Pull requests | Period only, live collection; bot exclusion, default-branch lines, test/doc shares, merge times, churn/rework, Jira/PR joins, SZZ attribution and trace details. |

**Overview** is the first page and answers who used what. It reads only
`_stats/usage.json`, in which the collector records every request once and links it
to its session, role, model, tool, ticket, epic and workstream. Tokens, cost or agent hours are
shown as a trend by hour, day or week, coloured by role, provider or tool, above
one ranked list. Opening a row filters the whole page and shows the next level:
workstream, epic, ticket, session, model. The path above the page leads back, and
a ticket or epic links to its tracker. A period is compared with the one before it
only when daily checks had begun before both. An unfinished day is compared up to
the same hour, and a check missed in either period makes the page call the change
approximate. The page states missed checks, including checks that have stopped,
records from before the first check, tokens without a price and the share of tokens
linked to an epic or workstream. Work without a link stays visible as **No epic**,
**No ticket** or **No workstream**. The page has its own period, grouping and
measure; the period, revision and filters of the other pages do not change it. While
an answer loads or fails, the last one stays with the selection it belongs to. A
host without the file says so, and the other pages keep working. CSV export holds
every row of the current grouping.

**Agent hours and role time** add up the working time of every session, also when
sessions run at the same time. The collector writes the seconds as `active`, one
value per usage row: the recorded answer time where the tool keeps one, otherwise
the time since the session's previous request, at most five minutes. Sub-agents
inside one session share its clock. The list is optional. Without it the page shows
Tokens and Cost only, defaults to Tokens and omits role timing. A timed host opens on
**Hours** and **Role** and retains Tokens and Cost behavior.

For a timed host the Overview draws one slim segmented role-time bar under the
selected scope and under every Workstream, Epic and Task row (and above sessions for
a selected task). Each line expands its named role durations and share, including
small or missing roles, epic-only time and unattributed time. A shared scale spans
the visible scope, the Hours + Role legend shows exact durations for the period or
the selected daily bar, and the lower role lines stay independent of the selected
bar. Role keys/colours group unknown roles under the shared `Other` colour while
keeping distinct role names (`No role` for an empty session role) separate in the
role-time detail. Role timing is reconciled with the ledger's `active` seconds and
computed on the host as compact validated aggregates for the selected period, path
and visible rows; raw ledger records are never sent. Ledgers without `active` stay
supported.

On task queries and selected-task paths the host also reads the validated delivery
snapshot through the existing live report reader and joins PRs by exact issue key
(PRs only, excluding bots). A task timeline shows recorded role totals and grouped
Oslo-day activity from ledger hours (latest 120 active days), plus verified UTC PR
opened/merged timestamps (at most 12 PRs per task; at most 50 visible or selected
task timelines, with omitted rows stated). On a merged PR where both verified
timestamps exist in order it also shows elapsed time to merge, labelled as
`Opened to merge · 3 h 30 m`, and states that this is elapsed clock time, not
recorded active role time. Positive sub-minute durations stay in seconds and are
never rounded to zero. Timestamps require a precise date, time and timezone;
date-only, ambiguous, impossible or out-of-order values are rejected at the live
reader and shared validation boundary and remain missing. Missing, truncated or
incomplete delivery metadata and missing PR timestamps are stated explicitly once
while the role view stays usable. Hourly ledger buckets never imply exact work
spans, QA waits or release times. No verified release timestamp is collected for
live timelines, so release time is never inferred.

Progress uses each captured check's aggregates; other Tokenomics pages re-cut the
current extract at the selected cut. All usage ignores the main filters and
revision. Live analytics ignore the revision and other filters. Unknown epic/role,
missing evidence, coverage floors and unpriced tokens remain explicit. Cost bases
stay those of the collector, including billed and blended rows.

Native tables and inline SVG preserve the report’s chart families, time axes,
stacking, legends and hierarchy. The supported SDK validates each SVG against
its 64 KiB limit. An over-limit chart is composed from lossless layers on the same
scale; the composition is bounded to 32 MiB and refuses visibly rather than
omitting data. Pointer/touch inspection and selectable chart data expose exact
values. All ordinary selectors float in anchored overlays, including choices
inside filter sheets; short lists omit search. Phone navigation and grouped
filters keep data visible, and contextual info controls hold secondary prose.
The surrounding Paseo chrome stays host-owned. Tables fetch bounded 50-row chunks
continuously after full aggregation; search and sorting cover the full result.
CSV exports include every matching row, independently of loaded display chunks.
Pivot exports leaves, excluding duplicated subtotals. CSV includes generation,
revision, selection and coverage/cost qualifiers; unpriced zero cells are not
known zero costs. On desktop, **Export CSV…** opens the existing sheet without a
read or file action. **Prepare CSV** validates the complete snapshot, then a
separate **Download CSV** gesture hands those bytes to the Web/Electron download
manager. This path never opens the native save picker. Closing or changing the
selection, observed source or connection discards prepared/in-flight results.
Cancelling before preparation makes no export request; cancelling preparation
ignores its already-issued read. A later browser cancellation cannot undo that
read and triggers no further request. Dispatch reports only **Download requested**;
the browser owns save/cancel/write completion.
**Copy complete CSV** remains available; native iOS/Android additionally offer
Share CSV text, with truthful cancel/error outcomes. No export writes a daemon
host file. Spreadsheet formulas in text are escaped. Exports are refused when
their source is unavailable, and a changed content hash requires a refresh.

Reports older than 48 hours, absent/malformed live data, partial collection and
offline/failed reads remain visible. An offline retained snapshot is marked stale
and cannot be refreshed/exported. This is prototype support; browser rendering in
the review harness does not qualify a physical phone or an installed Paseo build.
The existing `apps/kontor-prototype` harness exposes synthetic `tokenomics`,
`tokenomics-stages` and `tokenomics-offline` scenarios without installation.
Timed scenarios use the production live role-time and PR-only task-timeline paths.
Only `tokenomics-stages` attaches the optional rich `stages` fixture with synthetic
QA rounds, waits, verified releases and seeded missing records; production reads
return `roleTime` and `timelines` and never populate `stages`.

## Saved session summaries on stock Paseo

Summarize & copy uses Paseo's agent creation, timeline and finish APIs.
It reads a bounded tail of up to 48 source history items and 24,000 message
characters, then runs a separate, visible summary helper session. The helper's
route is an available provider and model from the host catalogue with a
supported non-dangerous mode, or the host's `summary` agent profile when one is
configured, independently of the source provider. No read-only sandbox is
claimed. It never prompts the source or a destination. A working source must
finish first. Provider execution and installed client behavior still need
release-owner readback.

Kontor saves immutable revisions in its own plugin state. Each new revision
records the exact source ID, captured history epoch/sequence range and input
hash. A changed source epoch creates a new revision rather than rewriting the
old pin. Generation intent and worker identity are saved before dispatch. A
retry reads the same uncertain worker; it does not send another prompt. A
confirmed provider/parse failure permits an explicit new attempt. Before saving,
Kontor verifies the worker's effective route, provider-session identity and
complete canonical history: one exact initial prompt/client-message ID followed
by the returned assistant text. Missing correlation, history gaps or another
user turn stay held without resending. A source provider-session change during
capture refuses generation. Older jobs without prompt correlation remain held.
These files
have one plugin worker as writer; multiple workers sharing a root are not
qualified.

The helper session runs in one operator-designated workspace, named in
`$PASEO_HOME/plugin-config/kontor/summary.json` (default
`~/.paseo/plugin-config/kontor/summary.json`) as
`{"workspaceId": "…", "projectId": "…", "cwd": "/absolute/directory"}`. A new
job reads that file, and the native workspace must read back with exactly that
id, project and directory, not archiving, as a `directory` workspace in a
`non_git` or `directory` project, before the job is recorded. A repository or
worktree workspace is refused, and so is a directory with another active
workspace beneath it (by path segment: `..checkout` is a name beneath it, and
only a `..` segment leaves it), so a helper never runs above a checkout. A missing or invalid file holds the summary path
(containment, below): nothing is written or started. A workspace that does not
read back that way records no job, creates no helper and keeps the capture; the
message names the workspace id. The job records the placement
with `owned: false` before anything is sent; a retry reads the helper back
against the recorded placement, not a changed file. The helper is
created through the workspace's own create, so no job makes a project or
workspace. The helper's own readback must match too, also on retry. A helper
whose own readback does not match right after create is kept with its
correlation, and its output stays held; nothing is resent. Cleanup archives only
the helper and never closes the designated workspace.

A `creating` job recorded by an earlier version has no placement and may
already have been sent with a per-job directory under its helper's key. A helper
that does not read back does not prove that create had no effect, so the job is
held: it is never rewritten, never re-sent under that key, and no new helper is
started. Earlier released versions keyed the same history differently: 2d5afed8
on `[source id, boundary, source model]`, then `[source id, boundary]` until
agent messages were captured (d29bd08d), both over user and assistant messages
only. Before anything is dispatched, the generator looks up every former key
for the same source and history, also when a row under the current key exists.
Each unfinished row found there is an earlier attempt at this history:
`creating`, `waiting`, or `failed` without a correlated completed response
(below). It is qualified only when a recovery is recorded in it and its helper
does not read back by its exact id. A helper that reads back never qualifies an
attempt, whatever its status. In Paseo 0.16.2, archived, `closed` and with no
active turn is also what a helper reads back as after a restart repair, after a
repeated close that returned at once following a failed one (ACP, OMP and Pi)
and after a Claude close whose kill timed out. That readback cannot show that
the attempt's original work has stopped (AUD-A-R6-01). An
unqualified row is never folded, rewritten or marked: it holds every path that
could start a helper for this history, naming that row's file. It does not withhold a summary that is already
complete under the current key, and it does not stop the generator reading the
correlated result of the current key's own helper: neither starts a helper.
Once every earlier attempt is qualified, each is
kept byte for byte under `superseded/`, named in `previousWorkers` of the one job
this history keeps, and removed; at most one new helper and key is made. Qualified attempts are
folded only into a complete current row or into that new job, never into an
unfinished current row. A `complete` former row, or a `failed` one that records
a correlated completed response, is history and is left as it is.
An unfinished row under a key the generator does not derive here,
for example one 2d5afed8 keyed on a model the source no longer runs, may still
be an earlier attempt at this history. It is set aside only on evidence that it
belongs elsewhere: its capture names another source, or another history in the
current boundary format, or, with no capture, its helper reads back labelled for
another source. Otherwise, and when the row cannot be read or parsed, it holds every path
that could start a helper, naming its file, until its helper no longer reads
back and a recovery is recorded in it. A row with no capture whose helper does
not read back therefore holds the summaries of every source, not only its own.
Such a row is never folded, rewritten or marked, and its `creating` state keeps
its container held in the dry run below.

A capture that cannot be read or parsed is unavailable evidence, as if the row
had none: it places the row nowhere and proves nothing (not another source or
history, not completion, not a safe replacement), and the checks above decide
(RB-1). That closure fix and the merge of master at the Paseo `>=0.17.4` floor
leave the summary-placement and containment criteria C1–C5 unchanged. X1–X3
stay BLOCKED: automatic recovery where the helper still reads back, the healthy
exit (A-07), and a public native quiescence capability (AUD-A-R6-01). This is
not a full slice-A recovery pass or ASMA-8580 completion.

A fresh helper with a new key replaces a held job only when an operator records
a recovery disposition in the job,
`"recovery": {"disposition": "retire-legacy-create", "evidence": "…", "recordedAt": "…"}`,
naming the reconciled evidence, and its helper does not read back by its exact
id. That applies to a legacy `creating` job, to a placed `creating` job that an
earlier call recorded (below), to a `waiting` job and to a `failed` job without
a correlated completed response. The recovery is the operator's record: the plugin does not
verify its evidence, and it is not native evidence that the earlier attempt had
no effect. Without it such a job is held with a plain message; it is never
re-keyed because its helper does not read back. On retirement the job's exact
bytes are kept at `generation-jobs/superseded/<worker id>.json`, written once:
an existing archive with the same bytes is a replay, and one with other bytes
holds the job and is never replaced. Just before it retires anything, the
generator reads each attempt again; its bytes must be unchanged and its helper
must still not read back, or nothing is retired.

Only a job the same call wrote sends its first create. A placed `creating` job
an earlier call recorded, with no recovery, whose helper does not read back, is
held: its create is never sent again, not even under its own key. Paseo 0.17.4
runs a failed startup again under the same key when nothing registered before
the failure, so a keyed repeat is not always the replay of a retained outcome,
and an absent helper does not show that the first request had no effect
(AUD-A-REL-03). That includes a create the host could not confirm
(`agent_request_outcome_unknown`), one lost before it reached the host, and a
call that stopped at its last binding check after writing its job. Named
residual: Paseo records neither that a runtime which failed before registration
was released, nor a retained unknown outcome for it. Until it does, such a job
is released only by a recorded recovery.

A job whose helper reads back is never retired, `closed` or not. That helper's
correlated reply is still read: a valid reply completes the job. A correlated
completed response that is not four nonempty sections marks the job failed
with its origin and answer, `"failure": {"origin": "invalid-output",
"responseHash": "…"}`, archives its helper and lets a retry start one new
helper: the failed job's exact bytes, with its message id, prompt hash, route
and session, are kept first at `generation-jobs/superseded/<worker id>.json`,
written once and read again just before (AUD-A-REL-02). A correlated provider
error marks the job failed and archives its helper, but holds the history: an
archived readback cannot show that the helper's work stopped (AUD-A-REL-01). A
`failed` job without `failure`, from a provider error or recorded by an earlier
version (including the legacy-prompt failures an earlier version replaced), is
held with its bytes unchanged under the current key, a former key or a key
not derived here alike. Its archived helper reads back and the recovery
recorder refuses it, so no supported route releases it; a later turn on the
source is a new history and proceeds. Anything else holds the job with its
bytes unchanged. An archived helper that never replied, for example one
archived after the generator timed out, stays held: no new helper is started,
nothing is resent, and the capture is kept. No supported route releases such a
job today, and the recovery recorder refuses it. Releasing it needs a host
signal that the attempt's work has stopped, which Paseo does not provide. Earlier
versions recorded a `closed` readback in the job as `terminal`, keeping the
earlier bytes at `generation-jobs/superseded/<worker id>.before-terminal.json`.
That record grants nothing now and nothing writes it: a `creating` or `waiting`
job that carries it is held with its bytes unchanged. A helper's session is
recorded in its job only while the helper is not archived, so reading a held
attempt does not rewrite it. A successful Claude close also does not prove that
the OS process exited: it logs a kill timeout and goes on. These limits belong
to the host, and the generator does not hide them.
A legacy helper that reads back live keeps its per-job directory check. The
host refuses a key it holds for a different request; the generator holds that
job with a plain message, never shows the host's text, and never escapes the
refusal with a new key.

Record a recovery with the reconcile runner, never by hand:

```sh
bun scripts/summary-container-reconcile.ts <daemon-port> <summary-state-root> \
  record-recovery <job-file> retire-legacy-create '<evidence reference>'          # dry run
bun scripts/summary-container-reconcile.ts <daemon-port> <summary-state-root> \
  record-recovery <job-file> retire-legacy-create '<evidence reference>' \
  --apply <beforeSha256 from the dry run>
```

It accepts only a `creating` or `waiting` job that records no recovery yet and
whose helper does not read back by its exact id. A job whose helper reads back
takes no recovery and has no supported release (see above). The evidence is any
non-blank reference: the runner checks that it is there, not what it shows. It
is an operator's note, not native evidence. The job
name, disposition and evidence are checked before the
runner opens any connection. The dry run prints the job's `beforeSha256`;
`--apply` must name it, and a job whose bytes have changed since is refused
unchanged, so drift stops that job. An apply holds `<job-file>.lock`, created
exclusively, from its final read to its replace, so two applies to one job never
both succeed; inside it the job must still be the reviewed bytes. The lock
records the apply's PID. A lock left by an interrupted apply refuses every later
apply to that job, which stays held, and nothing removes the lock automatically:
there is no expiry or reaping. The installation runbook's stale-lock procedure is
its only sanctioned removal. In an exclusive recovery window for that one job,
it keeps the exact regular lock file's bytes, hash and identity as evidence
(never a symlink or a wildcard), and correlates the recorded PID by pid, comm
and lstart with the interrupted apply. A live or ambiguous owner, an empty or
invalid lock with no corroborating owner evidence, or any change holds. Age
alone never decides, and no process is killed. Only an absent PID, or an
original apply shown completed or dead, establishes that no apply owns the lock;
that says nothing about the summary helper. The procedure rechecks the lock and
removes only that file, then dry-runs the job again and applies it only with the
fresh `beforeSha256`, under that job's existing authorization. If any condition
cannot be established, the lock and the job stay held. No job, capture or
receipt data is edited by hand. Before any change it keeps the job's exact
original bytes at
`generation-jobs/superseded/<worker id>.before-recovery.json`, written once.
The active record is then rewritten with every value it had (including
`promptHash` and `clientMessageId`) and only the `recovery` object added, by an
atomic replace; its whitespace and escape spelling may change, the archive keeps
the original. A record the job schema does not accept is refused unchanged.
Repeating the same evidence changes nothing. It never deletes a job, resends or
writes to the host. It does not read the host's creation receipt or verify the
evidence: the evidence must cite the installer's own receipt triage, and for a
job with a placement it must show that the job's keyed create is terminal,
because the fresh helper that replaces the job starts beside whatever that
create did.

**Takeover depends on it.** Taking over an idle session saves its handoff
summary first. Without a valid `summary.json`, that summary cannot be generated,
so every idle-source takeover answers "Its handoff summary could not be
generated: …" and is not started, and Summarize & copy fails closed. For a
running source, apply reads the designated workspace back before it stops the
source; when that fails, the takeover is refused and the source keeps running.
A later failure of the final summary itself, after the stop, still leaves the
source stopped with no successor, and the takeover ends uncertain.

The designated workspace is one singleton utility workspace named `SUMMARIES`
in the `DESK • ADAM` desk project, on the directory `summaries` under that
desk's root (by default `~/.local/share/paseo/desk-projects/ADAM/summaries`).
It holds only summary helpers. It is not an orchestration role or seat, and a
helper carries only its summary job and source labels. Its native ids live only
in `summary.json`, never in source. Activation is one install step, in this
order, before the plugin with this change is reloaded:

1. Find the existing `SUMMARIES` workspace in `DESK • ADAM`, or create it
   exactly once from that directory with the desk's explicit `projectId`. Read
   back its id, project, title, kinds (`directory` workspace, `non_git` or
   `directory` project) and directory. Another matching workspace, a path
   collision or a foreign occupant stops activation; nothing existing is
   renamed, moved or archived.
2. Write `summary.json` with that `workspaceId`, `projectId` and `cwd`, keeping
   the previous file (or recording that there was none), and read it back.
3. Only then install or reload the plugin with this change. A failure in step 1
   or 2 stops the install, so takeover never runs without a bound workspace.

A row that holds every source (above) keeps every new summary, and so every
idle-source takeover, held after the install until its own recovery is recorded.

**Containment and forward recovery, not rollback.** Reinstalling an earlier
plugin build is not a recovery of the summary path. The build installed before
this change does not see an unfinished row under a key it does not derive and
starts a helper beside it, and an older whole plugin would also remove any
placement prevention installed since. The SR-03 runs recorded what such a
downgrade does; they are evidence, not a procedure.

To contain the summary path on this build, move `summary.json` aside with its
bytes kept, `mv <paseo-home>/plugin-config/kontor/summary.json
<paseo-home>/plugin-config/kontor/summary.json.contained`, and read back that it
is absent. The plugin is not reloaded or disabled, so the placement guard and
`placement.json` keep running unchanged. From then on every summary call holds
before it writes or starts anything: no capture or job is written, no helper is
created, archived or waited on, and nothing is sent. A complete summary whose
prompt correlation matches is still returned, and saved as a revision as before
if it was not saved yet; that is the only write. Saved summaries stay readable.
Summarize & copy and idle-source takeover that need a new summary are refused,
and a running source is not stopped. A call already running when the file moved
stops at its last check before its create. One already waiting on its helper
finishes reading that one helper, at most the generator's 120-second wait, and
records that attempt's own result; it starts no other. Containment does not stop
a helper's own work on the host, and nothing here shows that it stopped: an
unfinished attempt stays in its row, and is read or held after recovery.

To recover, install a gated forward fix, or reinstall a retained, qualified
build of this change, with `summary.json` still aside, and read the installed
build back. Then move the same bytes back and compare their sha256 with the
saved file. Each held row resumes on its own path: a `waiting` row reads its
helper's result, while a placed `creating` row whose helper does not read back
(including one written by a call that stopped at its last check) and a row that
holds every source stay held until their own recovery is recorded.
Nothing is re-keyed or resent, and the workspace and existing saved summaries
are never changed.

Helpers created before this change made one project and workspace per job
under `generation-jobs/<helper id>`. Nothing closes those automatically.
`bun scripts/summary-container-reconcile.ts <daemon-port> [summary-state-root]`
is a read-only dry run on `127.0.0.1:<daemon-port>`; the port must be a decimal
integer from 1 to 65535. It lists each container with its proof: job state,
confirmed helper archive, a saved revision of the job's own capture (same
source, complete history boundary, cutoff and sections, not the input hash
alone), the helper's own readback bound to that exact workspace and project,
occupants and terminals. A matching directory only finds occupants; it never
proves ownership, so a second workspace on the same directory is held. Only
when every proof holds does a row name the supported
`paseo workspace archive <workspace-id>` command. Jobs that record a designated
placement (`owned: false`), waiting, creating, failed and unknown jobs, foreign
occupants and open terminals are always held. Running the
commands is a separate, gated operator step. An archived container leaves its
per-job project: `paseo project delete` would delete it, so it is not proposed.

Copy rereads the exact saved pin. Copy again uses that revision without
regeneration. A failed read or clipboard write keeps the saved revision visible.
Stock `copyText` confirms the write, not readback: paste into the sheet's
verification field to compare with the saved text. This does not read the
clipboard automatically.

### R28-only source composition

`contributeSessionSummaries(server)` registers navigator capabilities,
summary save/read/latest and the read-only native summary-resource search. Its default capabilities keep usage totals, draft
attachment and legacy Take over unsupported. The full repository entry passes
its existing aggregate capabilities to preserve separately owned features.
The summary module has no import of the attachment service and registers no
attachment handler.

For a baseline without summary server files, use complete source files rather
than a delta requiring their preimages. The runtime closure is
`server/session-summaries.ts`, `server/stock-summary-generator.ts`,
`client/session-summary.tsx`, `shared/session-navigator.ts` and
`paseo-plugin.json`, plus `shared/summary-attachments.ts` and
`client/summary-attachments.tsx` for native resource discovery. Apply the bounded
client entry/context, existing return-control/composer instruction and action
changes from this change; preserve all unrelated baseline wiring. Never copy
master's complete client/server entries onto an older installed composition. In that baseline's
`index.server.ts`, import `contributeSessionSummaries` and replace the existing
unsupported navigator-capabilities registration with
`contributeSessionSummaries(server)`. Preserve its other registrations; do not
copy the repository's full entry or add aggregate capabilities from another
feature. Remove the unused capability-contract import if nothing else uses it.
Do not include `server/session-summary-attach.ts`, its attachment test, or
`server/session-navigator.ts` in this closure. The focused summary store,
stock-generator and SummarySheet tests qualify this route; source entry tests
also assert a single capability registration and no attachment handler.
Composition still requires independent review before installation.

### Native saved-summary attachments (R29)

On the current Paseo release, **Choose summary attachment in destination** reads a saved
revision and shows its exact search identifier. It never generates on Attach,
writes a remote draft, starts a new lead or sends a turn. If no revision exists,
use Summarize & copy first. Cancel closes this preparation without effects.

Open the destination and check its title. In that composer's native **Attach**
menu, choose **Kontor saved summary**, then select the exact source/revision and
inspect its selected pill before sending. The existing Kontor composer pill
also exposes these instructions. Closing the picker without selecting leaves
existing attachments alone. Native selection toggles a duplicate off; do not
select it again to confirm it. Draft text and other attachments stay host-owned.

Kontor registers a stock attachment source whose read-only search returns the
exact persisted text with a stable revision ID. It returns at most 50 matches;
search the full identifier to find an older revision. Corrupt, empty or
inconsistent stored summaries refuse search rather than serving an invented
snapshot. Resource URNs identify revisions; they are not navigation endpoints.

Only the user's native selection adds the attachment. Search has no destination
context or selection receipt: preparation and copy must never claim attached,
verified destination, remote insertion, atomic binding or exactly-once behavior.
Query filtering is discovery, not per-target authorization. `draftAttach` stays
false because its legacy meaning is remote insertion. Client API registration
availability gates this distinct native route; unavailable apps explain why.
No stopped attachment service/handler, host or SDK patch is used.

The backend registers `sessions.summary-resources` alongside the existing R28
RPCs, retaining one capabilities handler and the current usage/prepared routes.
Installation still requires a fresh composition on the actual loaded baseline,
preserving R11/R32/R14/R34/R13; never install the former R28-only offline tar.
Stock/native picker, provider, clipboard and installed readback remain separate
qualification work after independent source review.

All three workflow/orchestration choices remain distinct: `kontor/kontor`,
`kontor/paseo`, and `free/paseo`. Free is a workflow choice. Summary and attachment
actions do not silently switch these choices; `free/kontor` is not another mode.

## Sessions navigator

The plugin adds the **Kontor** screen, one sidebar entry, one sidebar view,
one global Command Center command and an optional **Kontor** composer pill
for live agents with a workspace. The screen, sidebar and command are
navigation affordances; the pill is the in-session return control where the
composer supports it. The sidebar view puts the same Start or switch body
between Paseo's own header and footer.

### Sidebar view

On each device, open **Settings → Sidebar → Sidebar view** and select
**Kontor**. The **Kontor** row and the other rows under **Settings → Sidebar →
Header** may be switched off; the view and the in-session **← Kontor** pill
work without them. Each connected server's own Kontor adds the pill to that
server's chats, whichever server draws the sidebar. A row opens its native
session while the view stays in place at desktop width. On a phone the drawer
closes for the session, and reopening it shows Kontor again.

**Hide chat tabs.** **More → Settings → Hide chat tabs** is saved per device
and off by default. When on, Paseo's workspace page hides its tab row while a
chat is open and the Kontor sidebar view is shown; the row returns for a file or
terminal, and when the sidebar is collapsed or another view is chosen. This
works in the desktop and web app.

**Composer chips.** In **More → Settings → Composer chips**, drag a handle or
use the arrows to order Teams, Goal, Plan and Kontor on this device. A hidden
chip keeps its position. **Reset order** restores that sequence without
changing any switches. Paseo and other plugins manage their own chips.

**Plan** starts on. Open plan appears only in chats with linked plans.
Hiding it leaves the links and the Plan page available.

**Kontor.** In **More → Settings**, turn this on to open **Start or
switch** from the chat composer. It starts off on each device, including
upgrades. Off leaves the sidebar, **Open Kontor**, **Back to Kontor** and
**Start or switch Kontor session…** commands available. This setting is
independent of Teams and Subagents and needs declarative composer support.

**Goal.** In **More → Settings**, turn this on to show the Goal
shortcut in lead chats on this device. It starts off, including on upgrade.
Chat and ordinary lead work need no Goal with either setting. Hiding the
shortcut leaves existing Goals, review cards, notifications and managed
delivery requirements in place. Turn it back on to open the full Goal controls.

**Teams.** Turn this on in **More → Settings** to see Teams in lead
chats with eligible specialists. Viewing a closed, unarchived lead also shows
its team without restarting the session. The switch starts off on each device, including after
an upgrade. It works on mobile, desktop and web with Paseo’s declarative
composer API. Off stops Teams polling and restores Paseo’s Subagents button
without changing the separate Hide Subagents preference or the sessions.

In Teams, tap a role to see its status, model, route and effort. The vendor
icon, alias and available labels match the model picker. A missing catalog
entry falls back to the reported model ID. Missing effort appears as
**Effort unknown**. Only the focused seat requests a short **Last report**
excerpt from the latest settled turn. If no matching assistant message is
available, that section stays hidden. Tap again to collapse it, or use
**Open … chat** to read the full conversation.

For one session, tap the role and choose **Archive…**. For several, use the
archive icon next to Info. Hold a role to start with that session selected,
or hold a team title to select its closed sessions. **Select closed** applies
to one ticket or all teams in this lead, including teams outside the current
filter. Add idle, done or blocked sessions individually. Check the ticket,
numbered role and state before confirming. **Cancel** leaves sessions alone.
History and files stay on the host. There is no undo here.

**Hide Subagents chip.** In **More → Settings**, turn this on to hide the
Subagents button beside Teams on this device. It starts off. Turn it off
to reach Paseo’s archive and detach actions. The desktop app and web browsers
(including mobile browsers) need declarative composer pills and CSS `:has()`.
Desktop and browser hiding depends on Paseo’s private web markup. It hides
only the trigger, for up to 12 seconds per check, when the full foreground
roster consists of known team members.

On native mobile, Paseo 0.23.0 or later needs a daemon that answers the Kontor
mobile display probe. The switch starts off. Teams must be visible and
cover every foreground child, including **Other subagents**. Unknown
slots, pending permissions, provider helpers and failed checks keep
Subagents available or restore it. The daemon rechecks membership before
each renewal. A covered chat checks every five seconds independently
of the Teams list. Slow checks never overlap. While connected, a lost
renewal restores the original records within 15 seconds. Working badges
use the sidebar’s running indicator. Reduce Motion stops the size pulse
while the colors continue to change.

Only this mobile connection receives temporary background flags for those
foreground chats. The phone may cache them, skip automatic tabs and omit
those chats from fallback workspace activity until refreshed. This does
not change stored sessions, parent links, real background work or other
devices. Switch off before using native archive or detach.

**If the sidebar fails.** Kontor shows **Kontor’s sidebar stopped working** with
the error, where it happened and **Try again**, instead of Paseo’s “Sidebar view
failed to load”, which names no reason. Opening another session also draws the
sidebar again, and so does switching servers. If Paseo’s own message still
appears, the fault is outside the session list: in Paseo, or in the small part of
Kontor that picks the server.

**Switch servers.** With two or more servers configured in Paseo, tap
**All projects** or the current project at the top of Kontor, then tap a
name under **Servers**. The collapsed control shows the current server.
The same choices appear in **Switch project** on the screen and sidebar.
The chat composer stays on its own host. For a shortcut, tap **Server**
at the top of the sidebar and choose a name.

The screen and sidebar share the browsing choice across this app's Kontor
installations, so switching on one moves the other with it even when Paseo
renders them from different hosts. Switching leaves your customer and
project settings unchanged. To return, choose the original server again. A disconnected server
stays selected until you switch or it reconnects. Before your first choice,
the sidebar follows the focused session. An explicit choice, including a
return to the original server, keeps the sidebar on that server for this
app session. Explicit requests to open a local Kontor view return to
the installation that handles the request.

Install the same Kontor version on every server you use. The server you
choose is then shown by its own Kontor: New chat, New lead, archive,
rename, Favorites, projects and token totals work on that server, with its
own settings. Choosing it on the full screen opens its Kontor page. If you
choose it in the sidebar while another server's Kontor page is open, that
page names the chosen server and offers **Open** and **Back to** instead of
its own controls. **Open Kontor** and **Back to Kontor** open the chosen
server's page.

A server without Kontor, or with an older one, shows the usual session
list: state filters, search, newest activity first, and each session's
state, age and model. You can open its sessions, copy their IDs and read
their details. To start or change sessions there, install or update Kontor
on that server. Paseo’s own plugin header picker only lists servers that
provide the full screen.

Paseo draws one sidebar view per id for the whole app, from the first
server in its order that offers it. The chosen server's Kontor offers
`kontor/kontor-sidebar`, and the others withdraw it until they are chosen.
Older versions used the ids `kontor/kontor-servers` and `kontor/kontor`.
A current Kontor offers those older ids to find a saved choice of one and move
it to `kontor/kontor-sidebar`, then takes them back. They stay only after a
failed move or on an older Paseo that cannot move a choice, so Paseo's list
shows one **Kontor** entry, which opens this view.

**Projects on this host.** Open **All projects** above the sidebar filters,
or use **Kontor → Settings → Organization and projects**. Add an existing folder
by browsing the selected host or entering an absolute path or `~/` path.
Choose a name, icon and color. Optionally add a discovery folder. Opening
discovery or pressing **Scan now** suggests its immediate visible directories
(up to 250 from 4,096 entries). It skips symlinks, never reads file contents
and only adds folders you confirm. You can ignore suggestions and restore them.
Removing a shortcut leaves the folder and its Paseo records intact.

The host saves shortcuts and the selection with its organization settings.
The sidebar and Start or switch show sessions from the most specific saved
folder matching their working directory. For sessions outside all saved
folders, Kontor matches the project root of their Paseo workspace on this
host. This includes linked worktrees on another volume. A project name
alone never identifies a workspace. All projects restores the complete list.
Archive checks still use the full inventory. Project filters do not isolate credentials. Use separate Paseo
hosts for separate organizations and accounts. The server dropdown changes which sessions the sidebar and screen show.

With shortcuts saved, choose a project when starting from All projects.
A selected folder needs an existing, unambiguous workspace for New chat
or New lead. An adopted Adam desk uses its ADHOC workspace. An ordinary
project uses its root workspace, a general prompt and a verified available
model. An ESW project can use its ordinary root. Reserved workspaces, child
workspaces and worktrees remain unavailable. New chat stays visible while
Kontor checks the destination and loads models. Choose a model if the default is unavailable. Adding a shortcut
never provisions a workspace. New chat waits briefly for a verified session
to appear in the sidebar before offering manual open. For a separate desk
start with uncertain workspace creation, check the original request and
reconcile any late workspace with the operator before trying another start.

- **Complete inventory, with honest partial reads.** The screen walks every
  page of the selected host's native agent directory (200 rows per page) before
  it reports the inventory as current. If live updates are unavailable while
  the walk completes, the inventory is labelled partial rather than complete.
  The default scope is every non-archived session, including
  closed, idle, error, running and initializing sessions, unlabelled or ad-hoc
  work and both Kontor orchestration surfaces. Workspace or project membership
  is never an enrollment filter. **Archived**, one of the state tiles, lists
  archived sessions alone; archived (`archivedAt`) stays visually separate from the native `closed`
  state.
- **Live native truth.** Initializing, running, idle, error and closed come
  from the host. Attention is a separate signal with its reason (`finished`,
  `error`, `permission`) when the host supplies it. Error counts and red badges
  follow the current native `error` status. A retained error notice after the
  session starts, recovers or closes is shown as **Earlier error · now …**;
  it does not inflate Error or Attention. **More → Earlier errors** finds these
  sessions. Closed sessions with no `archivedAt` remain in the default inventory,
  including those in archived workspaces. Other unread attention signals keep
  their native meaning. A subscription streams
  native `agent_update` upserts and removals. If the initial observation
  bootstrap fails, the last inventory stays visible and the plugin retries the
  owned observation with bounded backoff. Cleanup cancels the retry and releases
  any owned subscription; a retry never creates a second observer.
- **Needs input.** The installed native priority is followed: a pending
  permission or `attentionReason: "permission"` wins over the raw lifecycle even
  when `requiresAttention` is false. The row gets an amber indicator and a
  **Needs input** label, and the attention filter includes it. The raw
  `running`/`idle`/`error`/`closed`/`initializing` status stays separate. The
  derived state clears when the host resolves or cancels the permission and is
  replaced by the fresh page walk after a reconnect; it is never carried over as
  a stale badge. The badge is only as current as the host snapshot: a host that
  omits both public fields cannot be distinguished from a resolved permission.
  No question subtype is inferred.
- **Background work.** Paseo 0.16 and later report how many background tasks
  (background shells, monitors and other tasks that outlive a turn) a session
  has. Paseo 0.17 adds a running split (and, from 0.17.1, heartbeats); it sends
  only the total when every task counts as running. The plugin carries that summary into the
  row note and its Details. It uses Paseo's own running test (`isAgentRunning`):
  a session with background work still **running** counts as **Running**, while
  reported work with nothing running (a heartbeat waiting for its next run, for
  example) keeps the native state and says **waiting**. The plugin keeps its
  own precedence: Needs input, then a native error, then Running, then
  Attention. Paseo raises only an unread error above Running. **More →
  Background tasks** lists every session with reported work, including ones
  that show Needs input or Error, and work still running also matches
  **Running**. Counts are live runtime state from the direct directory only. On
  a shared-catalog read, or a read in which no session carries a summary, the
  state count, the matching count and an empty list say unavailable rather
  than zero, in Sessions and in the switcher. A summary is read as
  strictly as Paseo validates it: a malformed one, or one the host stops
  reporting, shows as not reported and is never carried forward. The manifest
  requires Paseo `>=0.19.1`.
- **Working subagents.** The same line starts with how many subagents work now,
  such as `2 subagents · 1 background task`, with a turning spinner while a
  background task runs or a subagent works. Finished subagents are not
  mentioned, so only the spoken label and Details add the word working. Paseo's
  session record has no subagents, so that server's own Kontor asks its Paseo
  for them (`sessions.subagents`, counts only) and adds the child sessions that
  run now. It asks about running and idle sessions
  only: for a closed one Paseo would first load the whole history. It asks at
  once for a changed set of sessions and otherwise about every 5 seconds, while
  a live list is open in a foreground app. A session it gets no answer for
  shows no count, and Details says **Not reported**; an archived session never
  shows one, and the side panel's Archived list asks for none. The count changes no
  state, filter, order or action. Reduce Motion, or a list that is not live,
  stops or hides the spinner.
- **Reconnect reconciliation.** A dropped host marks the visible rows stale and
  stops claiming to be live. A new subscription snapshot triggers a fresh page
  walk before the directory is current again. Failed refreshes keep the last
  rows visible with the failure and a Retry action.
- **Returning to Kontor.** Opening a session closes the Kontor screen, but the
  plugin runtime lives as long as the host connection. The host's directory and
  its subscription live with it, so a return shows the live rows at once
  without reading a page. Updates and reconnects that arrive meanwhile still
  apply. A return walks every page again only when the directory is new,
  offline or no longer live, or when the archive scope differs. The
  subscription's bootstrap page is one row, since the walk reads every row. A
  workspace and project read under 30 s old is reused with its own read time.
  Plugin cleanup releases the subscriptions.
- **Light list pages.** A native session record also carries its whole provider
  options and resume data, which can reach megabytes, and a phone cannot react to
  touch while it decrypts them. Kontor therefore reads a server's list through
  that server's own `sessions.page` call, which returns only the fields a row
  shows. The call reads Paseo over a local connection that says it can show
  sessions without a project, as the app does; Paseo leaves them out for the
  plugin's own connection. Paseo still sends the live updates, and the whole list
  of a server whose Kontor is missing, older than the call or without such a
  connection. While a new list loads, its first page is shown as an incomplete
  read.
- **Metadata-first source reads.** One `sources.summaries` request on the
  existing 30-second source cadence returns the configured catalog, workstream
  registry, per-source status, revision, read and modification times, frontmatter
  metadata and diagnostics without Markdown content, a canonical graph or JSON
  records. The historical Jira projection stays complete, because Sessions reads
  captured epics at mount. Plan, Board and Graph demand the selected source and
  its explicitly linked plan associations; Mission Control, Portfolio, Search,
  Delivery, Decisions and AI teams & sessions demand their context sources progressively. Full
  reads keep at most three workers and are keyed by source ID, catalog policy,
  path and revision, so a changed revision, pin or replacement path is read
  again and an unchanged identity is reused. A returned read is accepted only
  when its own source ID, path, revision and catalog policy match the requested
  summary, and the current summary is still ready. The current summary's status,
  expected hash and catalog metadata take precedence: an unavailable or repinned
  summary is never hidden by an older cached exact read, and a late older
  revision never replaces the current one. A completed exact failure for the
  current policy remains visibly unavailable with its diagnostics; it is retried
  only after the next summaries refresh, never shown as **Reading…** and never
  replaced by older content. `sources.read` is unchanged. A source whose summary
  is present while its exact read is pending shows **Reading…**, distinctly from
  an unavailable source. Sessions demands no exact source read.
- **Compact rows.** Phone rows keep the human title, concise context, canonical
  state icon, model and last-update time; under **Archived**, the archive time
  (**archived 3d**). Actionable warnings stay visible. Routine retirement/availability explanations, exact
  model IDs and token reports remain in Details. The existing In tree action
  is a 40 px icon button; opening and archive controls keep
  their separate targets and exact-session behavior. Wide rows keep their layout
  and, like compact ones, add only one retirement line for a conflict or a
  needed review.
- **Token counts.** Wide-row input/output and separate cache-read counts use stable
  compact units across device locales: K = 1,000 and M = 1,000,000, with at most
  one decimal (300K, 1.2M). Rounding carries across unit boundaries. The arrows,
  ≥ lower-bound mark, missing values and provider-report scope stay the same.
  Details and spoken/help text retain exact localized values.
- **Search and filters.** Search matches every token against the full original
  session title, workspace name, project name/key, cwd and recognized
  structured labels (`epic`, `workstream`, PR and ticket identifiers). Native
  state and attention filter independently; attention includes **Needs input**
  permission waits. The advanced area shows an active-filter count and a clear
  action. On compact layouts the Filters button has a visible down/up chevron,
  an active-count badge and a 40 px height; Clear filters is a separate
  40 px control in the work line at the top of the list. The compact header has
  no summary row: one count row beside **Grouped view** says the matching
  count the Filters header says, followed only by what no visible control says
  (the context, search, Task, Group and sort).
- **Open the existing session.** Each row shows its native agent ID and opens
  by that ID through the host's navigation API. Duplicate titles never select
  by name. Missing sessions, hosts that refuse plugin navigation and host
  failures produce a recoverable message instead of opening a different
  conversation.
- **Return entry.** Opening a session uses the host's native workspace
  navigation. Paseo 0.11.4 uses `router.dismissTo` / `POP_TO` to reach the host
  workspace route, so the plugin screen is not kept underneath the session.
  Return with the optional **Kontor** composer pill (for a live agent with a
  workspace), the persistent plugin sidebar entry, the global **Open Kontor**
  Command Center item or, from an opened session's Command Center, **Back to
  Kontor**. The pill opens the same host's Kontor screen; both commands open the chosen server's.
  **Back to Kontor** does the same as **Open Kontor**; it is an agent-context
  command with the keywords back and return. The plugin SDK gives a command no
  key binding of its own. The
  Sessions tab retains the host's saved list settings when you return through
  Mission Control or Portfolio. A live agent with
  no workspace has no composer pill and keeps the sidebar and Command Center
  paths. The plugin does not add or control the native top-left Back button.
- **Back shortcut (web and desktop).** Settings › **Keyboard** offers **Off**
  (the default) or **Cmd+`**: Cmd with the key at the Backquote position, which
  types < on a Norwegian layout. It goes back one Kontor view, as the Back
  button does, and acts only while Kontor is the screen in front and has focus
  (or nothing has). It leaves the key alone while typing in a field, composing,
  holding the key, with a Kontor menu or dialog open, when the host or a menu
  already handled the key, and when there is no view to go back to. macOS can
  use the same keys for "Move focus to next window", so it may take them first.
  **Test shortcut** waits ten seconds for one key pressed with Cmd in Kontor and
  says what reached Kontor: the key and its reported position, Cmd alone, or
  nothing. It does not name a cause it cannot see. It leaves typing, repeats,
  input methods and keys without Cmd alone, stops when focus, a click or the
  window leaves Kontor, claims only the Back shortcut's own key so Back does not
  act during the test, and writes no setting. **Cancel test** stops it, and
  **Copy result** copies the result. The choice is a separate host settings
  document (`keyboard`, schema version 1), shared by every client of the host;
  the organization document is untouched. Native clients show that the shortcut
  is web and desktop only, since the plugin SDK has no keyboard contract and the
  web listener reads DOM key events.
- **Compact toolbar.** Compact layouts keep one slim host/live-or-stale row with
  **Search** and **Filters** (including the active count). The full host
  summary, search field, status chips and advanced options sit at the list top.
  Deliberate downward scrolling collapses the full controls; a short reverse
  scroll, or the explicit Search/Filters action, reveals them at the current
  list position. The collapsed controls are removed from layout rather than
  leaving a spacer. Focused search/filter controls and screen-reader mode pin
  the controls open; reduce motion skips the short reveal fade. Wide layouts
  keep the existing full header without an extra persistent row; stale/error
  truth remains visible in the slim row when collapsed.
- **Archived placement limit.** The **Archived** tile asks the host for
  archived agents. The host directory can omit an archived session when its
  workspace/project placement cannot be resolved. That is a host scope limit,
  not a client filter; the tile still keeps `archivedAt` distinct from native
  `closed` whenever the host returns the row.

The screen is a React Native plugin screen. It does not replace Paseo's native
sidebar, footer, tab strip, session room or composer, and it does not embed the
workshop HTML or depend on DOM, SVG, WebView or canvas imports.

### Model lists follow each harness

Every Kontor surface that shows a model list (the composer's model sheet, New
chat, New lead and session operations) reads it through one server rule,
`readProviderCatalog`, instead of Paseo's snapshot as-is:

- **The harness's own list.** Codex is re-read through the daemon's provider
  refresh before the list is served, so a daemon that has been up for days never
  offers yesterday's Codex models. A host that cannot confirm that read offers no
  Codex models rather than a stale list. Claude's list is Claude's own.
- **The OpenCode configuration.** OpenCode's route keeps only the models its own
  configuration opens for the desk's working directory: `enabled_providers`/
  `disabled_providers`, then `provider.<id>.whitelist`/`blacklist`, loaded from
  the system and user directories, `OPENCODE_CONFIG`, the project walk and
  `OPENCODE_CONFIG_CONTENT` in OpenCode's order. A configuration that cannot be
  read withholds the route; it never falls back to the whole catalogue. An
  explicitly named source (`OPENCODE_CONFIG` or `OPENCODE_CONFIG_DIR`) that is
  missing, malformed or of the wrong shape withholds the route too — a deliberate
  fail-closed divergence from OpenCode's lenient missing-extra-file behaviour.
- **Vendor exclusivity.** OpenAI's models are offered only through the Codex
  harness and Anthropic's only through the Claude harness, decided from the
  model's own id. No other vendor is exclusive: DeepSeek and GLM appear on their
  own harnesses and on OpenCode, each route kept separate and each filtered by
  its own rules.

OpenCode 2.2.5 no longer filters its own `models`/`provider.list` output and
treats the provider whitelist/blacklist as legacy settings, and Paseo's snapshot
has no TTL; Kontor applies the rule at its own boundary and reports a withheld
route in the form's notes and where its rows would be.

### Start or switch and Recent

**New chat** on the Adam desk opens an ad hoc AI lead architect (LSA).
Start with a question or describe an outcome. The same conversation can
lead to a ticket through the project's normal handoff. The
[adoption examples](../../_docs/operations/2026-12-16-21-29-runbook-adopt-kontor.md) show when to use advice,
when to involve delivery roles and which decisions stay with you.
**New lead** offers explicit setup, including a lead for a Jira issue.
For an ordinary project shortcut, see the [workspace rules](#sessions-navigator).

- **One sheet.** **Start or switch** in the Kontor context row (an icon button
  on compact layouts), the global Command Center item **Start or switch
  Kontor session…** and the chat's composer pill open one switcher: **Start or
  switch session** for **This host**. When creation is enabled, **+ New chat**
  starts a conversation and the arrow beside it opens **New lead** for custom setup.
  Both controls wait for the host to confirm the current options. If the host
  times out or gives no answer within 20 seconds, Kontor retries that read once
  for the same selection. If it still fails, use **Refresh project** or, when
  no folder is selected, **Refresh options**. This never repeats a request to
  create a session.
- **States filter in place.** The strip under the heading has **Last visited**,
  **Last activity**, **Running**, **Questions** and **Errors**, each an icon over
  its count, then **More** and **Kontor** (Building2). Hold or hover a state for
  what it counts. Counts follow this host's non-archived sessions and the search;
  partial, stale or unavailable reads show updating or unknown counts. **More**
  lists every state with its count, Archived after Favorites. **Archived** is a
  single choice like the others: it lists archived sessions alone, newest
  archived first, and every other state leaves them out. The host's archive is
  read only while Archived is chosen; the list says it is reading, or that the
  read failed with **Retry**, never that there are none. Provider blocked needs exact refusal evidence, so unchecked
  errors are never counted blocked or reported as a verified zero; the switcher
  never probes providers and opens that state in Kontor, which reads the
  evidence. Choosing any other state filters the list here; search narrows it.
  The chosen state's name stands under the state tiles, above the search. The
  sidebar's header shows the project and New chat, not the open session's name.
  **Last visited** keeps its own order: the first 8 visits, or at most 20 of
  its matches with a search, never sessions this device has not opened.
  **Last activity**
  orders by the newest prompt or running turn start and never by metadata
  updates, attention or Mark as unread. Other states show at most 20 matches.
  The footer reads **N of M**; **Clear recent** appears on **Last visited**.
- **Return to Mission Control.** **Kontor** in the sidebar, composer popover or
  switcher opens **Mission Control** for all projects, as do **Open Kontor** and
  **Back to Kontor**. Legacy **Overview** links still open Mission Control. **Filter → Open in Sessions** carries the saved project,
  state and search into Sessions. The list follows the project's current folders
  and linked workspaces. A missing shortcut or a host mismatch leaves the list
  unavailable. **All sessions** clears the folder scope without replacing the
  host-wide filters. Before its read, **Archived**
  shows the host total. Opening Filter reads the difference
  between two first-page totals, with and without archived sessions. It shows
  **…** while reading and **—** if unavailable, for a search not yet applied to
  the archive and for a chosen project, whose archived sessions the host does not total.
- **Grouped view.** Sessions show as one plain list. One **Grouped view** toggle
  (ListTree) beside the search shows Kontor's own organization tree with its
  groups opened; a second press returns to the plain list. It uses the saved
  Sessions layout in every state. In **Last visited** and **Last activity** each
  group keeps that state's own order; the groups themselves stay in place.
- **Session rows.** Each row has 4 px above and below its content. A line in the
  groups' separator style stands between it and the next session; a top-level
  group draws its own line, so the last session above it has none.
- **All filters.** **Filter** opens every state and **Open in Sessions**
  in a popover over the list, which does not move. A choice,
  Escape or a press outside closes it. **Filter** and **Kontor** look the same
  open, closed and pressed.
- **Rows.** The open session has a 2px primary bar over its left edge, a fill and
  a semibold title. The bar takes no room, so marking a row never moves its
  content. Rows have square corners. The leading state icon is part of the row: a
  press anywhere opens the session, holding the row starts selection, and the mouse
  shows the state and times as help. Each session is one dense row: state on the left, title and opened
  age, then origin (role, scope, desk, workspace, metadata age), then the
  model's vendor mark, alias and effort with qualified usage. Exact-thread
  Codex CLI 0.160.0 or newer 0.x snapshots read **reported ↓ … ↑ …**; Details
  identifies them as provider cumulative values, with historical completeness
  and child-thread inclusion unverified. Other or unqualified sources read
  ↓ — ↑ —; a latest
  turn report is never shown as a total. Tapping a row opens the session by native ID through
  the same path as Sessions; the session the switcher was opened from is marked.
  The trailing **…** opens the row's actions: **Add to favorites** or **Remove
  from favorites**, **Copy exact session ID** (reported copied only after the
  clipboard accepted it) and **Archive**, which uses the same exact-ID archive
  preflight and action as Sessions. Pending and refusal/result feedback stays in
  the switcher; uncertain outcomes stay visible for review in Sessions and are
  never called success. Opening the switcher adds no archive or inventory read.
- **Swipe to archive and child sessions.** On a phone, in the sheet, the
  composer popover and the sidebar, a deliberate right-to-left swipe on a row
  runs the same **Archive** as its menu. A short, rightward, vertical or
  cancelled drag does nothing, and the swipe rests while selecting. A session
  with no active children archives as before. When the host's exact preview
  finds active children, nothing is sent and a confirmation lists them, nested
  ones included, naming running ones. Both choices show as soon as it opens.
  While the children are being read, after a failed read and while the host
  is offline, Archive children too stays disabled and neither choice sends
  anything.
  - **Archive children too** re-reads that exact branch in one host review. Any
    change to its sessions, identities or child sets refuses with nothing
    archived and shows the new list for a fresh choice. If that re-read fails,
    or the host goes offline before it answers, nothing is archived and both
    choices stay disabled until the session is archived again; closing the
    confirmation first also archives nothing. Otherwise the existing batch
    archives it children first, with its receipts. Archive stops active work,
    so running children are stopped.
  - **Keep children alive** stays visible and unavailable. Paseo 0.17.4 and
    0.18.0 archive a parent's children in a cascade read after the parent stops,
    so a child started after the review could still be archived. No
    detach-first route is offered.
  - **Cancel** or Escape changes nothing.
- **Vendor-native usage boundary.** Both Sessions and Start or switch use the
  same read-only usage RPC. It joins public Paseo persistence native handles or
  thread IDs to an exact Codex `session_meta.id` in the host's explicit
  `CODEX_HOME` or default Codex store. It does not search account/profile homes,
  infer identity from titles, sum cumulative snapshots, start/resume providers,
  or read credential files. Forked/inherited cumulative values, reset, ambiguous,
  unsupported, missing and incomplete sources stay unknown. Exact child response
  records may independently supply **Recorded child response usage**, excluding
  parent history; completeness and billing remain unverified. Reads are bounded
  and on demand; numeric counters, exact identity, offsets and hashed response
  IDs are cached privately without transcript text. Budget-limited scans continue;
  a partial final record waits for append or a usage revision. Claude and other
  native providers have no qualified session-usage importer here. This adds no
  account-quota or historical billing claim.

#### Fork and inherited cumulative qualification

For the supported Codex CLI 0.160.0 or newer 0.x format, a recoverable numeric
parent snapshot is insufficient to qualify a lifetime total. The
[versioned provider protocol](https://github.com/openai/codex/blob/rust-v0.160.0/codex-rs/protocol/src/protocol.rs)
distinguishes these fields and scopes:

| Source | What it establishes | What it does not establish |
| --- | --- | --- |
| `history_base` thread, byte offset and exclusive ordinal | Physical inherited history prefix | An authoritative inherited token baseline |
| `forked_from_id` and `forked_from_ordinal_exclusive` | Logical fork boundary, retained independently of the physical base after revert | Equality with the current physical prefix or its counters |
| `event_msg` / `token_count` cumulative snapshot | Legacy accumulated report | Complete response accounting; these events can be estimated or replayed |
| `token_usage_record.usage` with exact thread/session and unique response ID | Best-effort recorded response usage | Complete lifetime usage or billing |

The session metadata has no explicit inherited-token baseline contract. Parent
references can still recover a numeric candidate baseline; absence of a scalar
field does not prove reconstruction impossible. However, subtracting that
candidate from legacy snapshots may disagree with uniquely identified child response records.
The importer therefore preserves unknown cumulative values and returns a
specific inherited-counter-contract refusal. It never chooses the larger
counter, sums cumulative snapshots, or substitutes the child metric as a total.

Lifting this boundary requires a version-pinned counter-family and inheritance
rule covering fork, revert, resume, reset and replay, plus bounded source/identity
and coverage evidence for the inherited prefix and child records. The offline
`fork cumulative qualification boundary` tests include a readable parent
baseline, disagreeing counter families, a different physical base after revert,
and inherited legacy reports without child response records. Public examples
use synthetic data; session-specific readback evidence stays outside the tree.

- **Recently viewed (supported scope).** A user opening a session
  through Kontor's native navigation records that exact session ID and time.
  While Kontor's sidebar view is shown, the session in the focused pane is
  recorded the same way when the view mounts and whenever that session changes,
  whatever opened it: the parent pill above the composer, a child from the
  subagents chip or a session tab. Nothing is recorded while another sidebar
  view is selected or the sidebar is collapsed, and on the compact layout a
  subagent opens as a sheet over its parent, so the parent stays the shown session.
  Most recent visits come first, one row per session; A → B → A shows A, B.
  The saved sequence determines order even when wall times tie or the clock moves
  backwards. Recorded times are used only for age and retention; Clear empties
  the sequence without filtering later visits against its wall time.
  Prompts, worker activity, creation/change times, **← Kontor** and **Back to
  Kontor** never add or reorder visits. Storage is scoped by the surface's
  `host.id` and the local app/browser storage profile (iOS settings or web local
  storage, key `kontor.recent@2 ` followed by the JSON host tuple; no titles).
  This is local user storage, not a detected signed-in identity; **Working as**
  is an assignment filter and never determines ownership of visits. People
  sharing one app/browser profile share its history.
  It keeps the last 500 distinct sessions visited, with no age limit; visits an
  older build trimmed are not recoverable. Archived and absent sessions are
  hidden while their visits are kept, including during partial/offline reads. **Clear recent on this device** clears the
  selected host only. Without a device store it lasts until Paseo restarts;
  an unreadable new record stays untouched until Clear; the sheet says which.
  Source and install evidence: [Unreleased release note](../../CHANGELOG.md#unreleased).
- **Recent in Sessions.** **Recent** is the first state filter and where a view
  first read in an app session, and **Reset view**, land, even when Recent is
  empty or was just cleared: the empty list says so and offers **Show Current**
  and **Show All**, never falling back on its own. A state chosen in the app
  session is kept. Recent lists every kept visit that search, scope and
  filters leave, in open order; with **Grouped view** on, in open order inside
  each group. An explicit sort reorders it and
  the applied filters add "not open order". Below the list Recent states what
  it keeps, how many are shown, hidden by search, scope or filters, or not found
  in this host's current list, and where it is remembered.
- **Saved entries.** The old `kontor.recent@1` value mixed opens and returns
  without recording their source or host. Its bytes are preserved, including
  on Clear. Sessions lists its IDs under Recent, after the kept visits, as
  **Saved entries · visit time and host unknown**, in stored order: an entry in
  this host's list opens like any row and records a real visit; the others are
  named as not found in this host's current list. Saved entries are never
  counted, timed or ordered as visits. No earlier opening times can be
  recovered from this record.
- **DEFERRED FUTURE WORK — native Paseo session views (Igor, 2026-10-23).**
  Openings through the native sidebar or other Paseo screens are recorded only as
  the focused-pane session while Kontor's sidebar view is shown (above); otherwise
  they are outside the supported scope. This enhancement is not completed and is
  not a release prerequisite for the delivered personal Recently viewed list.
  As of 2026-10-23, the Paseo 0.12.0 plugin contract and the
  [public plugin reference](https://paseo.sh/docs/plugins/reference#screens-and-sidebar-items)
  expose navigation commands and snapshots by supplied ID, without a global
  session-view notification. A returned `openAgent(...): void` call confirms
  navigation acceptance, not that a session was actually brought into view.
  This is a current interface limit, not a permanent API-absence claim.

  Future delivery needs a public Paseo app session-view event/API usable while
  Kontor is not mounted. It must report actual views with exact host/session
  IDs and truthful viewer/device scope, and define repeat opens, background
  updates and failed navigation without treating activity as a view. It then
  needs a reviewed compatible desktop/mobile Paseo release, a capability-gated
  Kontor consumer, and native-device proof of those semantics on desktop and
  mobile.
- **Optional future work — shared phone/desktop history.** Synchronizing
  Kontor-initiated visits across devices is a separate optional feature, not
  part of this delivery. It needs an explicit user requirement, supported
  viewer identity, and a storage/synchronization design covering host/user
  isolation, duplicates, deterministic order, offline/reconnect behavior,
  privacy and cross-device acceptance. A Paseo change is not automatically
  required to synchronize visits initiated through Kontor. Native views from
  outside Kontor still need the separate view-event capability above.
- **New chat.** Start one ad hoc LSA in the Adam desk and open its verified
  session. It uses the saved New lead provider, model, effort and model
  settings, or the Codex catalog default if none was saved. The provider
  supplies the mode. A fresh Adam chat receives the role, desk, project,
  workspace, checkout and requested model settings at creation. The open
  hook adds the native session ID where supported. Other providers keep
  the bootstrap path. Greetings and brainstorming can proceed directly.
  Requested work, evidence and handoffs still require the applicable checks.
- **Fallback for this chat.** An unavailable default can use the first
  eligible model on the same account and mode in the activated LSA chain.
  The configured operator source must belong to this state root. Its
  project ID must match the Adam desk, or the operator must explicitly
  choose the unscoped profile for this chat. The activated roster must
  identify one ad hoc LSA and the policy must bind that exact revision.
  The host rechecks settings, placement, route health and selection before
  dispatch. A notice names the actual fallback and why it was used.
  Missing evidence, incompatible settings or another account require a
  choice in the picker. No preference changes. An uncertain creation offers
  **Check** and never submits a replacement.
- **Change title** in a session's menu edits that exact session's title in
  place, on its own host, with the current title prefilled. Case and Unicode
  stay as typed; blank and multi-line titles are refused. A title that moved
  while the editor was open is shown, never overwritten, and a duplicate save
  is answered from the verified readback instead of being sent twice. Only
  the name changes. For titles with two bullet separators, the first two
  fields appear above the editor as read-only text. Only the topic is
  editable. Plain titles cannot assign system identifiers. Manual and
  automatic writes are serialized per session on the
  server and each revalidates inside that queue, so an automatic write that
  lands second stands down instead of overwriting the manual title.
  Archived sessions keep their recorded title.
- **Take over** changes providers in the same session, including after a
  quota error. Kontor checks the paired host when you open the picker and
  again before sending. Choose another provider and its operating mode.
  Your Paseo session, title and history stay in place. The switch
  starts a turn, so it then asks for your own message and sends it as the
  first turn on the new model; Kontor never drafts that message. Listed
  model settings cannot carry into a switch and are refused explicitly
  rather than dropped. A running turn, a pending permission request, active
  background work, or a session that moved since the picker opened refuses
  without sending; a queued switch is reported as queued and an unconfirmed
  one as uncertain — never as switched. The host rejects same-provider
  direct switches, so same-vendor model changes stay with the session's own
  controls and are never claimed through this path. **Replace session…** is
  the separate, explicit replacement path: its picker states the archive
  consequence and confirms before any effect, with no silent fallback
  between the two.
- **Lead chats.** A lead starts free-form. Explore ideas, discuss alternatives
  and request lead work of any size within existing authority. A Goal and Jira
  key are optional. A longer discussion, a plan or a missing Goal section
  does not trigger a request to set one. Add a Goal later when useful or
  when a delivery workflow requires it. Existing ownership, permissions,
  pauses, stops, limits and review requirements still apply.
- **Goal body word limit.** In a Kontor lead chat, this setting applies to
  **What must be true at the end?** The default is 10,000 words. Spaces, tabs
  and line breaks separate words. The short name still allows 48 characters.
  To change the limit, copy the [example](../../config/examples/orchestration/goals.yml)
  to the registered project's `config/orchestration/goals.yml`, set
  `goal_body_word_limit` to a positive whole number and reopen the goal editor.
  This is the only setting the file accepts. Fleet rechecks the limit on
  save and approval. Existing goals stay readable. Paragraphs are preserved
  and the body must fit in 512 KiB of UTF-8 text.
  Run `kontor-fleet goal limits` to check the setting. Use
  `kontor-fleet goal propose --result -` to read a long result from standard
  input. Run limits are unchanged.
- **Questions.** Type an answer on the question card and tap **Send reply**.
  The lead can include a short recommended answer and reason with
  `goal say --needs "Which device first?" --recommend "Test the phone first because the problem only occurs there."`
  **Use suggestion** fills an editable draft. Only **Send reply** sends it
  to the original lead, queuing it if the lead is busy. Delivery clears
  only that version of the question. If delivery is uncertain, **Open chat**
  to check the message and queue first. **Already replied** in Goal details
  clears that question without sending a message. Replies grant no permissions.
  Proposals, limits, completion decisions and dependencies keep their own controls.
  When a reply is
  unrelated or unclear, the lead asks again with `goal say --needs`.
  When a question and a pending check appear together, answering the
  question leaves the check active. A verified check never answers the question.
- **Automatic topics.** New chat and fresh ad hoc leads with a blank topic
  start as `LSA • ADHOC • NEW CONVERSATION <short ID>`. Once a useful topic
  emerges, the session's own model names the conversation in three to six
  uppercase words. Naming does not require a Jira search. Attach a confirmed
  ticket this chat owns or a key the person explicitly requests. Search
  before creating a ticket. Rename again only when the person changes the
  main topic. On Adam the model may also improve a typed
  opening topic when a shorter name conveys the intent more clearly. There is
  no separate model job. With no usable proposal or missing tool support the
  original title stays. Kontor applies a proposal during the tool call so the
  topic is visible while the reply is still in progress. It validates the
  topic, rechecks the same interactive LSA session with no `epic`, `ticket` or
  `task` label and its workspace and checkout, serializes the write with
  manual renames, then sends the name and label together and confirms by exact
  title and label readback. A visible Jira key stays when the title changes; a
  title that differs from `title.auto` only in the Jira key is not an operator
  rename.
  Each confirmed rename atomically replaces the confirmation receipt bound to
  the exact creation, so creation reconciliation and takeover read the latest
  confirmed title. A failed or unconfirmed write leaves the previous title and
  receipt unchanged. A later manual title can be renamed again through the
  tool. Paseo has no atomic conditional rename, so an edit between the final
  read and the update can still race the write. Jira and handoff starts keep
  their existing names.
- **A separate topic.** Discuss side topics in the lead chat. Size alone
  never forces a split. Keep prerequisites with their original work.
  An unrelated delivery needs its own authority. Route an authorized small
  side ticket to a builder and QA on the tickets desk with `--side-work`
  to preserve the chat's key. When distinct unowned work needs another lead,
  use `offer_new_lsa` once with a
  proposed topic, an optional key and a short handoff covering decisions,
  constraints, open questions and next step; no secrets. If the ticket belongs
  to an epic, pass the epic's key. Every completed turn may show the card,
  including a turn started by an agent notice or a turn with a long timeline;
  the card offers **Open now** and **Keep it here** while the chat keeps
  working. Without an answer Kontor opens a new lead after the
  **Separate-work time** (default 10 minutes), at once after the person told the
  chat to work on its own (also in a turn an agent started), or sends the
  summary to an existing open lead for that key. **Bring back here** sends
  the new lead's last answer to the source chat as an Automatic Kontor notice
  that names the new chat and says it is information, not a new goal, task or
  approval; the source keeps its goal, name and Jira key, and the notice does
  not count as a person's message for the automatic-open brake. It archives
  the new lead only after the send is confirmed. Before sending it writes a
  temporary pending flag in the local offer result, never a copy of the answer
  or its text; an arbitrary send exception is treated as uncertain delivery.
  Bring back here never resends while delivery is uncertain: only the next
  Bring back here click checks the source's canonical timeline for the offer's
  fixed message id, including after a restart. While that message is not visible, or the history cannot be read
  consistently, both chats stay open, the card keeps its Open chat and Bring
  back here actions, and it explains that delivery is unconfirmed. Once the
  same message id is visible, Kontor reconciles it and archives the new lead
  without resending. An empty clean timeline does not prove a refusal, and
  there is no automatic polling or resend: if the message never appears (for
  example after a crash between writing the flag and sending), the safe
  unresolved-delivery limit is to leave both chats open for a person to
  resolve. The pending flag is removed when delivery is confirmed; while it is
  present recovery stays on this version or newer, because older strict result
  readers cannot read the pending result. The new lead's answer is selected
  only from a complete canonical tail (no error, gap, reset, stale cursor or
  newer entries); otherwise nothing is sent or archived and a later click can
  retry after a consistent read. The ticket stays. Repeated clicks and restarts use one fixed creation id, so a click and the timer
  never open two leads. Existing work follows the canonical lead and handoff
  rules. Keep secrets out of titles and summaries.
- **New lead (bounded create).** Available by default when
  `$PASEO_HOME/plugin-config/kontor/create.json`
  (default `~/.paseo/plugin-config/kontor/create.json`) is absent on the host
  computer. The operator can write exactly `{"create":"off"}` to disable it
  or `{"create":"on"}` to enable it explicitly. Any other content or an
  unreadable path (including a dangling symlink in any component) keeps it off.
  The sheet says why. The file is read on every request and never written by
  the plugin.
  When the opening workspace or project has no desk, New lead loads the
  models for the first listed desk shown in the form. An explicit choice
  of desk never falls back to another desk.
  Submitting **New lead** creates one Adam lead in the desk's lead
  workspace. Ad hoc is LSA-only and lands in `ADHOC`; From Jira ticket puts an
  `LSA` or `TPM` in `LSA` or `TPM`. A missing lead workspace is created on the
  desk and read back before the session is dispatched. The title is
  `<ROLE> • <KEY|ADHOC> • <topic>`; a topic has 3 to 48 characters after NFC
  normalization and never contains `•`, `·` or a control character. A From
  Jira topic comes from the issue summary, cut to the title budget. Labels are
  `role`, `epic` or `ticket` for a bound lead, `title.auto`, a versioned
  `persona` and `create.request`; never a `kontor.*` or orchestration label.
  `DESK • ADAM` offers epics only, `DESK • TICKETS` offers non-epic issues with
  no active parent epic (an issue under one is refused, naming the epic), and
  `DESK • PR REVIEW` offers ad hoc only, keeping the existing PR desk creation
  path. The server re-reads the issue at create time; a mismatched desk and
  issue type, a Done or unknown issue, or an unavailable Jira refuses without
  creating anything. The form uses the same model defaults as New chat and
  marks dangerous modes.
  The provider catalog is read from the selected desk's working directory.
  Pickers show only enabled, ready providers and their selectable models.
  Loading, unknown, unavailable and failed reads have separate messages and a
  **Refresh choices** action. An empty catalog blocks creation. A saved or
  selected choice that disappears stays invalid until the operator chooses
  again; refresh never silently substitutes it. Submit revalidates workspace,
  catalog and duplicate title before recording intent. A named source session's
  last assistant message is read as its handoff summary and is refused when
  absent; it is given to the new lead before its first task.
- **Truthful outcome.** The request is recorded on the host, under
  `$PASEO_HOME/plugin-state/kontor/session-create-v1/`, before one idempotent
  native create. Success is claimed only from an exact readback: **Created and
  verified**, or **Created with differences** naming each one, including the
  chosen workspace's working directory. A failed or
  unanswered dispatch (120 s) is **Outcome unknown** with **Check**, which reads
  the host by the request label and never dispatches again. No matching session
  leaves the outcome unknown because a delayed creation may still complete.
  An unknown outcome stays blocked until a correlated readback confirms it;
  otherwise the operator must reconcile it on the host. An unsettled or
  unreadable record blocks the next create until it is settled. **Created and
  verified** and **Created with differences** show the exact returned native
  session ID and an explicit **Open session** button. Only **New chat**
  opens a matching verified result automatically. Open uses supported app navigation
  without waiting for the full session directory; differences stay visible. If
  opening fails, the created ID stays visible with **Open session** to retry;
  retrying Open never creates another session. Closing the form or changing
  hosts invalidates old Open actions and late replies; it cannot cancel an
  already dispatched create. Recently viewed is recorded by the existing
  device-local helper only after a successful Open of that exact
  host and session ID. The SDK does not acknowledge that a native conversation
  finished rendering. When the app lacks plugin navigation, use Sessions to
  find the displayed ID. Nothing is
  created while the host is offline.
- **Personas, Jira duty and the wall protocol.** The
  [selected prompts](../../_docs/CONFIGURATION.md#session-prompts-packssession-promptsyml)
  define seven variants. The LSA can start a private project chat, a desk
  chat, ad hoc work, a ticket or an epic. The TPM has ticket and epic
  variants. Each has its own template hash. Ticket instructions apply only
  to tickets. Desk leads reconcile prior effects, preserve the approved scope
  and budget across handoffs and change strategy when a finding repeats.
  Reuse recorded answers and ask once for a remaining reserved choice.
  A private project chat has no delivery mandate. For desk work, each
  session the lead creates may carry the orchestration label
  its owning workflow prescribes, while reserving `kontor.*` labels and the
  lead's own labels and title. The LSA and TPM prompts carry different release
  rules (ASMA-9626). Every delivery LSA prompt (desk chat, ad hoc, ticket and epic, and
  the governed LSA) carries operator-requested delivery. Implementation goes to
  the Kontor AI team by default, with a builder making the change and an
  independent tester checking it. The lead designs, gives the orders, checks
  the results and reports. The LSA implements personally
  only when the operator asks in that session, for a very small change without
  program logic, for merging, release or installation that the owner has
  approved, or when the Kontor AI team cannot start and the work is urgent, and says
  which reason applies. A plan or a question is not a go-ahead. On Paseo-direct
  work, send a correction to the same worker with `fleet dispatch` and a new
  goal ID; a chat message is only for a hint while the job is open. On a
  Kontor-governed epic, a correction goes through the TPM and the gates. The
  operator approves a Direct goal once on its Kontor card. The approved goal
  governs that delivery. A chat message never approves a Goal or authorizes
  delegated intake. A validated assignment needs no repeat approval. A blocked lead proposes the smallest
  useful change with `kontor-fleet goal propose --why` and the changed
  fields. Until accepted, the current result, limits and permissions apply.
  Check merge and release separately. Governed work keeps its workflow record.
  Required reviews, merge checks, isolated worktrees and target authorization
  still apply. The LSA installs only the approved artifact on the named target
  through an existing supported release operation after verifying the
  artifact digest, target, required checks, runtime permission and rollback,
  verifies the result, reconciles an uncertain outcome before any retry, never
  touches Git hooks, the shared push guard or scheduler state and never
  restores packages under a release grant. Without such a request its tool
  profile stays read-only on tracker and runtime state. TPM leads
  coordinate authorized releases through the assigned delivery SWE, lead status
  gives no installation authority, the tool profile keeps tracker and runtime
  access read-only unless the owning workflow grants a specific write and
  prohibits package, hook and scheduler writes, an existing authorized release
  operation must support the requested action, approval must be independently
  verified, missing authority is logged and never assumed, and PR desk work
  including fixes remains read-only for installation. Each desk lead learns
  that no release grant authorizes scheduler changes, that a stopped release
  records the failed step, evidence, owner, lift condition and review date and
  resumes only the affected step, and that policy instructions grant no runtime
  permission. Lead role cards keep tracker writes conditional on
  owning-workflow authorization and leave separately governed scheduler duties
  with their owning workflow outside any release grant. For each blocked
  attempt each desk lead carries the actionable refusal record
  (issue, revision or digest, intended target, step, reason, observed effects,
  evidence reference, owner, lift condition and review date) through the
  existing hold and gap process, with secrets redacted; a seat with no tracker
  write passes the redacted record to the owning authorized writer and claims
  persistence only after readback, and an unpersisted record is reported as
  unsaved. This is prompt policy only; it enables no
  installation permission or runtime guard. For New session the persona
  goes in the system prompt for Claude and Codex. For every other provider it is sent as one
  labelled bootstrap prompt with no task; its `persona` label carries
  `+bootstrap`. A supported takeover successor is built from the same
  verified persona label, title and workspace. No stored transcript or
  creation record is rewritten. Which prompt it receives depends on the
  session's `persona.revision` label:
  - **Pinned.** Every session this plugin starts carries its full revision
    in `persona.revision`. The project retains that revision's full text, and
    takeover reissues it exactly, including its handoff and bootstrap
    messages, whatever revision is active now. A pin naming a retired
    compiled-in default that this project does not retain (the ASMA-9561
    default after ASMA-9626) is recognised only with the exact template hash
    that default issued for the label's kind, and takeover reissues it as the
    running plugin's compiled-in default. An unknown, foreign, empty or
    malformed pin, or one that does not match the persona label, refuses with
    no effects.
  - **Legacy hash-only.** A session without the label was started by an
    earlier plugin. Only the hashes of the compiled 664a5e72, 068d3869,
    ASMA-9552, ASMA-9520 and pre-ASMA-9520 revisions are kept, never their
    text. Takeover reissues a recognized hash as the running plugin's
    compiled-in default, including its messages, never as the project's
    active revision. An unknown or mismatched hash refuses.

  **Existing-session rollout and protected scope.** Active sessions keep their
  stored prompt until a supported successor. For a verified New-session lead,
  including one promoted in place to an epic, supported takeover reconciles
  only the current valid operator display title and the session's current
  readable provider, model, mode and effort route. The immutable verified
  creation record still pins workspace, checkout, parent/supervisor, record
  identity and creation labels. Protected labels are `role`, `epic`, `task`,
  `ticket`, `title.auto`, `persona`, `create.request`, `orchestration`,
  `workflow`, `paseo.parent-agent-id`, `supervisor`, `write.scope` and every
  `kontor.*`; presence and value are checked in both directions at creation
  readback, apply preflight and successor readback. A session whose host
  snapshot reports `background: true` — including verified bound or promoted
  leads — is refused at creation readback, source reconciliation and every
  successor readback before canonical transfer or task release; an absent or
  false optional flag is foreground. Unexpected protected
  labels or protected top-level creation fields fail closed before any task
  effect. Harmless host metadata (for example repeated takeover routing or
  parent-server keys) is tolerated only as unprotected extra metadata and is
  never carried as authority; a verified successor carries only the trusted
  protected provenance from its creation record. `title.auto` and `role` must
  agree, and a display title never grants another role or scope. The observed
  title and route are pinned into the review and revalidated before any
  effect, so a later change refuses with no side effects. The operator's
  chosen display title is kept exactly on the native successor and review,
  but it is untrusted data: reissued system instructions use only the
  verified automatic title (`title.auto` or validated historical structured
  title), and the bootstrap prompt never interpolates the live display title.
  Confirmed opening-topic and auto-topic receipts remain bound to the exact
  creation and latest accepted title; an unrecorded `epic`, `ticket` or `task`, a
  non-LSA role or a newly backgrounded chat/lead is refused with no canonical
  interference. Takeover for a session without creation provenance keeps its
  existing guards unchanged.

  **Verified previous and historical revisions.** Twenty-one observed older
  labels are recognized with exact provenance: the eight ASMA-9520 labels for
  `lsa-chat@1c0e8f6e6ee6`, `lsa-adhoc@6897453290bd`,
  `lsa-bound@a7fb22855cd9` and `tpm-bound@c7fe2396c1ac` (each supported and
  `+bootstrap`), the eight pre-ASMA-9520 labels for
  `lsa-chat@6eec3c52d7f6`, `lsa-adhoc@af322735f939`,
  `lsa-bound@221f330876c5` and `tpm-bound@f2dd71d1af35` (each supported and
  `+bootstrap`), plus these five historical `lsa-ad-hoc` labels derived from
  the git trees at their commits:
  - `kontor-lsa-adhoc@0b42ad887dd2` and
    `kontor-lsa-adhoc+bootstrap@0b42ad887dd2` from commit
    `bf560440370457ef508e609554300eb8e4025afd` (ASMA-8703): issue accepted
    only in the `ADHOC` workspace, role-v2 10-field creation request with
    optional `featureValues`, `sourceSummary` and `bootstrapPrompt`, and old
    9-key verification outcome.
  - `kontor-lsa-adhoc@79da7ff9c079` and
    `kontor-lsa-adhoc+bootstrap@79da7ff9c079` from commit
    `bc9425200b442da4db6502604d61017bd468ab84` (ASMA-8636): issue accepted
    only in the `ADHOC` workspace, role-v1 10-field creation request and old
    9-key verification outcome.
  - `kontor-lsa-adhoc@c9784085c889` from commit
    `14974094aeb1e9e8a7eee8ec0ac2e704b0049461` (ASMA-8541): supported label
    only (never `+bootstrap`), historical `ADAM` workspace on the same Adam
    desk, adam-v1 11-key creation request (with matching `topic`) and old
    9-key verification outcome. The old host always issued this supported
    label even when the outcome persona was `unverified`.
  The historical hashes come from those commits' actual prompt and record
  code, not retained copies of old prompt text. Unknown, crossed or
  malformed hashes refuse; earlier verified labels upgrade only through a
  qualified supported takeover that reissues the compiled-in default. For the
  `c9784085c889` shape the old self-promotion rule allowed a matching keyed
  `title.auto` (`LSA • <KEY> • <topic>`) and `epic` label; those raw labels
  are a claim only, never authority. Takeover requires an existing settled,
  promoted canonical binding owned by this exact session for that epic, a
  clean canonical binding check and exclusive discovery naming only this
  session. Missing, competing, other-owner or drifted ownership refuses with
  zero effects and recovery guidance; takeover never manufactures a
  promotion, drops an existing binding, duplicates a lead or infers ownership
  from labels. When all checks pass, the existing authoritative binding is
  preserved and transferred to the verified successor.

  A current `lsa-ad-hoc` successor in the same historical `ADAM` workspace
  may continue that legacy placement only through the positive receipt chain,
  never by a workspace-name exception or mutable live labels. Takeover walks
  the creation receipt's `takeover.predecessor` back to the verified
  `c9784085c889` root, requiring at every link the archived predecessor
  session at the same workspace and checkout, a verified creation receipt at
  that exact placement, live protected labels matching the receipt, the
  succeeded successor marker, the sealed ready takeover review receipt and a
  succeeded `done` operation receipt naming the exact successor and request.
  The historical root must still be the verified adam-v1 receipt, retired at
  the same placement, with only the exact self-promotion keyed-label shape
  differing from its recorded labels and only when its own settled promoted
  canonical binding and persona still establish it. Any
  claimed epic or active promotion binding also requires a settled promoted
  canonical binding owned by the exact current session, a clean binding check
  and exclusive canonical discovery naming only that session. A missing,
  forged, altered or mismatched marker, review, operation, creation receipt,
  root session, label or canonical binding refuses with zero effects before
  any retirement. An ordinary current `lsa-ad-hoc` session in `ADAM` without
  that authoritative chain refuses; no second ADAM successor may be created
  from a chain that cannot prove its continuation.

  **Promotion and bootstrap.** Previous `lsa-chat` and `lsa-ad-hoc` revisions,
  supported and `+bootstrap`, remain legacy ADHOC-workspace personas for
  promotion: handoff to an existing canonical epic LSA works, while in-place
  new-lead promotion refuses with the legacy gap because promotion does not
  rewrite stored instructions. The three historical `lsa-ad-hoc` labels grant
  no new promotion rights: the two ADHOC revisions (`79da7ff9c079` and
  `0b42ad887dd2`) retain that handoff-only behavior, while the historical
  ADAM `c9784085c889` shape uses the authoritative-binding takeover path above
  (never an inferred promotion), or supported operator reconciliation or a
  fresh bound lead. Existing promoted records whose effective persona names a
  previous revision stay valid, and a supported takeover of that lead
  upgrades it to the compiled-in default and its version. A previous
  `+bootstrap` label is likewise upgraded only through a supported takeover on
  a qualified route; an unqualified route still refuses with the role-card
  bootstrap gap.
  In-place promotion keeps the same native ID, history, model, operator title
  and native ADHOC workspace, records the logical epic LSA binding, and does
  not itself migrate the prompt; a later supported takeover reissues the
  prompt its labels name (the pinned revision exactly, or the compiled-in
  default for a legacy hash-only label) and transfers canonical ownership. No
  stored transcript, prompt or creation receipt is rewritten, and the text of
  a legacy hash-only revision is never issued.

  **Explicit DSF takeover.** On Paseo 0.21.6, selecting DeepSeek Flash
  (`opencode/deepseek/deepseek-flash`) for a single takeover sends the
  verified role through the system prompt. Kontor checks the paired host and
  version again before retirement. It checks the stored instructions and the
  successor's acceptance on the same OpenCode handoff turn before releasing
  work. A missing or mismatched response leaves the successor on hold.
  This does not change Auto, provider aliases, new sessions, defaults or
  the checks for historical creation records.

  **Rollout, recovery and rollback limits.** Rollout installs and reloads the
  accepted build, then reads back the installed revision and effective prompt;
  existing sessions are not rewritten. Operator recovery paths:
  - Unknown, crossed or malformed persona labels, a mismatched historical
    workspace/receipt/title/role/hash, or a route that cannot reissue: the
    session cannot adopt through takeover and is refused with no effects. The
    operator reconciles the exact host record and route, or starts a fresh
    supported session/handoff under the task rules; manual label edits do not
    create provenance and are refused.
  - Legacy `c9784085c889` self-promotion with missing, competing or drifted
    canonical ownership: reconcile the legacy epic through the owning
    workflow's supported promotion/handoff so one settled promoted binding is
    owned by the exact session, or hand off to the existing canonical lead,
    or start a fresh bound lead. Resolve competing active LSAs before any
    takeover; do not edit labels or promotion state by hand, and do not
    create a duplicate lead.
  - A continued historical `ADAM` succession with a missing, forged, altered
    or mismatched successor marker, review/operation/creation receipt, retired
    root session or current promoted ownership refuses before any retirement,
    with zero effects. Reconcile the verified upgrade chain on its host or
    start a fresh lead through New session; do not reconstruct receipts or
    edit labels/promotion state by hand.
  - Older sessions with creation records that fail the strict historical
    shape/receipt checks remain unchanged on the host; preserve their records
    and use a fresh session or supported handoff rather than rewriting state.
  - Rolling the plugin back to a pre-ASMA-9552 host does not restore old
    prompts or downgrade persona labels: that host refuses to reissue any
    ASMA-9552 persona revision, supported or `+bootstrap`, fail-closed, so an
    upgraded session cannot be taken over under the old host. A pre-ASMA-9520
    host likewise refuses ASMA-9520 revisions. A supported rollback for
    upgraded seats, a census and an automated recovery procedure are not
    provided by this change; the old host's refusals are not a working
    rollback. Keep upgraded seats on the current host (or retire/handoff them
    through supported workflows) until an operator-approved rollback procedure
    exists.

## Organization and read-only pages

The plugin body starts on **Mission Control**, followed by **Portfolio** and
**Sessions**; the remaining views sit in **More**, and on the narrowest screens
Sessions also moves into More. Legacy **Overview** links open Mission Control.
On desktop the header has two rows: Back, the project control, Start or switch
and the native status, then the views as one line of tabs. The tabs show as many
views as fit the width, in the same order, and More holds only the rest; with
room for all of them there is no More. The compact context picker
offers All projects, observed native projects, confirmed epic keys and configured
plans on every main view, including Sessions. Native project identity is separate
from the selected epic or plan; the selector names both when applicable. Sessions,
Mission Control, Portfolio, Plan, Board, Graph and Delivery retain that selection. Sessions filters
by native project and epic, not by exact plan links: two plans in the same epic
share its sessions, counts and filters. The selector says Epic sessions while
retaining the plan for the other views. All projects explicitly clears the selection.
A concise Native · Live badge describes the reconciled native session
inventory only; Reading, Stale, offline and errors remain distinct, and configured
plan/Jira freshness is reported on their own pages. The selector, Back and inventory
status share one local toolbar. Paseo 0.12 owns its native screen title; its supported
plugin-screen contract has no picker slot (`addHeaderButton` is workspace-only).
Plan queries and positions are scoped to the host,
project, epic, exact source identity and revision. Organization placement uses
explicit display mapping, then desk, then workstream. Back retains the previous query, position and session
filters; the native **← Kontor** control returns to the last host-local view.

Sessions has separate **Grouped view**, **Group by** and **Sort by** choices. By
default a plain list shows the complete filtered set. **Grouped view** offers **Desks & workstreams**,
**Desks & workspaces** and **Role**; switching back restores the last grouping.
The icon-only **Grouped view** toggle stays above the scrolling list on mobile
and desktop, alongside one explicitly labelled matching-session count (below
it on compact screens). The same row includes the separate Select action and
notice icon/count. All are 40 px high. While on, the toggle has a
primary border (2px in the light theme, 1px in the dark one), primary icon and fill. Active filters look this way too, with
a primary label and no check mark. Buttons that open something keep their normal
look while open, and a click leaves no focus ring. All green text, and any icon,
check mark or border that belongs to it, takes its color from `textPrimary`:
`#37C87F` in the dark green theme and `#00803F` in the light one. Any other primary
that is too dark or light to read takes its nearest readable shade; fills keep the
theme's own primary. A deliberate long press opens the action title
and explanation without activating it; hover and keyboard focus show the same
help. All Kontor hover help opens after the pointer rests for 1000 ms; keyboard
focus opens it at once. Escape, outside touch, scroll or cancellation dismisses it. Pressable owns
the gesture recognizer; no gesture timer is added. In short compact windows,
that row scrolls at the top of the list so session rows retain usable space.
Its pressed state, keyboard focus outline and hover/focus help make the choice
visible. Use Tab to reach it and Space or Enter to turn it on or off. The choice is
remembered through the existing host view and saved organization preferences;
**Group by** and **Sort by** remain in Filters & view.
On mobile, the fixed Filters & view header shows how many sessions match every
active filter, beside the heading, while its controls scroll. The number is the
final matching session set, so layout, grouping, sort and collapsed groups never
change it. Inventory totals sit below the filters with their host context and
say when they count archived sessions. Workspace/folder group totals are labelled as groups, since
working directories without native workspaces also form groups; the tree can
retain empty native workspaces. The matching count is exact only from a ready,
live and complete read of the chosen state's sessions, ordinary or archived; a partial or stale read is marked, and a read in
progress, a failed first read or an assignment that cannot be evaluated shows
**…**, **—** or **Not evaluated**, never 0.
Search, state, task, assignment and association filters apply in both layouts,
and changing layout or grouping preserves those filters and the sort. Tree
search/state/task matches open their branches temporarily; these disclosures do
not overwrite saved expansion. Plain list rows retain native placement and resolved
associations, with Details and Show in tree beside the existing session action.
Native durable desks use the host's project ID, then its actual workspace
IDs, then their sessions in both tree views. Every desk session stays in its
native workspace, including sessions with different or conflicting epic, desk or
workstream declarations. Those declarations remain searchable/filterable
associations in Details; they never become workspace-like parents within a desk.
Optional role subgroups below a workspace are a presentation view. Empty native
workspaces remain visible, and a desk with none says **No native workspaces in
this desk**. Desk counts describe actual workspaces and sessions. Same-named
projects and workspaces remain separate by native ID. Under every desk, `LSA`,
`TPM` and `ADHOC` workspaces show first in that order whatever the saved order;
other workspaces follow in their saved order. A desk without them shows no
placeholder, a legacy `ADAM` workspace still renders until archived, and a
legacy `DESK • QSW` project still renders as a desk until it is retired.

Outside native desks, the workstream/epic tree and repeated workspace-kind/role
prefix groups keep their existing behavior. Explicit epic contexts and workstream
association filters explore declared associations without changing native placement.

Filters also offers searchable **Desk / workspace scope** and **Epic scope**.
The five scope shortcuts pair icons with counts and short captions (All, Review,
Adam, Tickets, Outside). Their full names and scope explanations appear on hover or
keyboard focus and in accessible names/hints; touch keeps the captions. Counts
describe the current project/epic context before search and other filters.
Each shortcut is 40 px high and has a pressed state, a focus border and an
underlined selected caption. Group rows label the descendant total once, such
as **85 sessions**, with the leading displayed state below it, **Running 2**.
A different total before filters is labelled separately; workspace-kind rows
retain a labelled workspace count even when it equals the session count.
The session total includes collapsed branches. In Grouped view, these
are only the current search/filter matches. **Show in tree** from the plain list retains surrounding context, so its
total can also include sessions outside the results' search, task or
explicit state filter. Project, desk, workstream, epic and assignment scopes
still apply, as does **Current** when selected. **Back to results** restores the
matching results. Empty groups say **No sessions**. Hover/focus help and accessible hints
explain the full displayed-state breakdown and the existing priority order;
native lifecycle and attention signals can overlap those displayed states. The
Legend provides the same scope and desk explanations on touch screens and
describes whether the current tree counts matches or retained context.
Desk rows retain their full names: PR Review uses
a pull request, Adam a bot, QA a flask and Tickets a ticket; unknown desks,
including a legacy QSW desk, use an armchair. These glyphs describe presentation,
never durable desk configuration.
An exact desk choice uses the native project ID, distinguishing identical names;
workstream choices keep canonical association keys, and epic choices use the same
label/mapping/Jira-capture resolver as Details. Conflicting or missing epic
evidence matches **No epic linked**, never a title-derived epic. All three scope
dimensions compose with the other filters. Active scopes remain visible above
the list, can be removed individually, and **Clear scope** removes just these
dimensions. Empty selections and unavailable keys stay explicit until cleared.

In My work the selector counts the registered and plan-only choices it leaves
out, without listing them, and offers Show in All work.

The workstream association choices list only values resolved from sessions in the
current scope: session mapping, workspace mapping, `desk` label, `workstream`
label, native DESK project fallback, then Other work, in that order. These choices
are neither a native project inventory nor a complete registry of workstreams.
Native projects/workspaces have their own context scope and native IDs. Sessions
of non-desk projects without declarations remain under Other work and their
epic, or No epic linked; no workstream is inferred from their titles.

A native project whose sessions settle different epics shows one row per epic.
Its rows without a known epic follow the project's last recognised row when both are in
one workstream, and stays in place when they are not. Either way the rows name
each other: how many of the project's sessions have no known epic, how many of
its workspaces have no sessions, and in which workstreams. Rows match by native
project ID, never by name. Projects whose sibling rows read alike, directly or
through another such project, are named together: one folder of each project's
root, the last one where the roots differ and below any home folder, or their
position when the roots cannot tell them apart safely or a name would make a row
read like any other sibling. A row's project and folder lead its secondary line
and never become part of its label, so no project or checkout name reads as an
epic. Compact rows
show a group's detail under its label, in up to two lines. No session moves,
merges or hides, and no epic or workstream is assigned.

The authoritative workstream registry and its separate desk categories are not
loaded by this selector. Neither are plan frontmatter declarations or verified
epic-to-workstream links. Available choices can include unregistered names;
missing choices do not mean that a registered workstream has no work. Missing
plan headers remain unassigned, and catalog metadata alone does not propagate
plan declarations into session filters. Native desk Details explicitly says
that registry membership and epic/plan links are not checked. Native project
counts, registered workstream counts and these metadata choices describe
different things; they must not be presented as one complete inventory.

Native desk keys are `project:<native-id>/workspace:id%3A<native-id>` in both tree
views, reusing the former Desks & workspaces keys. Saved expansion/order under
those keys still applies across renames. Former hierarchy keys rooted in
`workstream:<desk>` or containing an epic match no native desk row; their branches
start in the default order/disclosure once. Those entries remain in settings for
other views and history. No settings, favorites or mappings are wiped or migrated.

Role shows one header per role across the visible scope, including roles with a
single session, and **No role** last; each session appears under exactly one.
A session's role is its `kontor.role` label, else its `role` label, else its
title prefix before the first `•`. A label wins over the title. A source that
names another role stays visible on the row as a cue, such as "title says QA".
Codes match across case, Unicode whitespace and NFC, using locale-independent
upper case; this is not full Unicode case folding. Role labels read `-` and `_`
as spaces. Punctuation and suffixes otherwise stay distinct (QA1 is not QA, and
REV A is not REV B). The title fallback is for display only: Board task links and
lanes read labels, never titles. Headers follow LSA, TPM, SA, SWE, QA, AUD, UAT,
SEC, REV A, REV B, JUDGE, then other roles by name, unless Arrange saved another
order. Within a role, sessions sort by state, then workstream, epic, workspace,
creation time and ID, so an update alone never moves a row. A header shows up
to two non-zero states, each with shape, count and word, apart from its total.
Headers start closed. Saved disclosure and Expand all still apply.

A Role row shows a short place. The **Details** button beside it shows the
whole of it:
- the role and where it came from, and every other role declaration;
- the native desk/project and workspace IDs with separate epic/workstream associations, or the non-desk workstream, epic and workspace chain;
- absent values by name, such as "No workspace · <cwd>", and an unknown epic
  with its reason, such as "Unknown, no epic or task label".
  A value is absent only when no display mapping or label supplies it, so a
  label that says "Other work" is shown as declared.

On a compact screen the details open over the list, from its top, and their
lines scroll when the screen is too short for them. On a wide screen they open
beside the row. Escape, a tap outside, or Close dismisses them and returns
focus to the button. The row itself still opens the session.

The details are a modal dialog. On the web, Tab and Shift+Tab cycle through
Close and the lines, which are a named stop of their own with a focus outline,
so arrows, Page Down and End scroll them. The context picker and the Board
sessions chooser keep Tab inside in the same way; menus are unchanged. A menu
or dialog that takes another's place without a close, such as the picker
reached from the open More menu, opens as it would from closed. If the
row's button has left the list by the time the details close, focus goes to
the list. Details whose session has left close on their own.

Every Kontor button, select and single-line field is 40 px high at any width, for
a finger and a mouse (`CONTROL_HEIGHT` in `client/page-controls.tsx`). It is a
minimum, so larger text still grows a control. List, menu and option rows keep
their own heights (a session row is at least 44 px), as do text areas, the phone's
bottom tabs (48 px) and the items inside Paseo's own bars. `test/control-height.test.ts`
holds new controls to this.

The Role header keys (`roles/role:<code>`, `roles/no-role`) are new. Disclosure
and order saved for the former per-placement Role groups (`roles/scope:…/role:…`)
and the former Roles row (`roles`) therefore match no row, and Role headers start
closed and in the default order once. Those saved entries stay in the settings
document; nothing is migrated or deleted.

Favorites, expansion, sibling order, appearance and explicit display mappings are
stored in one native host settings document (`organization`, schema version 1).
The reorder handle accepts vertical sibling moves and opens accessible Move up /
Move down controls. Native desktop/touch behavior still needs device qualification.
Neither operation changes native placement, titles or ownership.

Settings saves use the loaded host revision. Conflicts retain the draft; reload
saved values and use **Reapply local changes to latest saved values** to review a
combined draft before saving again. Unedited fields and independent favorites,
mapping fields and associations are retained. Invalid stored preferences are
reported and preserved until an explicit reset. These are host-shared values,
not per-user settings.

Plan, Board and Graph read only configured plan sources. Their catalog metadata
arrives with the 30-second summaries refresh; the selected source and its linked
associations are read exactly on demand, and the page shows **Reading…** until
that exact read arrives. A Plan page renders the actual Markdown, headings and
search. Source state and time stay visible; the
expandable **Source details** holds paths, full SHA-256 and diagnostics. Board and Graph require a fresh `asma plan export` of that exact source.
The file hash is checked before and after export. Export/schema/source failures
stay visible; no ASCII, Mermaid, prose extraction or cached graph index is used.
Dependency depth is not readiness or task status. Graph integrates the separately authored
ASMA-8548 component without editing its owned files: nodes start visible; native scrolling, selection,
dependency navigation, centre-selected and the wave-list alternate are available.
Graph controls: − / + zoom, 100% Reset, Fit graph, and Fit as wave list. Pinch is not implemented; device, keyboard, text-scale and runtime qualification remains open.

**Mission Control** opens first. After the title and scope, its priority card
comes before the meta line and counts; it shows live waiting first
(a pending permission, then a goal question, then other input) with a direct
open action, and keeps recorded open decisions beside it with owner, deadline
or **Deadline unknown**, source read time and a safe HTTPS link or **Review
decisions** fallback. **Waiting on other chats** sits with the priority card
above the meta line, chat and event panels and links the waiting chat and, when
it is in this scope, the lead it waits on. Chat rows show the title, goal status
such as **Goal · Paused by you**, role/task/epic and the signal: **Needs you**;
**At risk** only for an
error or blocked provider; **Turn finished** for a successfully finished
unread turn; **Attention** for other native attention; **Running** for a native
turn, starting session or reported running background work; and **Quiet**.
Threads rank by urgent child, pending permission and then newest evidence
timestamp rather than session ID. The 24-hour strips, hourly events and **Mark
seen** end at the newest evidence, including live updates after the last full
read; **Show more events** and **Mark seen** can both appear, and **Show full
day** clears the seen mark. Status tiles size to their content and **All N** is
a 44 px target for enlarged text. Advanced, Stale, Keeper and deadlines stay
**Unknown** unless scoped verified evidence is supplied. When labels are
unavailable for the scope, Mission Control says so and shows no host chats;
partial inventory counts keep a `+` and never claim completeness.

**Portfolio** is the second tab and opens with qualified **Delivery**,
**Capacity & cost** and **Effort & effectiveness** sub-views under one shared
period control (presets and bounded custom local-date ranges) and previous-period
comparison toggle. Delivery shows evidence-backed milestones, verified deployment
trend, investment and goal detail from the live dashboard reader, followed by the
qualified epic overview: six summary filters, epic rows with plan, task, session,
decision and delivery evidence, pilot **Effectiveness**, and **Sources &
coverage**. Capacity & cost keeps **AI capacity** and its account history. Effort
& effectiveness reads the validated usage ledger through the same reader: role,
desk, activity, goal and account groupings share one denominator, show unknown
attribution and data age before comparisons, rank token and agent-hour shares,
open linked work and outcome evidence, keep Keeper and PR Desk visible when
recorded, and keep any account export separate from ledger totals. The unscoped
PR review desk with its recent review history and **Sessions by project** stay
reachable inside Delivery, and one action row reaches **Inbox**, **Decisions**,
**Delivery evidence** and **Tokenomics role usage** (inheriting the current epic
path when scoped). **Sessions by project** groups the current host’s non-archived
sessions by Paseo project ID, including linked workspaces and sessions without a
tracker link. A finished turn means the worker replied; delivery verification is
separate. Choose **Sessions** on a project row to open its sessions; **Back**
restores the expanded list, the selected sub-view, period and comparison. Capacity
and the review desk are not repeated on Mission Control. Epic rows show in groups
of eight with **Show more epics**. Scoped Portfolio keeps its scope and the
capacity and Tokenomics paths; the host-wide review desk stays global.

Searching within a project can hide selected sessions. If a selected session
leaves that project before archive confirmation, review the remaining selection
again. Confirmed operations keep their progress and recovery controls.

On a host with a configured Tokenomics root, the unscoped Portfolio reads the
local PR desk through `pr-desk.read` once per minute while mounted. The server accepts no
client path or mutation. It resolves `PR_DESK_DIR`, the folder of the review
desk inside `kontord` once that holds a `state.json`, or the PR-REVIEW folder
under the XDG data home. The desk inside `kontord` sends no readiness and no
alerts, so `Marked ready` stays zero. Set the same override for the watchdog, report job
and plugin when moving the desk. A missing, invalid or over-limit snapshot
(64 MiB or 500 PRs) shows an unavailable state. Desk observations older than
15 minutes or more than five minutes ahead suppress readiness. Only a desk
mark matching the current commit and base can identify a PR for owner merge.
A merge order alone cannot. Alerts match open requests on the current commit
and round. The 24-hour quiet filter measures time since the last desk event
and cannot establish whether a reviewer is running. Changes compare current
PRs with the previous visit on this host in this app session.

A desk availability snapshot names whether reviewers are fully covered, only
passed general reviewers are available, or no reviewer is available, together
with the safe seat labels of advisors that lack independent coverage. The board
shows one concise reviewer-coverage line for it. An incomplete review mark
naming a missing specialist appears as missing coverage instead of a blocked
start. The snapshot is shown even when the desk has no pull requests, clears on
the next healthy read, is not shown for a stale snapshot, and never carries
model routes, accounts, paths or raw desk reasons. Only bounded seat labels are
projected.

The seven Oslo days count distinct PRs per day. Retained stage records and
dated findings provide lower bounds for reviews. Fixed findings and merged
corrections provide lower bounds for corrections. Delivery supplies observed
merges of PRs seen by the desk and median calendar days from creation to
merge. Days outside the observation window stay unknown. No merge counts as
a release. The panel never answers, retries, acknowledges or merges work.

Mission Control and Portfolio separate native runtime/attention from task
progress, lifecycle, decisions and delivery; Mission Control reads only the
session directory while Portfolio joins it with captured sources. The canonical
export supplies task declarations but no
completion numerator. A configured historical Jira projection may supply captured
status/category counts for exact task and parent keys; current completion stays
Unknown. Missing or conflicting observations remain Unknown. Decisions require actual
structured records; missing decision data is not zero. Inbox opens native
sessions without answering or dismissing items. Activity is a partial snapshot
of session update times. Search covers available names, configured plan text and
canonical tasks, with no private transcript indexing. Delivery, Decisions and
configured team definitions/chains show their own source and coverage, or an
explicit unavailable state. Governed scheduler/gate data is not shown here; the
page states what `kontor.status` observed on this host instead. None of these
direct reads requires `kontord`.

### Host-side source catalog

`KONTOR_PLUGIN_READ_SOURCES` is a JSON array configured in the plugin server's
environment. A nonblank value takes precedence, including `[]` to select no
sources; an invalid value reports its error without falling back. When the value
is absent or blank, the server reads the operator-owned file
`$PASEO_HOME/plugin-config/kontor/read-sources.json` (default
`~/.paseo/plugin-config/kontor/read-sources.json`). This uses the existing Paseo
home configuration and the same JSON entry validation, unique IDs and maximum
of 512 entries. The file must be regular and at most 2 MiB. An absent file leaves
an honest no-sources state; malformed or unreadable files report diagnostics.

The server rereads the catalog for each list, summaries, read and association
request. An operator can atomically replace the file; Settings → Refresh sources
or the 30-second summaries refresh picks up additions, edits and removals without
a daemon restart. A summaries request reads one catalog snapshot, binds every
Teams snapshot to that catalog's source identity and re-reads the catalog
identity before publishing; a catalog changed during the refresh fails that
refresh rather than mixing bindings, replacement paths or snapshots. Failed
requests retain previous client reads with a stale warning; invalid or missing
catalogs return their own diagnostics and no sources. The plugin never writes the source catalog or accepts its path from a client.
Presentation settings do not store catalog paths or source contents. This file
only declares read sources; it does not activate teams or grant execution.

### Shared observational catalog and daemon outage

The plugin also reads the host-local Kontor work catalog through the existing
observer `kontor-mcp` boundary (`--credential-tier observer`; no credential is
forwarded). `work-catalog.read` takes the exact host `serverId`, asks for the
composite per-source status, the native status, up to six bounded native
inventory pages and up to three bounded entry pages. The Portfolio **Sources and coverage** disclosure
shows each source's state, generation, source `asOf`, coverage, retry deadline,
conflicts and pending verification.

The RPC answers one of three modes:

- `catalog`: the observer answered; the plugin atomically writes its own
  `$PASEO_HOME/plugin-config/kontor/work-catalog-snapshot.json`
  (`kontor/plugin-work-catalog@2`, version 2). Version 2 is bound to the exact
  host and adds its native inventory; a different host refuses it. A v1 snapshot
  remains readable for plan summaries and carries no native inventory.
- `snapshot`: the observer is absent, restarting or incompatible; the last-known
  snapshot is shown, labelled as such, with its source `asOf`.
- `unavailable`: there is no usable answer and no snapshot; the direct readers
  below remain active.

The shared inventory adapter (`client/shared-inventory.ts`) prefers a ready,
live, complete direct directory, then a database-backed complete live catalog,
then the labelled snapshot. A `catalog` answer whose native view source is
`snapshot` is the daemon's fallback, not live: direct wins when usable. Native rows are mapped
by exact session id; live labels, permissions, attention, telemetry and
availability overlay only for that exact id. A complete exact-empty catalog is
empty; a truncated inventory or a missing archived scope is visibly partial.
Native send/stop/open actions stay direct Paseo operations.

The plugin never opens `catalog.db`, never presents its own check time as source
freshness, and never rewrites the source catalog, source IDs, approved hashes or
pins, favorites, explicit operator mappings or settings. Exact source content,
graph export (`asma plan export`), Teams snapshots and native operations stay on
the existing direct readers during a catalog outage.

Each entry has a unique `id`, `title`, `kind` (`plan`, `teams`,
`delivery`, `decisions` or `jira`) and absolute `path`. Optional fields are `workstream`,
confirmed `epic`, native `projectId`, `revisionKind` and `expectedSha256`.
`revisionKind` defaults to `working copy`; `saved draft` permits a plan without an
epic key. `approved revision` requires an exact `expectedSha256`. A mismatched
hash is unavailable rather than being presented as an approved working copy.

Example catalog entry (replace the illustrative path with a configured source):

```json
[{"id":"example-plan","title":"Example plan","kind":"plan","path":"/srv/plans/example.md","revisionKind":"saved draft"}]
```

The host must have the supported `asma plan export` command. Optionally set
`KONTOR_PLUGIN_ASMA_WORKSPACE` to the absolute host-side ASMA workspace containing
the validator. Otherwise the installed CLI resolves its normal workspace. The
documentation file's directory is not assumed to contain the validator. Reads
are bounded to 2 MiB; each export has a 15-second timeout. Invalid configuration,
missing files and exporter diagnostics identify the specific source.

Offline discovery prepares candidates from 1–16 explicitly selected documentation
checkouts. It reads tracked Markdown under `_docs/`, `plan/` or `plans/`, excluding
routers, histories, reports, audits, references and adoption records. It does not
walk worktrees automatically or scan from React renders.

```sh
bun scripts/discover-plan-sources.ts /srv/asma-docs > coverage.json
bun scripts/discover-plan-sources.ts /srv/asma-docs /srv/selected-worktree --existing /srv/read-sources.json --catalog > candidate.json
```

Plans without a canonical task graph or a workspace remain discoverable. Explicit
top-level frontmatter scalars supply workstreams and `epic`, `jira_epic` or `jira`
may supply a confirmed ASMA key. Conflicting, missing, malformed, alias and nested
values stay unknown; titles never supply identity. Graph-bearing plans still use
`asma plan export` and exact path/hash validation. Graph failures stay diagnostic,
with readable Markdown and independent frontmatter retained. No graph is invented.

A summaries request reads each configured file once after the same pin check and
parses its frontmatter, without running `asma plan export` and without returning
Markdown, a graph or records. Every exact `sources.read` parses the same exact
file bytes. This repairs omitted catalog metadata in both projections without
editing the catalog. A catalog/frontmatter workstream conflict disables automatic
association and appears in Source details. The registry is read separately from
`config/orchestration/workstreams.yml` in `KONTOR_PLUGIN_ASMA_WORKSPACE` on each
catalog refresh. Missing registry configuration is reported; no roster is hard-coded.

The operator can configure registry resolution without changing the daemon environment:
`$PASEO_HOME/plugin-config/kontor/registry.json` (default
`~/.paseo/plugin-config/kontor/registry.json`) accepts exactly
`{"workspaceRoot":"/absolute/asma-workspace"}`. Like the catalog and `floor.json`,
this is a host-local operator file, read only by the plugin. Organization settings
and RPC inputs cannot supply the path. The plugin reads the file and registry
again on each source-list refresh; no worker or daemon restart is needed.

An explicit server-side reader argument takes precedence, followed by a nonblank
`KONTOR_PLUGIN_ASMA_WORKSPACE`, then the local file. A present invalid override
reports an unavailable registry and does not fall back. The root must be absolute;
the reader never infers it from cwd or native project names. Invalid/missing files
and unsupported registry schemas retain diagnostics and empty registration data.
Registered workstream keys and desk categories remain separate. This file configures
only registry resolution; it does not change canonical-export execution context.

Discovery deduplicates copies by repository common directory, relative plan path
and content revision. Divergent revisions remain separate source choices. Existing
entries, IDs, pins, project bindings and explicit catalog mappings are preserved;
regeneration does not repin a selected source or silently replace a user mapping.
Missing pinned paths remain unavailable until the owner repairs the path with the
same bytes or explicitly authorizes another revision. Review candidate coverage
and conflicts before the integrator installs it; the command never writes live config.

Sessions shows global registered keys, declarations in the project/epic context,
and observed native session classifications as distinct facts. Counts precede
search/state/workstream filters; zero sessions means none linked in the current
inventory. Registered desk categories are separate from workstreams. Native desk,
workspace and project identities remain native, including unlabelled sessions.

Each workstream choice names its kind first: **desk category**, **plan only** (a plan
declares it; no session or workspace is linked) or, for Other work, **no workstream
link**. Session, workspace and plan counts follow, then **registered** or
**unregistered** only while the registry is loaded; otherwise the footer says once
that it is not. Counts follow the association the choice filters by, and the tree
keeps every session of a native desk project under that desk. So a choice counting
such sessions says "N shown under DESK • …", and a desk choice says how many more
sessions its desk holds for other workstreams. Workspace counts cover workspaces
with a counted session or a workspace mapping; the tree also lists empty native
workspaces until workstream choices narrow it, and a desk choice says how many of
its desk's native workspaces are empty. The shortcut for everything outside
desks is **Outside desks** (saved views keep the `Other work` scope ID); the **Other
work** group and choice hold only sessions with no workstream association. Details
of such a session add a **Linking** line: why no plan links it (no known ASMA epic, no
configured plan for its epic, plans bound to other projects, plans that do not agree
on one ready workstream, or explicit plan links that do not resolve), and that
Settings › Presentation and associations can map it or link a plan. No project or
session name links a session.

Display precedence is: saved session mapping, saved workspace mapping, desk label,
workstream label, native desk classification — except a registry desk marked
`match: fallback`, whose `paseo_project` sessions continue — then an applicable
ready plan declaring the workstream of the session's epic, then that epic's `ws:`
label in a ready Jira capture. An applicable ready plan and a label that disagree
link nothing, and Details says the sources disagree. An explicit session-to-plan
association uses plans alone. These associations drive workstream filters and
counts. The unfiltered tree keeps each native desk project's sessions under that
desk; under a workstream filter, sessions group by workstream and epic, one epic
row across projects. Details names the plans or capture behind a derived
workstream. Explicit plan project bindings constrain that fallback. Missing, unavailable or conflicting
plans do not attach arbitrarily. Derived mappings remain in memory and never write
preferences or native labels. Plan context includes the declaration and exact source
revision; graphless plans have no task graph or inferred lifecycle. Historical,
completed and draft plan declarations do not imply active work or live sessions.

Keep host-specific candidates and read evidence outside published source.


A projectless source can appear in several native projects through exact confirmed
epic labels on sessions in each project. An explicit source `projectId` constrains
it to that project.

A session's epic is its display mapping, else what its `epic`, `jira.epic`,
`origin.epic` and `asma.epic` labels name together with the epic of each key
those labels or its `jira.issue`, `task`, `asma.task` or `ticket` label name.
That epic comes from the current Jira identity export when it answered for the
key, else from the historical Jira projection, which says when it was observed.
A key the identity asked Jira for and got no answer is never filled from the
projection: a task named only that way stays at **No epic linked** with the
reason, and an epic label stays the epic with a note that Jira did not verify
it. A key Jira now returns under another is that same issue, never a second
epic. Every named epic must agree. When they disagree, the
session shows as **Epic sources disagree** and nothing below applies. A task
label that no source files under an epic keeps the session at **No epic linked**,
with the reason, and nothing below applies. Otherwise a session Kontor created (it carries `create.request`) shows as **Ticket
<KEY>** when Kontor wrote its `ticket` label after checking the issue in Jira, or
as **Ad hoc** when its `persona` label starts `kontor-lsa-adhoc@` or
`kontor-lsa-adhoc+bootstrap@`; the hash after `@` is never read. Anything else
shows as **No epic linked**, never as "no epic". Only the identity export can
show that an issue has no epic above it; the session then stays at **No epic
linked** and says so, and an epic label naming that issue is a disagreement. A `ticket` or persona label without `create.request`, a parent
session, a title, a project or a workspace never settles any of these. Each kind
has its own row and icon, apart from the epic flag, and a workstream counts each
distinct epic it shows once, under a filter too. Session details name the
association and its sources: the capture's observation time, or why the epic is
unknown; a key the capture does not hold is
not covered by it, which is not the same as having no epic. A
workspace carries no labels, so a project's unmapped workspaces without sessions form a
No epic linked group that says so beside the project's known epics. A capture
cannot see a later move in Jira, so a label and a capture that agree can both be
stale. Other label keys, project names, titles and sibling labels never assign
an epic. The tree, results, Mission Control and Portfolio counts, the context
picker and project scope all read this one resolver.
Mission Control, Portfolio, the plan picker, Plan, Board, Graph and recorded Delivery use this scope.
Source edits trigger fresh hash-checked exports; parse failures retain readable
plan text without a graph, while missing files and revision mismatches stay
unavailable. No source cache or fallback graph hides these changes.

The existing `sources.read` RPC keeps its explicit JSON-record format (including
Teams JSON records); it does not infer text/YAML. The metadata-only
`sources.summaries` RPC never changes that format or returns record contents:

```json
{"teams":[{"id":"example","title":"Configured example","roles":[{"role":"SWE","chain":["provider/model"]}]}]}
```

Decision records use `decisions: [{id, title, state}]`, where state is `open`,
`closed` or `unknown`; optional fields are `owner`, `detail` and `url`. Delivery
records use `delivery: [{id, title, kind, state}]`, where kind is `pull request`,
`check` or `release`; optional fields are `url` and `recordedAt`. Record content
is shown as recorded, with source revision and read time. No network adapter,
credential, mutation, Connect action or native Workspaces replacement is added.

### Opt-in Teams/chains formats

The read-only `teams.sources.read` RPC uses the same catalog, with these exact
authorized ID-to-format mappings. Each ID must already exist exactly once as
`kind: "teams"` with an explicit absolute path; the plugin supplies no paths.

| Catalog ID | Adapter format | Source meaning |
| --- | --- | --- |
| `authoring` | `fleet-authoring` | YAML v2 authoring fleet; activation not attested |
| `operator` | `fleet-operator` | YAML v1 operator-file snapshot; activation not attested |
| `roster` | `core-roster` | YAML core-team roster and declared role-catalog hash |
| `templates` | `team-templates` | JSON bundled template defaults; all versions retained |

Missing, duplicate, renamed or wrong-kind IDs disable that mapping and expose
diagnostics; the plugin never guesses a replacement ID, path or format. Other
Teams IDs keep the separate JSON-record read path. No additional environment
variable, dependency or host configuration is introduced. An empty catalog does
not read a Teams file. Reads are bounded to 2 MiB and honor the existing hash pins
and approved-revision rules.

Teams shows host configuration separately from native observations in the
selected context. Each snapshot retains its own ready/partial/unavailable state,
read time, file hash, provenance and configuration state. A file modification or
read time is not a source observation time: that time remains **Not supplied**.
Offline/service failures mark retained snapshots stale. Paths, full hashes,
provider/account provenance and diagnostics sit under **Source details**; chains,
template defaults and binding metadata expand separately to keep the page compact.
Rung order and within-rung alternatives are preserved. Authoring and operator
fleets are not merged. Exact template ID/slot candidates retain every version;
no latest version or leadership roster identity is inferred. Activation,
eligibility, running models and account availability remain unattested, and
configured bindings are never joined to native sessions by title, role or model.
Governed fleet controls are not shown here; the page states what
`kontor.status` observed on this host. Direct file reads and native sessions
remain usable without it.

`test/teams-source-adapter.test.ts` pins the four reviewed source copies and the
adapter contract. `test/teams-source-integration.test.tsx` covers the opt-in server
registration, ID-only dispatch, separate JSON format, mapping failures, partial
and stale reads, collapsed diagnostics, unresolved metadata and native content.

In Settings, explicitly link one or more configured plan IDs to a native
conversation and save. The host-scoped **Open plan** composer pill uses only this
association, not a title, epic-key guess or conversation prose. One link opens
the exact source; multiple links open a chooser. The view retains a return action
to the originating conversation. Associations are reconciled every 15 seconds;
source summaries and empty-workspace snapshots refresh every 30 seconds, and
pages read their exact sources on demand. A source-service
failure marks retained data/preferences unavailable or stale and disables editing.

### Fleet page

**More → Fleet** (direct on a wide desktop) reads the registered project's
`orchestration/fleet.yml` and lets a person review and apply fleet changes
without editing the file by hand. The page lists each team and role. A role row
shows its name and its ordered steps. On a wide screen the steps use their full
model names and have the same width, so the second choice of one role stands
under the second choice of another. On a phone they stay short chips under the
role name. The outlined step is the one new work gets now. The next step takes
over at its limit. A step at its limit is struck through. Free fallbacks show
**Free**. A vendor with no report is named under **Limit not reported**.

Choosing a role opens its steps beside the list on a wide screen and in place of
the list on a phone. When other roles share its chain, the editor offers
**Change all N** or **Only ROLE**. Steps move up or down, can change model, can
pick an effort when the model has effort levels, can be added as the last step,
and can be removed while at least one step remains. A changed step keeps its
effort when the new model has it. Otherwise it gets the usual effort (`xhigh`,
`max`, `high`, then the model's last effort), or a bare alias when the model has
no effort levels. In the step editor, model choices show each usable model with
its vendor and room and leave out models already in the chain. Unavailable
domains (`usable: false`) are never offered.

**Replace a model** lists each model used by the draft with the number of roles
that use it, paid models first and then by role count. After a model is chosen,
the card offers the usable models to put in its place. The replacement covers
every role at once and changes a shared chain once. It keeps a model already
present in a chain once at its first place, leaves no empty step, preserves
step order, and leaves unused chains and every other step alone. Choosing the
same or an unknown model changes nothing.

Group names prefer the template name, then the `groups` heading, then a readable
last part, then `Team`, `Committee` or `Leadership`, while every advisor belongs
to one `Advisors` group; IDs and hashes are never shown, duplicate group names
are told apart, and leadership comes first. Role names are sentence case with
known abbreviations (`LSA`, `TPM`, `PR`, `QA`, `UX`) and single letters upper
case; an advisor with an ID takes its name from its chain. The fleet is shown
immediately; vendor room arrives later from `fleet.room`, which reads ZeroSub
through the same schema and account rule as Limit switch. The room line asks
only for vendors of non-free models that a role's current chain uses, in the
order Claude, ChatGPT, then as the models appear in the file, using proper
labels (`Meta`, `Cursor`, `NVIDIA`, `xAI`, `DeepSeek`, `Z.AI`, `Tencent`,
`Recursive`, with Limit switch's Claude and ChatGPT). It treats an unmanaged
vendor, a signed-out or disabled account, malformed state or no answer as
`unknown`, never `ready`. A settled room read is dropped once read so the next
opening asks again.

`fleet.read`, `fleet.check`, `fleet.apply` and `fleet.room` call
`kontor-fleet` beside the configured `KONTOR_PLUGIN_CLI_COMMAND` (or
`kontor-fleet` on `PATH` for a bare command) with a small environment: `PATH`,
`HOME` and an optional `XDG_STATE_HOME`. The program is never given the
plugin's state root, credentials or a shell. An older program without `edit`,
no registered folder, or two registered folders is named in a clear sentence on
the page instead of guessing.

A check keeps the draft under its approval digest, writes nothing, and lists
each changed role before and after with changed settings and the first usable
model now. Its answer keeps role changes in `changes` and carries every other
file change line from the program in `other`, unchanged and in order. An older
answer without those lines, or a line that is not text, is refused as unclear.
The review shows roles with the same change once with all their names, and
keeps roles with different changes, settings or first usable model apart. It
shows the other file change lines in an **Also goes live** block directly above
the role changes, wrapping every line in full; the block is absent when the list
is empty and stays when no role changed. When `restart` is true, the review says
accounts or project settings changed too and the Kontor service restarts once.
Its footer names the changed roles and other settings when that block is shown,
and offers **Back to editing** and **Apply**. After Apply, the message names
other settings too instead of claiming only roles changed.

Repeated calls with the same revision and draft join that one
program; a check that is still busy after 20 seconds answers
`{state: "running"}`, the page asks again with the same draft while showing
that it is checking, and the answer leaves the map once it has been read.
Edits made while a check runs are never approved with the old answer. Applying
sends the same draft and digest; the detached process outlives a plugin reload
and keeps the exit code's JSON reason. Repeated calls with the same approval
join that one process; a call that is still busy after 20 seconds answers
`running`, so the page asks again without holding any single plugin call past
Paseo's 25-second limit. A new check giving the same approval clears a settled
apply job, never a running one. A read is stopped after 20 seconds and a check
after 90 seconds, with `SIGTERM` first and `SIGKILL` a few seconds later so the
program can remove its private copy. The program's answer maps to `applied` only for `applied` or
`unchanged`, `restored` for a refusal or restored fleet, and `uncertain` for
anything unclear; `reason` is shown as given. After `uncertain` the page reads
the active fleet again; `Review the change again.` is restored only on the
first apply call and uncertain on a later poll. A restored or refused change
keeps the edits on the page. The program prints `edit` answers, roles and
group order in file order, and omits `; before:` when a changed chain had no
earlier comment.

When the folder's `fleet.yml` differs from the running service, the page shows
**The file has changes that are not active yet** and allows review and apply
without another edit. The page and its RPC contract cover only fleet roles,
steps and vendor room.

The program edits YAML by source marks, not by re-dumping the document:
untouched chains, comments, name lines, two-alternative steps, models without
efforts and shared anchors keep their bytes. A changed chain's name comment
records `# changed in Kontor YYYY-MM-DD; before: ...` (a later change updates
only the date). The first remaining use of an anchor carries it, so moving or
removing the carrier keeps other chains valid. The final strict parse must
equal the old document plus the draft, or the write is refused. Checks happen
in a private `0700` copy outside the configuration folder, removed afterwards.
Apply takes the enrollment and selection locks before the draft reaches the
folder, rechecks the folder, goes through the existing apply path, and restores
the previous fleet on failure or `SIGTERM`.

### Historical Jira field projection

The `jira` source reads a bounded projection of the existing Tokenomics
`consumption/data@2` epics/children. It does not read the full account/usage payload
or contact Jira. Export only explicitly selected epic keys from an already
captured file, then configure that output as a read-only catalog entry:

```bash
bun apps/paseo-plugin/scripts/export-jira-history.ts /srv/captures/consumption-data.json ASMA-8539 > /srv/exports/jira-history.json
```

```json
[{"id":"jira-history","title":"Historical Jira","kind":"jira","path":"/srv/exports/jira-history.json","revisionKind":"working copy"}]
```

This explicit offline exporter is separate from the consumption pipeline and
writes only the bounded JSON to stdout. The plugin retains its 2 MiB read cap.
The projection keeps each selected epic's `ws:<key>` label as `ws`. Select Epic
keys only: a key that is both a selected entry and another entry's child is
rejected as ambiguous. A plugin older than this change rejects a projection
carrying `ws`, so install before repointing the source. This capture is the
resolver's dated epic source; the current identity export below is preferred
for every key it covers.
The projection retains the original observation time, source hash and selected
keys; reading it later never makes it live. Exact parent/issue keys supply
historical workflow observations in Portfolio, Board and Graph, and the epic of a
session whose labels name a captured key. The numerator is
captured Jira `done` categories; the coverage denominator is all tasks in each
canonical plan, including missing/unbound tasks. Neither capture coverage nor a
known-child count establishes complete Jira inventory, current completion,
readiness, delivery or epic acceptance. The source's total captured epic count
is provenance, not a completeness promise. Conflicting observations stay Unknown.

### Current Jira identity export

A `jira` source may instead hold a `kontor/epic-identity@1` export: the current
Jira identity of a configured scope and of every key a session label declared
when it was read. It is the resolver's one current epic input, `EpicIdentitySource`,
until the shared work catalog serves the same answers behind it. Collect it
read-only with the same Jira adapter as the responsibility projection below:

```bash
python3 apps/paseo-plugin/scripts/export-epic-identity.py \
  --scope-jql 'project = ASMA AND issuetype = Epic' > /srv/exports/epic-identity.json
```

The script reads the scope with `/search/jql`, then every key the resolver's
labels name on the Paseo agent records under `--paseo-home` (default
`$PASEO_HOME`, else `~/.paseo`; archived records included, read-only) and any
explicit keys, in batches; Jira rejects a batch holding a key it does not
return, and each key of that batch is then read alone with `/issue/{key}`. It
follows parents up to the epic. Each issue keeps its ID, key, type and level,
parent, labels, status, update time and summary with its observation time. The
document records the scope, provenance, coverage (keys declared, found, not
returned, outside the project, or with a parent not read), moved keys and an
`order`; the plugin uses the export with the highest order only. A parent named
by a key Jira now returns under another is that issue, read once. The plugin
refuses a document in which a declared key has no issue, move or not-returned
entry. Coverage does not depend on `ws:` labels, so an epic only Jira knows is covered too. A key
declared after the export is not covered, and Jira answers alike for a deleted
issue and one the account may not read, so a key not returned is never read as
deleted. Nothing is written to Jira, Paseo or disk. A plugin older than this
change rejects the document, so install before configuring it. `--self-check`
runs the offline check on synthetic data.

### My work and assignment (responsibility projection)

Sessions opens in **My work**: every native session on the selected host,
whatever its Jira assignee, epic, task or workstream, narrowed only by the
usual search, state, archive and scope filters. It needs no person and no
projection. My work lists only groups and association choices that hold
sessions here; **All work** shows the same sessions and adds empty workspaces
and plan-only choices.

**Assignment** is a separate filter, **Any assignment** by default.
**Assigned to me** keeps the sessions where the **Working as** person is the
epic assignee, the exact task assignee, or a declared workstream responsible or
participant, each shown with its reason; **Assigned to** names one person;
**Unknown assignment** keeps the sessions whose relation could not be read. An
assignment filter hides groups with none of its sessions.

**Working as** is chosen once from the projection's roster per host and
tracker realm and remembered on this device: in the app's user defaults on
iOS, in the app's local storage on web and desktop. Where the device offers
the plugin no store (Android), or the store fails, the choice lasts the app
session and Filters says so. It holds only the tracker account ID. It is a
viewing choice, not sign-in, and nothing infers it from the host's Jira
credential, the session creator, cwd, titles, model or names. Choosing it
never turns on a filter. While the projection is loading or unavailable it is
kept, never shown as unset; **Forget on this device** removes it. A change of
Working as ends an Assigned to me or Unknown assignment **Show in tree**.
**Clear filters** returns to All work and Any assignment and keeps Working as,
the sort, layout and grouping; **Reset view** returns to Recent, My work, Any
assignment, Current order and the saved layout/grouping, keeping Working as. Layout is an
optional field in the existing version 1 host organization document. Without it
sessions show as a plain list, and a saved grouping is kept for Grouped view. Legacy
Flat grouping reads as a plain list with Desks & workstreams remembered; reading it
does not migrate the stored document. Settings retains its draft/revision
conflict flow and merges layout independently from grouping.

The facts come from one operator-owned file,
`$PASEO_HOME/plugin-config/kontor/responsibility.json`
(`kontor/responsibility@1`, 2 MiB cap), read by the `responsibility.read`
RPC. It is separate from `consumption/data@2` and from the source catalog.
A missing, unreadable, invalid or expired file, an unset Working as and a
person outside the roster leave an assignment filter **not evaluated**, with
the reason and a way back to Any assignment; My work is unaffected. They never
mean "no work". A session whose relation was not read (an epic or task outside
the selection, an assignee field not read, epic sources that disagree, or an
undeclared workstream) has **unknown assignment** and is never counted as
someone else's.

Collect it read-only from explicitly selected epics with asma-cli's Jira
credential helper (importable, or under `$ASMA_ROOT`). Credentials never
enter arguments, the output or logs, and a redirect to another origin is
refused before it is followed:

```bash
python3 apps/paseo-plugin/scripts/collect-responsibility.py ASMA-100 ASMA-200 \
  --workstreams /srv/operator/workstreams.json > /srv/exports/responsibility.json
```

The script reads each epic, its children and their sub-tasks (assignee, issue
type, parent and `ws:` labels). An absent assignee stays absent (not read) and
a null one is unassigned. The output expires after `--ttl-hours` (default 24).
Workstream responsibility exists only in the optional operator declaration;
every account in it is confirmed with a Jira user read:

```json
{"realm":"tracker.example","workstreams":[{"key":"alpha","responsible":["account-b"],"participants":[]}]}
```

Each declared workstream names at least one account, as lists of account ID
strings. Repeated members, empty rosters and an empty declaration are refused.
Undecided workstreams are left out, so they stay unknown. Without a
declaration, every workstream relation is unknown, and Assigned to me matches
only epic and task assignees. `--self-check` runs the offline check on synthetic
data.

**Sort** in Filters keeps **Current order** by default (state order, the saved
arrangement and Role order). **Last changed at**, **Created at** and **Title**
order the entire filtered plain list, or the sessions within each tree group;
groups keep their identity and order.
Missing or invalid times sort last, and ties break on session ID. An explicit
sort ignores the saved session order without rewriting it, and Arrange stays
off until Current order is chosen again.

### Offline qualification without installation

`scripts/host-qualification.mjs` calls the installed host compiler and settings
store directly. It writes bundles/evidence to the chosen output directory and
settings only to a disposable temporary directory. It never connects to a daemon,
installs a plugin or creates native sessions. On macOS, run it with the installed
Paseo Electron helper in `ELECTRON_RUN_AS_NODE=1` mode, supplying the absolute plan
path, evidence directory and Paseo Resources directory. It checks both entries,
Hermes HBC96, real host revision conflicts, reload/restart persistence, invalid
stored-data preservation, unchanged floor hook registrations and the exact plan
export. Native devices, paired-client transport, pointer/touch reorder, keyboard,
text scaling and full installed-host UI behavior remain separate QA gates.

## Client authority boundary

The navigator borrows the selected host's connection through
`getPaseoClient(hostId)`. It receives no Kontor credential, reads no realm
state, and calls no `kontord` API. Client code only reads the native agent
and workspace directories, manages its own display state and calls the host's
`navigation.openAgent`. Verified canonical ASMA issue bindings can open their Jira
page in the device browser. It has no prompt, interrupt, permission, schedule,
workspace-write or workflow-write call. The floor hooks retain their behavior.
The added server handlers accept only configured source IDs and expose bounded,
read-only source data and host-local presentation associations.

Search, filters and scroll offset are in-memory view state for the current
client session. They are navigation preferences, not workflow state, and they
grant no authority. Organization values use the host settings API described above;
they never authorize a filesystem path or a workflow action.

## Capability findings (2026-10-18)

Observed on this workstation:

- Paseo app and daemon/CLI `0.11.4` observed. The plugin development/SDK pin
  was `0.11.4`; the manifest then declared `paseo >= 0.11.4`. Only `0.11.4` was
  runtime-qualified (see the compatibility range below). The SDK client
  contracts used here are identical between `0.11.2` and `0.11.4`.
- The native directory API supports a complete page walk, a subscribed
  `fetch_agents_result`, native `agent_update` upserts/removals and a second
  subscription snapshot after a daemon restart. A disposable-daemon probe
  created a session, observed its title update through the subscription and
  read every page with a `limit: 1` walk.
- `navigation.openAgent` is the supported native open. The `0.11.4` host maps
  it to its own `navigateToAgent`, which resolves the workspace from the agent
  ID and uses `dismissTo`/`POP_TO` to reach the host workspace route. It does not
  push a session route on top of the plugin screen.
- The installed `0.11.4` SDK exports `addComposerPill` and `openScreen`. The
  host renders composer pills with their icon and label and keeps the label on
  compact layouts; exact ordering and overflow among built-in controls stay
  Paseo-owned. When enabled, the plugin adds one **Kontor** pill per live agent that has a
  workspace and no header button. Workspace-less agents retain the sidebar and
  Command Center paths, so composer-only is not universal one-action coverage.
  Native top-left Back remains outside plugin control.
- **Reorder gap:** the plugin SDK exposes no reorder, drag or move primitive,
  and no plugin-safe gesture package. The only supported pointer/touch route is
  React Native's `PanResponder` and responder props from the allowed
  `react-native` module. That is enough to implement touch reorder, but it is
  not a host-managed reorder contract; KN-02 must provide both the gesture and
  the accessible move controls, and KN-03 must qualify them on a physical
  iPhone. No reorder workaround was added to KN-01 because it would change the
  KN-02 acceptance surface.
- The subscription API and complete page walk were exercised against an
  isolated daemon. The host's own plugin compiler bundled `index.client.tsx`
  and `index.server.ts`; the compiled client bundle executed under the host
  module allowlist and registered the screen, sidebar item and Command Center
  item. The host navigation mapping and its `dismissTo`/`POP_TO` route behavior
  were inspected: the plugin screen is popped rather than left under the
  session, so the composer pill, sidebar and Command Center are the return
  paths. Open-by-ID behavior is pinned by unit tests.
- **Compatibility range:** the manifest then declared `paseo >= 0.11.4`. Only
  0.11.4 was runtime-qualified on this workstation. The 0.11.2 SDK client
  contracts were inspected and are identical for the used surface, but 0.11.2
  was not runtime-qualified. The current manifest requires Paseo `>=0.19.1`,
  with no upper version bound; runtime qualifications remain version-specific.
- **Native client bundle:** Paseo evaluates the client bundle with
  `globalThis.eval` on Hermes. The React Native 0.81.5 Hermes compiler (HBC96)
  used by the native app rejects ES6 class syntax, so the client source is
  deliberately class-free. The actual host-compiled client bundle from a
  disposable 0.11.4 host is fetched from the plugin catalog and compiled with
  that Hermes compiler by `scripts/native-bundle-check.mjs`; the closure suite
  runs it. A disposable host compiling the pre-fix `e04fdac5` source reproduces
  `242:24: Invalid expression encountered` at `var SessionDirectory = class {`;
  the fixed bundle compiles with exit 0. Bytecode hashes embed the compilation
  source filename; record each bytecode hash with its compilation path rather
  than as a universal artifact hash.
- **KN-01 device acceptance (2026-10-19).** Igor accepted the mobile and desktop
  device checks for this iteration on candidate `e7006612` (test host
  `srv_tWq3jTzpOlc9`): "mobile check passed" and "desktop checked looks ok too".
  The acceptance covers the device test as performed and does not assert that
  every subcase below was individually instrumented or observed. The later
  code-only lifecycle hardening in `#353`, `#354`, `#357` and the final
  follow-up adds the refresh/dispose guards, their regression tests, the
  acceptance wording, the bounded return-control walk retry, single-flight
  subscriptions, abortable directory walks, a bounded update buffer and the
  archive-scope error handling. Those changes do not alter the accepted
  desktop/iPhone UI path; no new device pass is claimed for them. The
  code-only follow-up `364f5e83` adds the partial-read labeling and host-switch
  view restoration with focused unit tests; it also has no new device pass. This
  candidate still does not claim saved-view restoration or full B1, and KN-03
  does not substitute for the KN-01 checks. The procedure and evidence checklist are recorded below.

### Desktop and iPhone acceptance procedure

The device checks were accepted for revision `e7006612` on 2026-10-19; see the
acceptance note above. The procedure runs only in the authorized
installation/device window; browser screenshots alone do not satisfy the desktop
or iPhone check. Checklist items below stay unchecked unless the device session
recorded that specific evidence.

Record before starting:

- Paseo desktop app version and iPhone app version.
- Daemon/CLI version (`paseo --version`, `paseo status --json`).
- Plugin revision: repository commit and the installed plugin identity and
  revision (`paseo plugin ls --json`).
- Selected host `serverId`/label, `KONTOR_PLUGIN_MCP=off`, and `kontord`
  stopped or unavailable.
- Inventory count and pages read from the screen header; the footer says
  complete or partial for the last walk.
- Two sessions that share the same title but have different native IDs and
  distinct workspace/cwd context. Each row shows its native ID, so the pair is
  distinguishable without relying on the title.

On each device first confirm that the Kontor chip starts off, then enable
**More → Settings → Composer chips → Kontor** for the following checks.

Desktop steps:

1. Open **Kontor** and record the host, archive scope, count and pages read.
2. Type a unique search term; select a state filter, the attention filter and a
   scroll position deep enough that the target row is not initially visible.
3. Record the native ID shown in the first duplicate-title row, then open that
   row. In the host session, use the tab menu **Copy agent id** and compare it
   with the recorded row ID; confirm it is not merely the same title.
4. Confirm the session's composer control row shows the **← Kontor** pill.
   Press it and confirm the Kontor screen opens on the same host with the
   search text, filter selection, expansion, scroll position and target row
   preserved. Also verify the sidebar entry and the global **Open Kontor**
   Command Center item return to the same screen.
5. Open the second duplicate-title row and confirm both its visible native ID
   and the host-copied agent ID are the distinct second ID.
6. In an authorized controlled/disposable check, remove the target session and
   confirm a recoverable “no longer available” state rather than opening another
   session by name.
7. In an authorized controlled/disposable check, disconnect and reconnect the
   host. Confirm the rows first show stale/not-live, then a complete reconciled
   inventory with no missing or duplicated rows.
8. Under **Settings → Sidebar → Sidebar view**, select **Kontor**, open a row,
   and confirm the sidebar stays beside the session at desktop width. Repeat at
   phone width in the drawer. Switching the Kontor header row off keeps the
   composer pill.
9. With two connected servers that both run Kontor, open a session on each and
   confirm that both show the **← Kontor** pill.

iPhone steps:

1. Repeat the desktop steps on the actual iPhone app.
2. Check keyboard behavior, row touch targets, safe-area clearance, long titles
   and the compact layout.
3. Confirm the visible row ID matches the host-copied agent ID for both
   duplicate-title sessions. Confirm the **← Kontor** pill is visible in the
   native composer control row with an adequate touch target; pressing it
   preserves search, filter, expansion and position. Repeat the sidebar and
   Command Center return checks.

Evidence checklist:

- [ ] Desktop app version, iPhone app version, daemon/CLI version.
- [ ] Plugin commit and installed plugin identity/revision.
- [ ] Host ID/label, `KONTOR_PLUGIN_MCP=off`, `kontord` unavailable.
- [ ] Inventory count and pages read; no first-page-only count.
- [ ] Duplicate-title pair with both native IDs.
- [ ] Row native ID matches the host-copied agent ID on desktop.
- [ ] Row native ID matches the host-copied agent ID on iPhone.
- [ ] **← Kontor** composer pill is visible, labelled and tappable on desktop.
- [ ] **← Kontor** composer pill is visible, labelled and tappable on iPhone.
- [ ] Pill, sidebar and Command Center returns preserve search, filter,
      expansion and scroll position on desktop.
- [ ] Pill, sidebar and Command Center returns preserve search, filter,
      expansion and scroll position on iPhone.
- [ ] Kontor is selected as the sidebar view on desktop and phone; opening a
      row keeps it beside the session at desktop width and in the phone drawer.
- [ ] The **← Kontor** pill shows in a session opened from the view, with the
      Kontor header row on and off.
- [ ] A pending permission shows **Needs input** with an amber indicator and is
      included in the attention filter; after resolution/cancel it clears.
- [ ] On compact layouts the full toolbar collapses on deliberate downward
      scroll and reveals on a short reverse scroll or Search/Filters without a
      blank gap or visible row jump.
- [ ] The Filters button has a chevron, active count, 40 px height and a
      separate Clear filters control (in the work line on compact).
- [ ] Missing-session and reconnect cases use controlled/disposable data only.
- [x] Desktop pass/fail, iPhone pass/fail, tester and timestamp: desktop pass,
      iPhone pass, Igor, 2026-10-19 (candidate `e7006612`, test host
      `srv_tWq3jTzpOlc9`). The remaining items were not individually recorded.

## Hooks

| Hook | Behaviour |
| --- | --- |
| `before("agent.create")` | Adds one stable system-prompt line and the `kontor-observer` MCP server at **observer** authority. A server already named `kontor` is preserved, so Kontor-composed seats are untouched. |
| `before("agent.session_open")` | Reads the session's own labels from the local daemon and sets `KONTOR_SEAT` from the keys Kontor actually writes (`kontor.seat_binding_id`, `kontor.role_slot_id`, or `kontor.agent-run`), or `KONTOR_SEAT=unbound`. A failed or slow read sets `KONTOR_SEAT=unresolved`. The key is rewritten on every open, so an old seat never survives a resume. It never blocks the open. |
| `before("workspace.create")` | Placement guard. Scope comes from the client-reported caller (`callerAgentId`, top-level in 0.16.2 or on the initial agent), read back natively: its own workspace and project. The 0.17.4 CLI copies that id from its own `PASEO_AGENT_ID`, and the daemon passes it on unchanged and checks only that the agent exists, so a process that sets another live agent's id gets that agent's scope (the borrowed-caller residual below). A caller in a desk or epic project, or one whose labels or whose initial agent's labels claim workflow work, is held to its own project. Only an SDK request carries an initial agent: the 0.17.4 CLI sends none on `workspace.create`, so a CLI request is classified by its caller alone. Nothing widens that: no source the hook can read proves a desk caller's assignment to an epic (an `epic` label, a key's syntax or a project's name is not one), so a desk caller cannot place into an epic project through a guarded route. A caller with a Kontor binding is held to that binding, which must name the workspace it runs in, and a binding holds only when the bound workspace reads back with a checkout directory equal to `kontor.worktree`. A caller without a binding is held to its project and refused there too: no source the hook can read names its target checkout, and a matching project is not evidence of it, so a guarded workflow creation needs a Kontor binding that names its target checkout, read back natively: the caller's own, or the requested initial agent's, in which case an unbound caller's project must still match (B-5, AUD-B-R10-01). That binding is client-reported: its readback proves the checkout exists, not that the requester is assigned to it (the copied-binding row below). Without one it is a refused capability; the caller's own directory is not that evidence. For a caller in a desk or epic project the scope comes from that native placement, so removing its labels does not remove it; a caller anywhere else is in scope only through a workflow claim on its own labels or on the requested initial agent's labels: its request becomes unguarded only when neither the caller nor the requested initial agent keeps a workflow claim and no other independently known scope applies (the residual below). Labels alone never widen a scope beyond the caller's project. An unreadable caller is refused. With no caller, a Kontor binding on the initial agent is enforced and any other workflow claim is refused. A request with no caller and no workflow claim, and a request from a caller outside any desk or epic project when neither the caller nor the requested initial agent keeps a workflow claim and no other independently known scope applies, are unclassified: the host gives no provenance that tells them from an operator's request, so they are left unguarded, which is an unsupported case, not operator work. Every scope also requires a directory source (no worktree creation) with an explicit `projectId` and an absolute path outside Paseo's own worktree root and, when placement roots are configured, inside one of them. |
| `on("workspace.created")` | Placement detection. Reads the created workspace and logs one `kontor.placement.detected` line when it is a git project rooted at a linked worktree or a directory under Paseo's own worktree root. It never archives, renames or moves anything. |

The plugin registers the first two hooks unless the operator turns the floor
off with `floor.json` (see [Installation mode](#installation-mode-floorjson)).
The placement guard and detection are registered whatever the floor, and each
creation reads `placement.json` (see [Placement switch](#placement-switch-placementjson)).
While creation is enabled, `agent.open.before` attaches `propose_chat_topic`
and `set_chat_key` to interactive LSA chats with no `epic`, `ticket` or `task`
label, and both `offer_new_lsa` and `archive_finished_roles` to interactive LSA chats
with or without a key. A lead can archive its own finished direct roles by exact
session IDs, individually or together. Each must be an inactive leaf with no
queued work, pending permissions or scheduled wakes. Fleet must confirm verified
closure, or no assignment for a readiness-only role with a settled ready reply.
Blocked roles stay visible. Each outcome is recorded separately from manual
reviews. Archive preserves history and does not close a Goal or approve work.
Each eligible open adds the free-form and Goal instructions, including
when a previous chat reopens. A running turn keeps its existing instructions.
Only chats with the rename tool receive the naming rule. The topic tool
uses the configured Paseo CLI to name the conversation. `set_chat_key` runs the installed `asma` executable's `session key` command
with the tool context's agent id, optionally with `correct` when the person says
an existing key is wrong, inside the title lock and with a time limit; it returns
the command's line. After any successful turn, including one started by an agent
notice and one with more than 200 rows after its user message, an offer appears
on the timeline as a card with **Open now** and **Keep it here**; it opens at the
host setting **Separate-work time** (`topic-offer` `waitMinutes`, default 10, 0
means click only) unless the person chooses, or at once when the chat passes
`now: true` after the person told it to work on its own. The automatic-open brake
still stops the fourth automatic open from one source chat in 24 hours and
requires a person to write in a chat that Kontor opened. Opening uses the source
chat's provider, model, effort and permission mode, never wider; a keyed offer
sets the key on the new lead through `asma session key` and reports a key
failure on the card. An existing lead for the key receives the summary as a
queued message instead, and
**Bring back here** queues the new lead's last answer to the source as an
Automatic Kontor notice that names the new chat, says the answer is
information, not a new goal, task or approval, and asks the source to keep its
goal, name and Jira key; it does not count as a person's message for the
automatic-open brake, and archives the new lead only after that send is
confirmed. It selects the answer only from a complete canonical lead tail (no
error, gap, reset, stale cursor or newer entries) and otherwise leaves both
chats open for retry. Before sending it writes a minimal temporary pending flag
(no answer text) in the local offer result. A send exception is treated as
uncertain delivery and a restart does not itself check or resend: each next
Bring back here click checks the source's canonical timeline for the offer's
fixed message id, never resends, explains the uncertainty, and keeps both chats
and the retry actions until the message is visible; then it reconciles and
archives without resending. An empty clean
timeline does not prove a refusal and there is no automatic resend or polling:
if the message never appears, the safe unresolved-delivery limit is to leave
both chats open for a person to resolve. The pending flag is removed when
delivery is confirmed; while it is present, recovery stays on this plugin
version or newer because older strict result readers cannot read the pending
result. A timer-started creation refusal
that left no creation record retries once a minute at most ten times and shows
the retry time until they are used up; a click keeps its answer and can try
again, and a stored refused record gets a fresh creation id written before the
next click creates. Keeping it here clears a planned retry. The card shows the
offer's Jira key and puts a failed key, a still-working reason and a planned
retry on their own line. The bot does not rename, start or archive a native
session directly.

For an opening provider switch, Kontor reads earlier pages only as needed
to confirm that every user message came after the switch on the current
provider. It checks new rows again when the turn ends. The history must
be continuous across cursors, with a stable session, epoch, provider,
projection and switch marker. The scan stops at 100 pages of 200 rows.
A later provider switch, an incomplete history or a changed view withholds
the offer. An uncertain delivery check also blocks a repeat handoff.

The navigator adds the
Kontor screen, sidebar row, the **Open Kontor** and **Back to Kontor** Command
Center commands and the per-agent **← Kontor** composer pill described above.

## Kontor placement

A seat with any `kontor.*` label may register an existing directory only inside
its own binding: the native project its own workspace belongs to and the
canonical worktree named by its `kontor.worktree` label. The binding is read
from the seat's `kontor.workspace_id` and `kontor.worktree` labels plus a
read-only Paseo workspace read. That read must return the workspace's project
and a checkout directory equal to `kontor.worktree`. A workspace that reads back
without a checkout directory resolves no binding, and the seat is refused: the
label never stands in for the native readback.

Kontor never binds a Paseo-direct seat (`orchestration=paseo` or
`paseo-direct` without a `kontor.*` label). The guard holds that seat to its own
native project, read back from the caller. It admits the creation only when
the request's initial agent carries a Kontor binding that reads back natively
and names the requested checkout in that project (AUD-B-R10-01). Otherwise it
refuses: no other source the hook can read names the seat's target checkout,
and a matching project is not evidence of it (B-5). A guarded workspace creation
by an unbound Paseo-direct caller without that binding is therefore a refused
capability. The missing evidence is a qualified Kontor binding, on the caller or
on the requested initial agent: one issued for that checkout by the owning
assignment of the seat it labels, and read back natively with that checkout. The
remedy is for the owning workflow to reconcile the seat's assigned target and its
qualified binding. The native readback validates the named checkout; it does not
authenticate an owning assignment. Labels copied from another workspace do not
establish assignment authority, even though this route can accept them (B2-1,
the copied-binding row below). The caller's own directory is not that evidence, since it
need not be the checkout the new workspace is for. An unguarded route is not a
supported way around the refusal. A seat that carries both label sets gets the
full binding enforcement.

Every guarded seat is refused for:

- a Paseo-owned worktree source (`kind: "worktree"`);
- a directory without an explicit `projectId` (Paseo would infer a project);
- a relative directory path;
- a directory inside Paseo's own `~/.paseo/worktrees` root;
- a directory outside `KONTOR_PLUGIN_PLACEMENT_ROOTS`, when configured;
- a target checkout no Kontor binding names, the caller's or the requested
  initial agent's: an unbound seat is refused in its own project too (B-5).

A seat with a `kontor.*` label is additionally refused for:

- a project other than the seat binding's native project;
- a directory other than the seat binding's canonical worktree;
- an unresolved binding.

The plugin resolves the binding read-only and holds no Kontor write credential;
`kontord` still owns the native binding and readback.

## Authority

The composed `kontor-mcp` server always runs at `--credential-tier observer`.
The tier is not configurable. The plugin names the realm state root but never
reads `credentials.json`, never receives `KONTOR_AUTH`, and never writes to
`kontord`. `test/security.test.ts` pins that boundary.

The `kontor.status` RPC reports two separate facts and the time it checked.
`composition` is configuration: whether `agent.create` gives new agents the
`kontor-observer` MCP (`composed`, `mcp-off`, or `floor-off`, which wins).
`observation` is what the realm answered: `ready`, `unavailable` (no usable
answer), `refused`, or `unknown`. A missing command, credential or realm, a
start failure, a timeout or an unexpected answer is `unknown`, never "no realm"
or "not enabled". Only `kontor_realm_get`'s own 2xx answer naming a realm is
`ready`; a completed handshake is not, and `refused` is that tool's own non-2xx
answer. The probe takes exactly one `initialize` response, then one
`kontor_realm_get` response, in order. A frame that is not JSON-RPC, an error, a
duplicate, an early or unrequested response, or another tool's document ends it
as `unknown`, and nothing is sent after the answer. The child's own
notifications are skipped.

On request, at most once per 30 seconds for one configuration, the server starts
the configured `kontor-mcp` with the arguments `agent.create` composes (state
root, observer tier, serve profile) and no fallback, and calls the one observer
tool `kontor_realm_get`. The child gets only `PATH` and `HOME`, its standard
error is never read, and it is killed after the answer, 64 KiB of output
(counted in bytes before decoding), 5 seconds or the worker's stop. With `KONTOR_PLUGIN_MCP=off` nothing is started.
The RPC is registered whatever `floor.json` says, and nothing else waits for it:
Sessions, Paseo-direct work and the hooks work the same without a realm.

On every view except Sessions, the Kontor screen shows a status banner: a plain
title, the check time and an info button whose details, opened by tap or
keyboard, explain the composition. Only `ready` says `Kontor connected`, and only
`ready` with `floor-off` adds `Navigation-only mode`; `mcp-off` says
`Kontor not checked`, with no time. Each place that names a governed
feature says it is not shown here and gives the same observation. An offline
host, an unread status or a failed read shows `unknown`, with no mode or time. The native host status is never changed.

## Install and uninstall

Install and upgrade with one command per project. It needs the project's
selected config folder and every desk's Paseo project id (the `projectId` from
`paseo workspace ls --json`). No registry is involved:

```bash
node /path/to/asma-rs-kontor/apps/paseo-plugin/scripts/install.mjs \
  --config-dir "$CONFIG" --paseo-project <paseo project id>
paseo plugin ls --json
```

`install.mjs` runs three steps in order and prints one JSON document:

1. **Plan, writing nothing.**
   - It classifies `packs/session-prompts.yml` as absent, the shipped default,
     an unchanged earlier default, or custom content.
   - It validates whatever would be activated, verifies the project's retained
     activation, and checks that no named Paseo project is bound to another
     project.
   - `packs/`, `orchestration/` and the state directories must be real
     directories inside their folder, not symlinks, even when the file is
     still absent.
   - It reads `paseo plugin ls`. A `kontor` plugin configured from another
     directory refuses: run the installer of that directory, or remove that
     plugin first.
   - Any refusal stops here, with nothing installed or changed.
2. **Install the plugin** through the supported path:
   `paseo plugin install <this directory> --json --home <Paseo home>`. Paseo
   refuses a second install of a configured id, so a `kontor` plugin already
   configured from this directory is upgraded with
   `paseo plugin reload kontor --json --home <Paseo home>` instead. Either
   answer counts only when it reports `kontor` as `running` with no error:
   Paseo can report a plugin that did not start in otherwise successful JSON.
3. **Apply the plan** to the session prompts. It first checks again that the
   folder has not moved and that its fixed paths are still inside it.
   - **Absent file.** It is created owner-only (`0600`, and `packs/` as `0700`
     when it is new) from the compiled-in default. Any custom `role_prompts`
     in the operational domain move into `governed`.
   - **Earlier shipped default, unchanged.** It is refreshed to the current
     default, keeping its file permissions.
   - **Activation.** Shipped content is activated while the project has no
     custom activation. Custom content is never rewritten. It is activated
     only with `--revision`, using the revision that
     `session-prompts.mjs preview` printed after your review. Until then
     `install.mjs` reports it as pending.
   - **Bindings.** The Paseo projects are bound to the folder's
     `project.key`.

Rerun the same command after every upgrade. It keeps custom files, the active
revision and existing bindings.

When an update changes the text of a chat tool, OpenCode lead chats that are already loaded keep the old text and block new ones with 'Conflicting Paseo tool definition'. Reload the idle OpenCode lead chats after the update.

- **State.** The prompts state lives under
  `<Paseo home>/plugin-state/kontor/session-prompts-v1/`. The Paseo home is
  `--paseo-home`, else `$PASEO_HOME`, else `~/.paseo`.
- **Failure.** Exit code 1 means the run was refused or failed. The JSON names
  the stage:
  - `plan` means nothing was installed or changed.
  - `plugin-install` means the prompts were not changed, including when Paseo
    reported the plugin as not running.
  - `session-prompts` means the plugin was installed; fix the problem and
    rerun.

**Remaining boundary.** Running `paseo plugin install` on its own still
installs only the plugin. Until `install.mjs` binds a Paseo project, that
project's new sessions use the compiled-in default. `session-prompts.mjs status`
shows what each Paseo project uses. Editing, preview, activation, rollback and
governed projection are described in
[Session prompts](../../_docs/CONFIGURATION.md#session-prompts-packssession-promptsyml).

**Rolling back to the 664a5e72 plugin.** That plugin does not read the
session-prompts state, so the state can stay in place. It ignores the
`persona.revision` pin and always sends its own compiled handoff and bootstrap
messages. On takeover:
- It recognizes desk-chat and ad hoc sessions whose role-card hash matches its
  own (`kontor-lsa-chat@7b53a381ef0b`, `kontor-lsa-adhoc@02a97a78d109`) and
  reissues them with its compiled role card and messages. A session issued
  from the shipped default gets the same text. Messages that an activated
  revision customized are lost, even when its role card is unchanged.
- It refuses, with no effects, sessions started here from a ticket, an epic or
  a project chat, and any session whose role card differs from its compiled
  template.
- It cannot read a promotion record this plugin wrote, because the record's
  persona carries a `revision` field it does not accept. Once one exists, it
  refuses every takeover and every promotion on the host, with no effects.
  Do not edit or delete promotion state by hand; reinstall this plugin to
  recover.

Until this plugin writes a promotion record, keep the sessions it would refuse
or reissue differently on this plugin, or complete a verified handoff, before
rolling back. Once this plugin has written a promotion record, no handoff makes
the downgrade safe: recovery is forward only, by reinstalling this plugin. To
undo a prompt change, use the session-prompts rollback on this plugin, described
in [Session prompts](../../_docs/CONFIGURATION.md#session-prompts-packssession-promptsyml);
it is separate from a plugin downgrade.

Uninstall stops the plugin and returns Paseo to its previous behaviour:

```bash
paseo plugin remove kontor --json
paseo plugin ls --json
```

The isolated closure suite never touches the live daemon or `~/.paseo`:

```bash
apps/paseo-plugin/scripts/closure-suite.sh
```

It starts a disposable daemon home on a free loopback port with
`KONTOR_PLUGIN_MCP=off`, installs the plugin from this directory, proves the
native session subscription and complete page walk against that daemon, proves
the guard and the interactive path, requires the guard to refuse
`paseo workspace create` and `paseo run --new-workspace` from a labelled seat's
environment (the suite fails if either creates a workspace), removes the
plugin, and proves the refused create succeeds again. No `kontord` process or Kontor credential is present.

### Windows hosts

The plugin installer (`install.mjs`), `session-prompts.mjs` and selected
config-folder/session-prompt loading are supported natively on Windows with
Node, without WSL2 or `kontord`; `kontord` and the `kontor` CLI run only
through WSL2, and `scripts/pack.py` is not qualified natively on Windows and
should run in WSL2. Select the config folder explicitly with an absolute
Windows `--config-dir` path or `KONTOR_CONFIG_DIR`, set as a user environment
variable before restarting Paseo when the plugin needs its project identity.
See [Windows hosts](../../_docs/SETUP-A-PROJECT.md#windows-hosts) for the full
procedure and selection rules.

Other plugin paths are outside this fix and need follow-up before claiming
full plugin qualification: `server/codex-usage.ts` and
`server/claude-usage.ts` compare path `lstat` dev/ino with opened handle
`fstat`, and `server/project-identity.ts` loses `O_NOFOLLOW` where the flag is
undefined.

Windows limits are fail-closed:

- YAML must use LF; a Git for Windows CRLF checkout is refused. The repository
  `.gitattributes` enforces LF for tracked YAML, and a config folder needs the
  same.
- The installer uses the desktop app at
  `%LOCALAPPDATA%\Programs\Paseo\Paseo.exe` by default. When Paseo is
  installed elsewhere, pass `--paseo-command <absolute path to Paseo.exe>`; a
  `.cmd`/`.ps1` shim cannot be started, and never use `shell: true`.
- Scoped-permission goals and pinned dispositions require POSIX uid and file
  modes and fail closed (`invalid`, `registered: false`).
- Owner-only mode bits do nothing on Windows; privacy comes from the profile
  ACL.
- A transient `EPERM`/`EBUSY` rename failure from antivirus or an indexer can
  refuse a write without corruption; rerun the operation.

Do not share one config folder or Paseo home between WSL2 and Windows. See the
[Windows support decision](../../_docs/decisions/2026-12-22-17-08-decision-windows-support.md#DEC-01).

### Running without kontord

The navigator does not need the observer MCP. Start the daemon with the
existing switch:

```bash
KONTOR_PLUGIN_MCP=off paseo daemon start --home ~/.paseo
```

The hooks and placement guard stay active; only the composed MCP server is
skipped. To run the navigator without the hooks, use the installation mode
below instead. Open **Kontor** from the plugin sidebar. To check the installed
revision and the host's scope, use the header line in the screen (host label,
archive scope, session count and pages read).

### Using the screen

1. Open **Kontor** in the plugin sidebar. The header shows the selected host,
   archive scope, session count and whether the directory is live, stale or
   unavailable.
2. Type in the search field to match the full session title, workspace,
   project, cwd or recognized epic/workstream/PR/ticket labels. Use the state
   tiles for native state, attention and archived sessions, and **Filters** for the rest.
3. Select a row to open that exact native session. In 0.11.4 the host reaches
   the workspace route with `dismissTo`/`POP_TO`, so return with the **← Kontor**
   composer pill, the persistent sidebar entry, the global **Open Kontor**
   Command Center item or the session's **Back to Kontor** command; native back
   does not keep the plugin screen underneath
   the session. The host-scoped view store is used on return; physical
   restoration on this candidate is not claimed and remains a pending check.
4. If the host disconnects, the rows stay visible with a stale banner. Retry or
   wait for reconnect; the next subscription snapshot reconciles every page
   before the screen reports **Live** again.
5. The notices at the top (source, navigation, settings and unconfirmed
   archives) form one tray with a **Hide notices** button. Hidden notices leave
   one status button at the start of the toolbar row (in the count row before **Tree
   view** on compact, and where the tray was on compact **Filters**) that names them and shows the tray again. Hiding runs nothing
   and resolves nothing; any new or changed notice opens the tray again, and so
   does a notice that returns after a completed read reported it gone, while one
   that stays present stays hidden. Hidden source, navigation and settings
   notices are kept for the view until the app restarts. A hidden archive is
   remembered per host on this device (iOS user defaults; web and desktop local
   storage) by its exact review, session and state, so a changed state shows
   again; it is forgotten only after a complete read no longer lists it. Without
   a device store (Android) or when the store fails, hiding lasts this app
   session and the review sheet says so. Escape hides the tray
   while focus is in it.
6. The archive notice is one line: a single archive names its session and
   state, several are counted. Each is classified from its own archive review,
   read by exact ID: **Archive result unknown** (the request was sent and the
   host has not confirmed it archived), **Archived · runtime stop not
   confirmed**, or **Couldn't check** (the host or that review could not be
   read). Blocked and preflight outcomes stay in the bulk review.
   **Review archive** opens one sheet listing every unresolved archive with a
   plain reason, when it was last checked and what the host reported. **Refresh
   status** reads that exact session again and reports checking, unchanged,
   changed, confirmed (the notice clears) or couldn't check; it never sends
   another archive request. **Open session** opens the exact ID that read
   confirmed. IDs and the host's full messages stay in **Technical details**.
   Nothing refreshes on reconnect or a timer.

## Configuration

All values are optional and read from the daemon environment:

| Variable | Default | Meaning |
| --- | --- | --- |
| `KONTOR_PLUGIN_STATE_ROOT` | `~/.local/state/kontor/asma` | State root argument passed to `kontor-mcp`. |
| `KONTOR_PLUGIN_MCP_COMMAND` | `kontor-mcp` | Command used for the composed server. |
| `KONTOR_PLUGIN_CLI_COMMAND` | `kontor` | Local fleet selection command for New chat fallback and native takeover (`fleet-policy-resolve`); the Fleet page runs `kontor-fleet` beside it. |
| `KONTOR_PLUGIN_ASMA_COMMAND` | none | Absolute installed `asma` executable for Jira and plan-export reads and the chat-key command. When absent, the plugin resolves `~/.local/bin/asma`, the configured workspace's `.venv/bin/asma`, and standard absolute install locations; it never runs a shell or a caller-supplied command. |
| `KONTOR_PLUGIN_PASEO_COMMAND` | `paseo`; on Windows, the running desktop `Paseo.exe` | Installed public Paseo CLI used for naming a new chat, the archived-session title and the bounded exact-source stop. On Windows these need the Paseo desktop app, because a `.cmd`/`.ps1` shim cannot be started; set the absolute path to `Paseo.exe` when the daemon does not run from it. |
| `KONTOR_PLUGIN_PASEO_HOME` | `PASEO_HOME`, else none | Optional `--home` passed to that public CLI, which takes one daemon selector, so the home wins over the host; never from a review or UI caller. |
| `KONTOR_PLUGIN_PASEO_HOST` | `daemon.listen` from `<Paseo home>/config.json` when it is `host:port` (every all-zero IPv4/IPv6 wildcard spelling mapped to loopback), else none | Optional `--host` passed to that public CLI only when no Paseo home is configured (the CLI refuses `--home` with `--host`), and always the paired host connection for the complete schedule inventory; required for live wake proof when `schedules.forAgent` is absent. The variable always wins; the Paseo home is the configured one, else `~/.paseo`; a socket or unreadable listen leaves none. Never read from a review or UI caller. |
| `KONTOR_PLUGIN_MCP` | on | `off` skips the MCP server; the hooks and guard stay active. |
| `KONTOR_PLUGIN_SERVE_PROFILE` | none | Optional `--serve-profile` narrowing. |
| `KONTOR_PLUGIN_PLACEMENT_ROOTS` | none | Comma-separated extra containment roots. |
| `KONTOR_PLUGIN_LABEL_TIMEOUT_MS` | `2000` | Label-read budget before failing open. |

### Installation mode (floor.json)

The two seat hooks above (`agent.create` and `agent.session_open`) are the
floor. An operator can install the navigator without them by writing `$PASEO_HOME/plugin-config/kontor/floor.json` (default
`~/.paseo/plugin-config/kontor/floor.json`) with owner-only permissions, then
installing or reloading the plugin:

```bash
mkdir -p ~/.paseo/plugin-config/kontor
(umask 077 && printf '{"floor":"off"}\n' > ~/.paseo/plugin-config/kontor/floor.json)
chmod 600 ~/.paseo/plugin-config/kontor/floor.json
paseo plugin reload kontor
paseo plugin logs kontor --json
```

The server reads the file once when the plugin worker starts. A supported
`paseo plugin install` or `paseo plugin reload` starts a new worker, which reads
it again; there is no live toggle and no daemon restart. The plugin never
writes, removes or watches the file, and no client, RPC or plugin setting
changes it. The daemon environment is not read for this switch.

| `floor.json` | Floor | Worker log |
| --- | --- | --- |
| absent | on | mode line, reason `not-configured` |
| exactly `{"floor":"on"}` | on | mode line, reason `explicit-on` |
| exactly `{"floor":"off"}` | **off** | mode line, reason `explicit-off` |
| anything else | on | mode line, reason `invalid`, plus the invalid-value diagnostic |

- "Exactly" is judged on the parsed JSON. Formatting whitespace around tokens
  is allowed, so a pretty-printed file is valid. Whitespace inside the value is
  not, nor is any other spelling (`OFF`, `false`, `0`), type, key, a repeated
  `floor` member, a non-regular file or a file over 2 MiB.
- A file that is present but cannot be opened, read or closed also keeps the
  floor on, with the diagnostic. A failed close counts even when the bytes read
  say off.
- When the file is off, neither `agent.create` nor `agent.session_open` is
  registered. New agents get no system-prompt line and no `kontor-observer`
  server, and opened sessions get no `KONTOR_SEAT`. Workspace creation is
  guarded only when `placement.json` says on; absent, it follows the floor, so
  off leaves it unguarded. The navigator, settings and read-only pages work as
  before, and existing sessions, workspaces and labels are not changed. An agent
  created while the floor was on keeps the `kontor-observer` server and prompt
  line stored in its config, so its session still starts with them when it is
  reopened while off; it just gets no `KONTOR_SEAT`.
- Off wins over `KONTOR_PLUGIN_MCP`. `KONTOR_PLUGIN_MCP=off` alone still keeps
  both seat hooks.
- The mode line goes to stdout and the invalid-value diagnostic to stderr. Each
  is one JSON line, `{"event":"kontor.floor.mode","floor":"enabled"|"disabled",
  "reason":…,"file":…}` and `{"event":"kontor.floor.invalid","floor":"enabled",
  "file":…,"error":…}`. Read the installed state from `paseo plugin logs kontor
  --json` while the plugin is running. The host keeps the last 500 entries.
  The mode line reports the mode the worker started in; which hooks the host
  routes is checked separately.
- To turn the floor back on, remove the file or set it to `on`, then reload.
- Releases before this switch ignore `floor.json`, so their floor is always on.
  Rolling back to one with the file in place is not a way to keep the floor
  off. To stop the hooks on such a release, disable the plugin
  (`paseo plugin disable kontor`); its settings and native sessions stay.

### Placement switch (placement.json)

`$PASEO_HOME/plugin-config/kontor/placement.json` turns the placement guard and
detection on or off without touching the floor. Unlike `floor.json`, it is read
on every workspace creation, so a change takes effect on the next creation with
no reload. The plugin never writes it.

| `placement.json` | Placement | Worker log |
| --- | --- | --- |
| absent | follows the floor read at start | mode line, reason `not-configured` |
| exactly `{"placement":"on"}` | enforced | mode line, reason `explicit-on` |
| exactly `{"placement":"off"}` | **off** | mode line, reason `explicit-off` |
| anything else | enforced | mode line, reason `invalid`, with the error |

The value rules are the same as `floor.json`'s. The mode line,
`{"event":"kontor.placement.mode","placement":"enforced"|"off","reason":…,"file":…}`,
goes to stdout once at start and again whenever the mode changes. When off, every
creation is left untouched and nothing is detected.

The guard and the detector run in the kontor plugin worker, and the host calls
them only while that worker is loaded (Paseo 0.17.4
`server/plugins/runtime.js:470-481`, 84b8336a). A stop or reload
(`:243-252`), an exit (`:1217-1226`) or a failed start (`:203-218`) leaves it
out of the running set. Until it is loaded again, every creation is unguarded
and undetected, whatever `placement.json` says, and the worker writes no mode
line about it. The plugin status shows it: `paseo plugin ls --json` reports
kontor `failed` instead of `running` (`plugins/index.js:15-19`, 18f7841c), and
the host adds its own stop, exit or load-failure line to the plugin log. Monitor
that status; the mode line alone does not show it.

The hook is registered whatever the floor and the switch, so the host waits for
this worker's answer on every workspace creation, even with placement off. A
worker that does not answer within the host's 30 s request timeout fails that
creation (`runtime.js:16`, `:150-158`, `:682-704`). A worker that is stopped or
exits fails the creations it has not answered yet (`:249`, `:1224`). Any hook
failure fails the creation (`:503-508`).

Activation, with the floor off:

1. Install this build with `placement.json` absent. Placement follows the floor,
   so the guard leaves every creation untouched; the hook coupling above still
   applies. Read back `paseo plugin ls --json`, with kontor `running`, and the
   worker's mode line: `placement: "off"`, reason `not-configured`, with the
   expected file.
2. Write `{"placement":"on"}` with owner-only permissions. Read back the
   mode line, `placement: "enforced"`, reason `explicit-on`, and kontor still
   `running`. The next creation is guarded while the worker stays loaded.
3. Rollback: write `{"placement":"off"}` (or remove the file while the floor is
   off). The next creation is untouched; no reload or reinstall.

`scripts/placement-qualification.mjs` runs each route before (absent), after
(on) and on rollback (off) against a disposable daemon in a temporary home on a
free port, with synthetic desk and epic projects and agents that never get a
prompt. With placement on, it also drives the stock summary helper's creation
call for two jobs, with the generator's own fields and per-job `cwd` but no
prompt, so no model turn runs. Each job must still be created; the project and
workspace each one adds are recorded as the open summary-route gap below, not
as correct placement. It records the candidate head and base, the installed
plugin, the Paseo release and the app archive hash, archives every agent and
workspace it made, stops the daemon and removes the home.

It runs only inside a no-live-provider envelope, which it builds itself and
checks before it starts anything (macOS, `sandbox-exec`):

- Every child gets an explicit environment: an isolated OS `HOME`, XDG roots
  and `TMPDIR` in a new directory, and nothing else from the caller's
  environment. Provider config roots and executable overrides (for example
  `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `PI_COMMAND`) are therefore unset and fall
  back under that `HOME` and `PATH`. The isolated daemon config holds no
  provider setting.
- `PATH` is a directory of stubs, then the system directories only. Each
  provider executable the installed Paseo can launch has a stub that answers
  `--version` and refuses anything else. `security`, which the Claude usage
  source bundled with Paseo 0.17 uses to read the Keychain, is always refused.
  Every stub call is logged in the report.
- A sandbox refuses every connection that is not loopback.

If any part is missing, it refuses with "the no-live-provider envelope is not
in place" and starts nothing. `--paseo <cli>` names the Paseo CLI to qualify;
`--envelope-only` checks the envelope and stops.

The harness builds and checks its stubs from the same lists, so a name dropped
from them would pass that check. The required set, traced in Paseo 0.17.4 as
the 13 provider executables and `security`, is therefore pinned separately in
`test/placement-qualification-envelope.test.ts`, which fails when the lists,
the stub builder or the check no longer cover it. It also pins, in the
harness's active code, the stub template (a provider answers `--version` alone;
every other call is logged and refused), the environment allow-list, and the
environment, `HOME`, sandbox-witness and network checks. Not covered: an exit
by other means (an alias of `process.exit`, a signal, a hang), a change to
`faults` itself, and the `boxEnv` and `sandbox` builders, which the outer run
and the checks share.

Before the floor, or `placement.json`, is turned on for the live host:

- this build is installed, `paseo plugin ls --json` shows kontor `running`, and
  its placement mode line reads back from the expected file;
- the qualification passes at the installed build and Paseo release;
- a read-only census compares every live seat's native placement with its
  confirmed assignment: every workflow seat reads back with its own workspace
  and project, every seat with a Kontor binding runs in the workspace its
  `kontor.workspace_id` names, and legacy-misplaced and unclassified seats are
  counted separately. A valid project id is not proof of the intended project,
  and no readback mismatch is not no placement gap;
- desk and epic projects keep their exact names (`DESK • <name>`,
  `ESW • <KEY>`), and each epic key names one project;
- the summary-route gap `ASMA-8580-summary-placement-pending` is recorded as
  open. Its owner is the TPM who owns the activation plan. It is reviewed by
  2026-12-02 (Europe/Oslo).
  - Effect: the stock summary helper creates each job by `cwd` import, a route
    this build neither guards nor detects, so summary jobs can keep adding one
    project and one workspace each while placement is enforced.
  - Scope: `placement.json` only, with the floor off. It may be turned on
    without a summary-placement fix only after all four of these:
    1. this build's own gates pass (exact-head QA and AUD, its independent
       review, merge, installation, the census and the tested rollback);
    2. the qualification above passes at the installed build and Paseo
       release, including its summary case;
    3. the census and its dispositions are complete;
    4. the gap is recorded with its owner, review date and counts.
  - Lifted only by all of this (the decision's words): "A separately gated
    and installed summary-placement fix binds the approved SUMMARIES utility
    under DESK • ADAM and repeated installed summary jobs add no project and
    no per-job workspace. Saved summaries and correlation remain intact, and
    only owned helper sessions are archived."
  - Not lifted by any of: "A source merge alone", "A local-only fixture pass",
    "A status/terminal cache", "The passage of the review date", "Renaming or
    hiding the generated containers".
  - Monitoring: the installer evidence keeps the before and after native
    inventory and explicit coverage counts. No new scheduler is added, and no
    detector is claimed to cover summary imports;
- the detect-only routes below are accepted as residuals.

Turning `placement.json` on does not stop all unwanted workspace creation: it
prevents only the routes marked prevent below.

The floor's seat hooks have their own conditions, which this switch does not
cover. Turning the floor on with `placement.json` absent also enforces
placement.

## Tests

Sessions cancels pending native row measurements when its screen unmounts, so
late geometry replies cannot compensate the departed list's scroll position.
The scroll-anchor regression covers delayed capture and restate replies,
repeated plain list unmounts and measurement reuse after cleanup. This lifecycle
coverage does not establish the cause or resolution of a native app exit;
physical-device verification remains separate.
On native devices, a disabled **Grouped view** toggle keeps its
label and accessibility hint but suppresses its tooltip measurement. A tap shows
the reason in the toggle's own note for 4 seconds, placed from the tap itself.
This targeted mitigation does not establish a cause or cure for the iPhone exit.

```bash
pnpm --filter @carasent/kontor-paseo-plugin typecheck
pnpm --filter @carasent/kontor-paseo-plugin test
apps/paseo-plugin/scripts/closure-suite.sh
```

`test/session-create.test.ts` pins New session availability with no switch or
explicit `on`, refusal for explicit `off` or invalid/unreadable switches,
and the workspace, provider, duplicate-request, intent and readback guards.
Availability alone never creates a session or sends a first prompt.

Offline dispatch-safety and completion-notification evidence is pinned without
a live launch: `test/hooks.test.ts` covers the workspace-guard placement and
rejection matrix, including a delivery `kontor.role_slot_id` seat and
Paseo-direct workflow callers, with no dispatch and an unchanged request on
refusal. `test/background-reader.test.ts` covers terminal `<task-notification>`
completion records with `origin.kind` `task-notification` and fail-closed
treatment of unfinished work. A live disposable delivery-child dispatch and its
completion notification remain external pre-release qualification, not claimed
by these offline checks.

`test/plan-workstreams.test.ts` reconciles every workstream choice with the tree:
desk-held sessions are named, each session counts once, and choosing a choice shows
exactly its count. It also pins choice wording and the unlinked-session plan notes.
`test/session-directory.test.ts` covers a 505-session three-page walk, repeated
and missing cursors, native upserts/removals, attention, archival scope,
recognized epic/workstream label search, disconnect staleness, reconnect
reconciliation, obsolete-generation update fencing and source failures.
`test/session-reentry.test.ts` covers returning to Kontor: live rows without a
read, updates and reconnects while closed, an unfinished first walk, stopped or
offline directories, host isolation, archive scope, cleanup, reorder-stable
removal receipts and workspace reuse.
`test/session-actions.test.ts` covers duplicate-name open by native ID and the
missing/navigation/failure cases. `test/client-entry.test.ts` pins the Kontor
screen, sidebar and the **Open Kontor** and **Back to Kontor** commands.
`test/keyboard-shortcuts.test.ts` covers the Back shortcut's key match, every
case it leaves alone, its listening phase and removal, and **Test shortcut**'s
key, Cmd-only, timeout, stop and leaving results and the keys it leaves alone;
`test/keyboard-settings-card.test.tsx` and `test/keyboard-settings.test.ts` cover
the Keyboard card states, Cancel and Copy result, and its separate settings
document. `test/return-control.test.ts`
covers per-agent pill registration, snapshot reconciliation, close/archive/
remove/workspace lifecycle, failed-bootstrap and owned-subscription-error
observation recovery, retry cleanup, ad-hoc sessions without a workspace,
late-walk fencing and opening the screen. `test/session-view-store.test.ts`
covers host-scoped query, filter, expansion and scroll restoration.
`test/session-directory.test.ts` covers the needs-input priority matrix,
permission clear/cancel and reconnect replacement. `test/sessions-screen.test.ts`
covers the filters affordance, slim toolbar actions, touch targets and saved
settings. `test/sessions-screen-events.test.ts` exercises the actual
SessionsScreen scroll/layout path for compact collapse and near-bottom reveal
compensation (including the parent gap and post-reveal range), bottom
bounce/return, top reveal and saved-settings preservation, and the compact
count row (the Filters count, no summary row, Clear filters at 40 px in the work
line). That is code/model
evidence with analytical geometry, not a native no-jump claim.
`test/toolbar-visibility.test.ts` covers the single compact scroll/collapse
variant, pins, suppression, bounce handling and compensation helpers.
`test/security.test.ts` extends the floor checks to the client files: no Kontor
credential, no `kontord`, no file/process access and no agent-control or
workflow-write call.
`test/floor.test.ts` covers the `floor.json` value table, file kinds and sizes,
the repeated-member rule and both log lines. `test/floor-growth.test.ts` covers a
file that grows past 2 MiB after it is opened, and `test/floor-close.test.ts` a
failed read or close of the file, including a server start under a failed
close. `test/sessions-notice-tray.test.tsx` covers hiding and showing the top
notices on the wide, slim and 320/390 compact layouts: placement at the
start of the toolbar row or in the compact count row, no RPC or toast on hide, persistence across a remount, reopening for a
new archive or read error, continuous presence through in-flight and failed reads,
reopening when the same notice returns after a completed read without it, focus
moves, Escape and touch targets. `test/server-entry.test.ts` starts
the server entry for each file state and checks which hooks it registers: only
the placement guard when off, the same settings and RPCs as when on, `KONTOR_PLUGIN_MCP` precedence,
that `KONTOR_PLUGIN_FLOOR` has no effect, one read per start, and that the file
is never changed.

The isolated closure suite's `navigator-probe.mjs` creates one disposable
session, subscribes to the native directory, verifies a `limit: 1` complete
page walk and observes a native title update through the subscription.

The closure suite also runs `scripts/native-bundle-check.mjs`. It fetches the
actual host-compiled Kontor client bundle from the disposable daemon's plugin
catalog and compiles it with the React Native 0.81.5 Hermes compiler
(`sdks/hermesc`, HBC96). This is the native parser check, not a Node or browser
parse; the bundle must reach exit 0.

## Known limit — Paseo 0.11.x

The composer pill contribution requires a workspace ID. A live ad-hoc agent
with no workspace at all cannot receive a pill; the sidebar and **Open Kontor**
Command Center item remain available. Composer pill order and overflow are
Paseo-owned and are not promised. The plugin does not control the standard
top-left Back button.

The Archived tile follows the host directory. An archived session can be
absent when its workspace or project placement no longer resolves; the client
does not invent a row or a workspace. When the host returns an archived row,
`archivedAt` is shown separately from the native `closed` status. The default
non-archived inventory is not affected.

Returned sessions keep their native workspace ID even when workspace metadata is
unavailable. The tree and result provenance show `Workspace <id>` when the host
provides no workspace name; a project name is not used as the workspace name.
This identifies the parent without asserting that it is archived. The public
workspace list and workspace-handle refresh do not distinguish an archived
workspace from another absent workspace. `archivingAt` describes an archive in
progress, not confirmed archive membership. Classifying a session solely from
its parent requires a supported exact-workspace archive observation; the plugin
cannot supply that from list omission or recover rows the host omits.

Placement routes on installed Paseo 0.17.4 (`app.asar` 74294de5…, read, and
the qualification above, which ran on it). Rows first classified on 0.16.2 were
traced again on 0.17.4; rows marked "0.17.4 trace" are new, and their 0.16.2
behaviour is not verified. Citations are to the server's `dist/server/server`
files, with the first eight characters of each file's SHA-256.

The guard runs only where the host runs `workspace.create.before`.
`workspace.created` is emitted only when a new workspace record is made
(`workspace-provisioning-service.js:134-213`, 0d343734), so the detector sees
new records only, and reports only the two kinds below. A workspace that comes
back from archive, by path or by id, emits no event and is not seen.

| Route | Class | Evidence |
| --- | --- | --- |
| `paseo workspace create` (local) from an agent | prevent, for a seat running the CLI in its own environment | The CLI sends `callerAgentId` from `PASEO_AGENT_ID` when that agent is on the target daemon (`cli/dist/utils/caller-agent.js:4-15`, 8e7e12c2; `cli/dist/commands/workspace/create.js:114-120`, e9ff4a33); the id is client-reported (see the borrowed-caller row). Qualification cases. |
| `paseo workspace create --isolation worktree` from an agent | prevent | Worktree creation is refused for any workflow scope; qualification case. |
| `paseo run --new-workspace` from an agent | prevent when the caller is scoped: refused for the missing `projectId` | The request carries the caller and a directory source with no `projectId` (`cli/dist/commands/agent/run.js:61-75`, `:405-409`, 9266ac26; `cli/dist/commands/workspace/create.js:12-27`), so a caller held to a project is refused for the missing project. The run's labels go only to the agent it creates afterwards (`run.js:455-468`, `:510-523`) and never reach the guard, so a caller that is not scoped (unlabelled, outside any desk or epic project) is unguarded whatever labels the run carries. Qualification case. |
| `paseo workspace create` / `run --new-workspace` with no caller | unclassified, unguarded (unsupported), whatever labels a run carries | The 0.17.4 CLI sends no initial agent (`workspace/create.js:115-120`, `run.js:405-409`), so the guard sees no caller and no claim. With no `projectId` the daemon finds or creates a project for the directory (`workspace-provisioning-service.js:137-140`, 0d343734). No caller and no claim looks the same from an operator and from an automated client. Qualification case (c), and the no-caller `run --new-workspace` case: created, with the workflow labels on its agent. |
| A caller id borrowed from another live agent (`PASEO_AGENT_ID` set to that agent's id) | scoped to the borrowed agent (unsupported residual) | The CLI copies the id from its environment (`caller-agent.js:4-15`), and the daemon passes it to the hook unchanged and checks only that the agent exists (`session.js:5621-5631`, `:5654-5657`, `:5670`, 7c0988e2). The request gets that agent's scope. Unit test. |
| An initial agent's binding copied from a registered workspace (SDK `workspaces.create` whose initial agent carries another workspace's `kontor.workspace_id` and `kontor.worktree`, from an unbound caller in that workspace's project or with no caller) | admitted at that checkout (open residual, B2-1) | The binding is client-reported: the guard reads the initial agent's labels from the request and resolves them by native readback alone (`server/placement-binding.ts`). A client can copy a registered sibling workspace's labels; the readback proves only that the directory exists, not that the requester is assigned to it. This route can then register another workspace at that checkout, a sibling seat's included: the daemon makes a new record without deduplicating by path (`workspace-provisioning-service.js:141-166`, 0d343734). A matching readback is neither deduplication nor requester authorization, and copying labels is not a remedy for missing target evidence. On 0.17.4 an archiving workspace still reads back; an archived one, or one in an archived project, does not (`workspace-directory.js:55-57`, `:104`, `:121`, 326c8e5f). Unit test (residual pin). |
| A desk caller placing into an epic project (CLI, `run --new-workspace` or SDK with a caller) | refused (blocked capability) | No source the hook can read proves the assignment; the supported paths are below. Qualification case. |
| A workflow seat in a misplaced legacy project (neither desk nor epic) | held to that project while a workflow claim remains on the caller or the requested initial agent; unguarded only when neither the caller nor the requested initial agent keeps a workflow claim and no other independently known scope applies (unsupported) | The host keeps no label-independent provenance for it. Qualification cases. |
| SDK `workspaces.create` with a labelled initial agent and no caller | prevent | A workflow claim without a Kontor binding is refused as a workflow creation with no caller; qualification case. A Kontor binding on the initial agent is enforced to exactly its checkout (see the copied-binding row). Only an SDK request carries an initial agent. |
| Plugin New LSA/TPM/ADHOC/RSW and takeover successors | allowed by construction | The session-create service resolves the configured desk or epic project and directory (ASMA-8530 selected config), creates any workspace with no caller and creates the agent inside it. |
| Summary helper | open gap (`ASMA-8580-summary-placement-pending`): unguarded and not detected | It creates each job by `cwd` under the plugin state root, an import with no before hook, and neither detected kind covers that directory. Each job can add one project and one workspace while placement is enforced; qualification cases. A separate summary-placement fix is needed. |
| Procedural takeover | no workspace creation | Workspace-scoped agent create in the admission's workspace. |
| MCP `create_workspace` (agent tool) | detect | Calls the provisioning service directly, so `workspace.create.before` never runs. Not driven here: the agent MCP route needs an injected capability token. Upstream request: getpaseo/paseo#10302 (open). |
| MCP `create_agent`, SDK `agents.create` or `paseo run` with only a `cwd` | detect | Creates a new workspace for the directory, in a project found or created for it, with no before hook (`workspace-provisioning-service.js:263-273`, 0d343734; `session.js:3741-3750`, 7c0988e2; `bootstrap.js:816-826`, e1f58a39). The published hook contract excludes import and lookup. A separate gap from #10302; the missing target and caller fields are discussed in getpaseo/paseo Discussions #8017 and #9979. Qualification case (a linked worktree is detected). |
| Import of a provider session (`import_agent_request`) with only a `cwd`; desktop "open project" | 0.17.4 trace: find-or-create by path. Lookup, reuse and unarchive select public (non-background) workspaces only. An active public workspace at the path is reused (no creation); otherwise a new one is created (detect); but an archived public workspace at that path, in a project that is not archived, is unarchived together with its archived agents: unguarded and not detected. A background-only match is not selected and falls through to creation (detect) | `agent/import-sessions.js:94` (8af211c3) → `workspace-provisioning-service.js:35-75` (a new workspace is removed again if the import fails); `session.js:5731-5748` (7c0988e2); find-or-create `workspace-provisioning-service.js:244-262`, public records only `:249`, unarchive `:287-343` (0d343734). Source-traced, not dynamically qualified. |
| Restore of an archived workspace by id (workspace recovery restore, archive undo) | 0.17.4 trace: unguarded and not detected. The workspace returns to the project it already had, which is unarchived too if needed; a missing Paseo worktree checkout can be recreated at its path | `session.js:2521`, `:4952-4956`, `:6290-6292`, `:6319-6331`, `:401-403` (7c0988e2); `workspace-recovery-service.js:66-92` (75014ef2); `workspace-provisioning-service.js:287-343` (0d343734). Source-traced, not dynamically qualified. |
| Schedule runs with a new-agent target | 0.17.4 trace: detect. Each run creates a new workspace with no before hook and no caller (local: a new directory workspace; worktree: a Paseo worktree), then the agent inside it. A schedule that targets an existing agent creates nothing | `schedule/service.js:760-830`, `:885-894` (699f2e8d) → `bootstrap.js:1037-1054` (e1f58a39). Source-traced, not dynamically qualified. |
| Hub executions | 0.17.4 trace: detect, as the `cwd`-only route above: a new workspace for the `cwd`, or a Paseo worktree when the execution names one | `hub/daemon-executions.js:97-125` (01e80faa) → `bootstrap.js:947-949`, `:1027-1035` (e1f58a39). Needs a hub connection; source-traced, not dynamically qualified. |
| Consultation, committee and advisor agents | as the route they use | They create agents through MCP `create_agent`: inside an existing workspace there is no creation, and with only a `cwd` it is the import route. |
| `kontord` launches | unclassified and unguarded without a caller; with an inherited caller, decided by that caller (see the evidence); `kontord`'s own project readback applies | Provisioning and launch are separate requests. The container is created by `paseo workspace create --isolation local --path … --project … --title …`, with no label and no initial agent (`crates/kontor-runtime-paseo/src/client.rs:399-416`, used at `adapter.rs:3546-3548`); the agent is launched into it afterwards (`client.rs:1158-1184`). The transport sets no `PASEO_AGENT_ID` for that command and does not clear an inherited one (`client.rs:2291-2303`). So a `kontord` started without it sends no caller, and the request is unguarded. One that inherited it from an agent's shell on that daemon sends that agent as its caller, and the guard decides by that caller alone, because the request carries no initial agent (`server/hooks.ts`, `guardWorkspaceCreate`): a caller that cannot be read back is refused by the caller readback; a readable caller outside workflow scope (neither in a desk or epic project nor carrying a workflow claim) leaves the request unguarded, as with no caller; a scoped caller without a Kontor binding is refused for missing target evidence (B-5), unless a project or path check refuses it first; and a scoped bound caller is held to the exact project and checkout of its binding. An unguarded request is unclassified, not proven operator work. Whether a running `kontord` inherits the variable is unverified; the activation preconditions require launching `kontord` with it excluded. `kontord` then reads the container back and refuses one outside the bound project (`adapter.rs:3563-3566`). Not run live. |
| Desktop app: new workspace | unclassified, unguarded; detect | No caller on the request. "Open project" is the find-or-create row above. |

Detection covers exactly two kinds of new workspace record: a git project
rooted at a linked worktree and a directory under Paseo's own worktree root.
A workspace restored from archive is never seen. Any other misplacement on a
detect-only or unguarded route is unsupported, so these residuals bound what
this guard delivers; they do not close the placement problem. A caller id is
never a label, and an unlabelled caller in a desk or epic project is still
enforced. Two residuals hold on the guarded routes too. A caller id borrowed
from another live agent gets that agent's scope. And an initial agent's binding
is client-reported (B2-1, open): a client can copy a registered sibling
workspace's `kontor.workspace_id` and `kontor.worktree`, the native readback
proves only that the directory exists, not that the requester is assigned to
it, and the route can then register another workspace at that checkout. A
matching readback is neither deduplication nor requester authorization. A
caller without a Kontor binding is refused rather than held to its project,
unless its request's initial agent carries one that names the target in the
caller's project (B-5, otherwise a refused capability: the missing evidence is
a qualified Kontor binding that names its target checkout; copying another
workspace's labels is not a remedy). While
the kontor worker is not loaded, no route is guarded or detected (see the
placement switch).

A desk caller (an epic lead in `DESK • ADAM`, for example) cannot create a
workspace in an epic project through a guarded route while placement is
enforced and, without a Kontor binding (its own or its request's initial
agent's), not in its own project either (B-5).
The supported creations that remain send no caller: the session-create
service, which resolves the configured project and directory, and the operator
in the app. MCP `create_workspace`, which the hook does not see, is a
detect-only residual, not a supported way around the refusal. Guarded
desk-to-epic delegation needs an authoritative assignment source the hook can
read, such as an ASMA-8530 route identity that carries the lead's confirmed
epic.

What Paseo would need to provide before these routes could be prevented:
authoritative caller provenance and the resolved target project and workspace
on every mutating provisioning route, before any project, workspace, worktree
or agent side effect; a refusal that prevents the container as well as the
agent (a notification after creation is detection, not prevention); an import
that registers a new container kept distinct from lookup or reuse of an
existing workspace; an event when an archived workspace is restored; and genuine operator creation preserved, with unknown
provenance kept explicit.


### Procedural takeover backend on stock Paseo

**Prepared procedural takeover…** is a separate single-session row action. It
imports an owner-prepared admission using its absolute host path and exact SHA-256.
The server binds the admission to that selected session before preparing it. Read
the exact source, reserved successor, configuration, mode and limitations, then
confirm once. A lost reply offers Check for the same operation. Closing retains
client recovery state; after an app restart, import the same admission to recover
its durable receipt. An existing execution claim never offers a new confirmation.
This action does not generate admissions or accounting. It does not enable legacy
Take over, bulk takeover or manual route selection. LSA/canonical and governed
refusals remain server-owned, and installed/native qualification is separate.


This bounded route refuses every LSA-role session and every session named by a
promotion or canonical handoff record, including pending or unreadable promotion
state. It rechecks that absence before retirement and during reconciliation.
Canonical lead takeover needs the existing persona/title contract and durable
binding transfer; this backend does not implement that support.

The backend exposes `sessions.procedural-takeover.prepare`, `.execute` and
`.check` for a reviewed, plugin-owned procedure. These RPCs do not enable the
legacy **Take over** control. They use the public Paseo SDK; no patched host,
SDK, native adoption API or provider-private store is involved.

Specify both workflow and orchestration. The valid pairs are `kontor` +
`kontor`, `kontor` + `paseo`, and `free` + `paseo`. The governed pair is
recognized but refused by this direct executor: its transitions belong to
`kontord`. Direct Kontor work requires its existing coordinator. Free work
has no inferred coordinator. Governed native labels always block this route,
even when the supplied admission claims another mode.

Preparation takes a SHA-256 reference to an operator/owner-prepared admission
(`shared/procedural-takeover.ts`). It binds the exact source, local host
annotation, mode, coordinator, configuration, placement, checkout and expiring
handoff/authority/plan/history/accounting references. The host annotation is
owner-supplied; the selected plugin connection owns the native reads. Preparation
also preserves a bounded public timeline tail. Complete available history is an
owner-prepared reference; provider-private conversation state is not migrated.
Schedule and background-worker accounting must name reviewed paused/completed
schedules, no running schedule claims, and finished/checkpointed workers, with
source references and a finite reporting owner. This is procedural accounting,
not a host-certified complete inventory. Effective provider account identity
remains unverified. Confirmation explicitly accepts these limits.

The operation reserves one successor UUID and creation idempotency key. It
shares the plugin's existing lifecycle intent namespace with Archive, preserves
reviewed children by detach/readback, then requires the exact predecessor's
archived/closed/no-turn observation before creating or prompting its successor.
Creation keeps the existing workspace and original title, without a task prompt.
Bootstrap verifies effective configuration, placement, native session identity,
authority and checkout before continuation. Success requires a correlated public
prompt ID, provider, turn and successor response. `active` means task continuation
was observed, never that the task or its delivery criteria completed.

Immutable intents precede effects. A lost reply or interrupted worker retains
its operation and claims; nothing steals them by elapsed age. Repeating execute
returns the existing operation without dispatch. Check reads the exact recorded
IDs and timeline; it can persist observed continuation evidence without resending.
Successful execution and correlated check share child-claim settlement using the
exact persisted operation tokens; a restart can finish interrupted cleanup.
Foreign or unreadable claims are preserved, and the predecessor tombstone stays.
Configured governed state/placement roots refuse direct admission even when seat
labels are missing. Earlier partial phases stay held for the existing owner's reconciliation. No
second successor, automatic predecessor revival, schedule target/history transfer,
or new scheduler is created. An interrupted procedure can leave local lifecycle
claims requiring owner reconciliation; do not remove them to trigger a retry.

Other clients and background senders are not fenced. Child creation, native
state or checkout changes can race the last read. The procedure detects observed
changes and holds, but cannot promise an atomic cutover or globally exact-once
execution on stock Paseo. The existing creation operator-off switch also blocks
this route. Native/installed qualification and independent review remain separate
from contract tests; no UI success claim follows from a create/send acknowledgement.

### Native availability and manual lifecycle actions

Attention includes unread finished results as well as current actionable notices.
A closed runtime, an old timestamp and an earlier error do not prove that a native
record is absent. Exact-ID metadata reads distinguish a readable native record,
a null record on the selected host, and an unknown/error reply. They do not load
provider history or verify that a provider conversation can continue. Reviews and
receipts keep that distinction: a row whose exact read failed is shown by its ID
and stays unknown, never missing.

The public SDK has no exact-session, read-only provider-history existence result.
A persistence session ID is a reference, not proof that history exists, and a
timeline read may load the provider runtime. Availability checks therefore keep
history `unverified` or `not-reported`; they do not fetch history automatically
or remove old readable sessions or failed/unknown reads from Attention. History
can be inspected deliberately in the native session, but opening it is not a
no-load availability check. An accessibility filter requires a supported reader
that distinguishes available, absent and unknown/error for the exact host,
agent and provider session without starting or hydrating its runtime.

The per-session X performs one exact-session Archive after native preflight.
Native archive requests cancellation and closes the runtime, including an active
turn and its provider tools. Managed child sessions observed by preflight block
this action. Only active children block, so that check reads the active
inventory and never archived history. Native identity/placement and child impact
are rechecked; activity updates alone do not make a running session impossible to stop.
While the directory has a complete live stream, a settled action changes only its
own rows; without one, the directory is read again in full.
History and files are retained. Success requires an exact-ID read showing the
session archived with no active turn; whether its runtime closed is reported
separately. A lost acknowledgement stays uncertain until
**Refresh status** verifies retirement using metadata only. It never
resends the archive or removes the original no-replay fence.

A confirmed null native record permits only a host-local stale-row disposition,
reported separately from daemon archive. Its durable receipt is rechecked on
reload; a readable, unknown, timeout, authentication or wrong-ID reply cannot
hide a present session. Availability evidence still expires after one minute;
a settled action reconciles its exact stale list snapshot until it changes.
The action outcome remains visible when its row disappears.
The Current filter and the Recent default are part of the combined Sessions view.

The **⋯** actions entry for the sessions shown, where Resume stood, shares a
wrapping row with the **Grouped view**
toggle. On compact layouts **Search** comes first in that row,
so the quick filter row keeps its space for states; opened, the search field
takes a line of its own with Clear or Close. The row uses icons with accessible names and
long-press, hover and keyboard help;
every button is 40 px high. **⋯ → Select sessions** enters bulk
selection on desktop and mobile; a row long press
also enters selection. Checkboxes draw a 22 px box inside a 44-point target:
an outlined box when clear and a filled box with a check mark when selected,
at least 3:1 against every Paseo surface in light and dark themes. They support
Space on web. The batch bar shows a three-state select-all checkbox (all, some,
none), the selected count and **Archive N…**. Select all covers only the filtered
sessions and is disabled when they exceed the cap. A batch contains at most
50 exact IDs and always needs one confirmation, including a one-item selection.

**Archive N…** opens a review; nothing is archived until its confirm button.
The review title states the count, one line states that active work stops,
history and files remain and there is no undo, and one line always states that a
new child session created just before a selected session archives may be archived
with it, even if unselected. That line starts with the child order when a ready
parent is selected. The preflight rule and the full concurrent-child caveat below
sit in **About archive**. Sessions are grouped once by state
(Blocked, Not confirmed, Ready, Archived, Already archived, Not on host), titles
first with one short note; the info button shows the ID, full server reason and
any active children. The confirm button counts only ready sessions.
Closing the review returns focus to its enabled bulk control, or the screen
while an operation is pending. On short compact screens the bulk controls and
status scroll within a bounded frame so they leave room for the sessions list.

At preflight, a parent is blocked unless every active managed child is selected.
Selected children run first; the server requires their confirmed saved archive outcomes
and rechecks native child impact before dispatching the parent. A new child
observed by that check, a blocked child or an unconfirmed child prevents a parent
archive.

Only selected session IDs are directly requested for archive. The child check
and parent archive are not atomic: a new child created between the final check
and parent archive may be archived by the host with its parent, even if unselected.
The host exposes no atomic precondition to prevent this concurrent-child cascade.

Requests remain sequential, with the existing durable per-session fences and
exact-ID readback. Preview and reconcile are bounded to 20 seconds and execute
items to 26 seconds, inside the host's 30-second plugin request limit. Preview
reads selected sessions with at most four exact reads in flight; a read that
has not finished by the wall is returned as unknown, not verified and not
eligible, and is never dispatched. Execute keeps its exact pre-dispatch reads
and its own 26-second wall because it reads the session twice before dispatch.
Preview walks the active inventory once. Execute checks the active inventory
again for each item, including each link in a selected parent chain. Paseo's
label filter misses children linked only by the parent field, and a session
can gain a child between items. Any remaining child blocks dispatch. Selected
children must finish first. If a new child appears, review the selection again.
The host cannot make this check and archive atomic, so a child attached after
the final check can still be affected. A native archive that outlives the wall returns
`uncertain`, which **Refresh status** reconciles, and nothing is written after
the handler answers.
**Stop before next session** lets the current request settle; it does not undo
or retry it. Pending rows stay visible, uncertain outcomes offer a metadata-only
**Refresh status**, and blocked rows keep their reasons. One summary distinguishes archived,
blocked, unconfirmed, absent and unattempted rows: in the review while it is
open, or as one toast when it was closed before the batch finished.

A blocked parent with unselected active children names them. **Add N idle
children** previews again with those exact IDs for a new confirmation, within
the cap; running children are never added and are finished in their own
workflow. **Review N again** previews only blocked and not-attempted sessions.
After the review closes, the batch bar keeps the summary with **Deselect
blocked**, which changes only the selection, and **Dismiss**. Blocked sessions
stay ordinary live sessions and are never counted as archived.
There is no whole-host bulk archive or automatic provider-history load.

Archive does not require provider history. The toolbar Resume and its
same-session resume flow were removed; an old Resume receipt stays readable as
history and nothing re-sends it. Provider-history
existence is unverified unless an authorized operation supplies that evidence;
no bulk provider launch or permanent-death inference is performed.

## Teams in lead chats

Turn on **More → Settings → Composer chips → Teams** on this device. Teams then
appears automatically in lead chats with eligible specialists.
Within this host, project and lead, one Jira key means one team.
Matching task labels are normalized and checked against the selected project.
The host verifies parentage and workspace scope, including attached ticket
and QA worktrees under the same epic. A title alone never selects a ticket.
Repeated roles are numbered, with a separate link to each native chat.
Older foreground sessions are included without starting, registering or
changing them. Conflicting identities cannot create an association.

Ticket titles come from Jira. Opening Teams warms the title cache for discovered
tickets. While unavailable the ticket key remains visible. Direct identifies a
group without a pinned template. No template or successful outcome is inferred
from a set of roles. Closing a chat does not prove completion.
The four filters use the current roster. Only an ordinary, current Goal question
with a specific decision, recommendation and consequences can enter Needs you.
Choosing an option sends an ordinary reply to the lead. Native permissions and
Goal controls retain their own authority.

Only an operator can confirm an archive from Teams. The server checks each
selected session separately against the current lead, project, ticket, role,
assignment and activity. Working, unconfirmed, permission and decision seats
stay protected. Other subagents, background sessions and the lead stay outside
selection. A new assignment, child, queue entry or outstanding scheduled wake
blocks dispatch. The checks share the Sessions archive fence and native
readback. They cannot prevent a new child or work arriving after the last
host check. Review any skipped or unconfirmed items in Sessions before retrying.
Teams sends up to 15 sessions at a time through Paseo’s native batch archive.
Selected rows clear while the batch runs. The results list shows skipped or
unconfirmed sessions and any runtime warnings. Choose **Stop after this batch**
to skip later batches. Leaving the screen also stops subsequent requests.
A request already sent can still finish.

### Optional placement details

The authenticated lead uses the `team_placement` tool. Its `command` has these actions.

1. Use `list` for the selected Fleet templates. Use `reserve` with a durable
   unique request, ticket, templateId and native ticket workspace ID. Retry
   the same request only for the same intent. Each new request has a new run ID,
   even for the same ticket. The ordered slots and template revision are pinned.
2. For each reserved slot, send only a readiness prompt on native creation.
   Keep the subscribed, attached foreground child and ordinary Direct labels.
   Include `team.placement` with that slot's operation. Use `bind` with request,
   current revision, slot, operation and returned agentId. Reconcile an uncertain
   result before creating anything else. Labels alone never create membership.
3. Use `move` with the destination slot and source request and revision for
   verified idle reuse before assignment. For replacement or takeover use
   `detach` on the old identity, then bind the new placement with its fresh
   operation. Archive, missing observation and unverified takeover leave a gap.
   Use `retire` to close an entire run. Multiple runs of a ticket share one display group. The underlying
   identities and decision reply checks stay separate.
4. Record `progress` only with the exact settled work turn from readback.
   Idle time provides no evidence of delivery or acceptance. Use `decision`
   only when human input is indispensable. A stale answer is refused. Check
   the lead chat and queue after uncertain delivery.

The host stores private transactional rosters and previous revisions under
`plugin-state/kontor/team-placement-v1` in its Paseo home. The client has
read access through owner-session RPCs. Reloading the plugin leaves the store
intact. Older releases ignore it. Preserve the directory during rollback.
No workflow pack migration is required. Grouping is read-only and never
backfills a placement ledger or changes native activity or notifications.

### Other subagents and background sessions in Teams

In a lead chat with Teams, open **All** to see **Other subagents** and
**Background sessions** below the ticket groups. These are direct Paseo
children of this lead on this host, in the lead project or a verified
placement workspace. Background sessions never fill a specialist slot or
count toward completion. Select a row to open the chat. The target is
checked again before navigation. Internal, archived, conflicting and
out-of-scope chats stay out of these sections.

The chip counts these extra chats separately. A pending permission remains
visible even if another specialist is working. Permissions are handled in the
owning chat. Provider-managed helpers and background tasks such as shells
remain in Paseo's own controls. The mobile visibility experiment is separate
from these list changes.
