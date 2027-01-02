import type { TokenomicsQuery } from "../../paseo-plugin/shared/tokenomics";
import type { OrganizationSettings } from "../../paseo-plugin/shared/organization";
import type { KeyboardSettings } from "../../paseo-plugin/shared/keyboard";
import type { SessionGrouping } from "../../paseo-plugin/client/session-view-store";
import type { TakeoverSimMode } from "./host/session-takeover";
import type { TopicOfferSettings } from "../../paseo-plugin/shared/session-create";

/**
 * Review scenarios. Each opens the same plugin source on a deterministic
 * fixture; `start` only seeds the plugin's own in-memory route and view, the
 * way a user would have left them.
 */
export type Scenario = {
  readonly id: string;
  readonly title: string;
  readonly summary: string;
  readonly inventory: "base" | "large" | "long" | "roles" | "times" | "none" | "usage" | "desks" | "lifecycle" | "archived" | "integration" | "recovery" | "captured" | "separate-work" | "subagents" | "folders";
  readonly sources: boolean;
  /** Adds the fictional recorded-decisions source to the configured fixture reads. */
  readonly decisions?: boolean;
  readonly tokenomicsSource?: "local";
  readonly settings?: Partial<OrganizationSettings>;
  /** The saved host wait for separate-work cards; 0 means only a click opens one. */
  readonly topicOffer?: Partial<TopicOfferSettings>;
  /** The saved keyboard document; without it the Back shortcut is off, as on a new host. */
  readonly keyboard?: Partial<KeyboardSettings>;
  readonly start?: {
    readonly tab?: "Sessions" | "Board" | "Overview" | "Settings" | "Plan" | "Tokenomics" | "Fleet";
    /** Opens this synthetic conversation directly, as the separate-work preview does. */
    readonly agentId?: string;
    readonly sourceId?: string;
    readonly query?: string;
    readonly status?: "error" | "needs_input" | "running" | "attention" | "earlier_error" | "archived";
    /** Grouping chosen in this Sessions view (kept in memory, not saved). */
    readonly grouping?: SessionGrouping;
    /** A Kontor screen param the first screen opens with, such as the start-or-switch or cleanup review sheet. */
    readonly sheet?: "switch" | "cleanup";
    /** Initial Overview selection for the synthetic Tokenomics stage scenario. */
    readonly tokenomicsUsage?: Partial<TokenomicsQuery["usage"]>;
  };
  /** Scripted native changes, applied in order and labelled simulated. */
  readonly script?: readonly { readonly afterMs: number; readonly agentId: string; readonly patch: Record<string, unknown>; readonly note: string }[];
  readonly hostOfflineAfterMs?: number;
  /** Board reads SIMULATED team, workflow and risk-tier declarations (`fixtures/teams.ts`); labelled in the banner. */
  readonly simulatedTeams?: boolean;
  /** SIMULATED takeover outcomes for this scenario; a `takeoverSim` URL param overrides it. Absent: every takeover succeeds. */
  readonly takeoverSim?: TakeoverSimMode;
  /** SYNTHETIC whole-session token totals (`fixtures/integration.ts`) instead of unknown ones. */
  readonly syntheticTotals?: boolean | "recorded-child";
};

/** Role grouping saved, with only QA saved open; every other role header opens closed. */
const ROLES: Partial<OrganizationSettings> = { layout: "grouped", grouping: "role", expandedGroups: { "roles/role:QA": true } };

const EXPANDED: Partial<OrganizationSettings> = {
  expandedGroups: {
    "workstream:kontor": true,
    "workstream:kontor/project:proj_kontor_demo/epic:asma-99101": true,
  },
};

export const SCENARIOS: readonly Scenario[] = [
  { id: "tokenomics-local", title: "Native Tokenomics: local report", summary: "Report data comes from the explicitly configured read-only host adapter; the surrounding Paseo host is simulated. No collection, installation or activation.", inventory: "base", sources: false, tokenomicsSource: "local", start: { tab: "Tokenomics" } },
  { id: "tokenomics", title: "Native Tokenomics", summary: "All 19 Tokenomics, Code Review and Delivery pages use the real native plugin client with synthetic report fixtures. Timed Overview hosts open on Hours and Role with live role timing from ledger active seconds and bounded PR-only task timelines; no synthetic stage spans or releases are attached. No collector or private live data is read.", inventory: "base", sources: false, start: { tab: "Tokenomics" } },
  { id: "tokenomics-stages", title: "Tokenomics: role time by row", summary: "Synthetic Overview scenario opens on Hours and Role with one slim segmented role-time bar under the selected scope and every Workstream, Epic and Task row. Each line expands its named role durations and share; this scenario alone attaches the rich synthetic stage fixture with QA rounds, waits, verified releases and missing records behind a quiet ticket-timeline disclosure. No live source is read.", inventory: "base", sources: false, start: { tab: "Tokenomics", tokenomicsUsage: { measure: "act", split: "role" } } },
  { id: "tokenomics-scroll", title: "Tokenomics: continuous rows", summary: "Synthetic 73-row delivery snapshot exercises continuous bounded table reads and complete exports. No private source is read.", inventory: "base", sources: false, start: { tab: "Tokenomics" } },
  { id: "tokenomics-offline", title: "Tokenomics: host goes offline", summary: "The report snapshot becomes stale after the synthetic host disconnects.", inventory: "base", sources: false, start: { tab: "Tokenomics" }, hostOfflineAfterMs: 4000 },
  { id: "unified-switcher", title: "Unified: start or switch (captured)", summary: "Operator-local captured cohort, frozen at capture time, with every effect simulated. Last visited order and times are SIMULATED; project names, session token totals and provider session IDs were not read and stay unknown. Without a local capture the host is empty.", inventory: "captured", sources: false, start: { sheet: "switch" } },
  { id: "unified-sessions", title: "Unified: Kontor Sessions (captured)", summary: "The same captured cohort in Kontor's Sessions. Last visited order is SIMULATED; unknowns stay unknown.", inventory: "captured", sources: false },
  { id: "unified-takeover-outcomes", title: "Unified: take over outcomes (captured, simulated)", summary: "The captured cohort with the switcher open and SIMULATED take over outcomes: each seat reviewed for the first time takes the next of success, no model (review blocked), launch fails (partial; a fresh review finishes it), unknown effect (Check settles it) and preflight refused. Every effect changes page memory only; captured sessions are never renamed.", inventory: "captured", sources: false, start: { sheet: "switch" }, takeoverSim: "sequence" },
  { id: "unified-synthetic-totals", title: "Unified: start or switch (SYNTHETIC totals)", summary: "Public synthetic inventory with SYNTHETIC whole-session token totals for three sessions, one with its output not reported. They are labelled as not read from any host; every other session keeps its totals unknown.", inventory: "integration", sources: true, start: { sheet: "switch" }, syntheticTotals: true },
  { id: "unified-switcher-synthetic", title: "Unified: start or switch (synthetic)", summary: "Public synthetic inventory for edge cases: roles, models, missing reports and long titles, with the switcher open.", inventory: "integration", sources: true, start: { sheet: "switch" } },
  { id: "session-recovery", title: "Native availability and archive (simulated)", summary: "Fictional interrupted/quota/auth/unknown/waiting/children/concurrent/partial-failure cases. Manual review only; no real inventory effects. Bulk takeover remains open.", inventory: "recovery", sources: true, start: { status: "attention", grouping: "flat" } },
  { id: "compact-icons", title: "Compact controls: combined review", summary: "Fictional combined inventory: configured/reported/missing/custom models, absent/zero token reports, stale cases, roles and long titles. Hover or focus controls for help; touch opens exact Details. Source and status semantics remain unchanged.", inventory: "integration", sources: true, start: { grouping: "flat", query: "Model report" } },
  { id: "compact-icons-stale", title: "Compact controls: stale inventory", summary: "The combined fixture host goes offline at 3 seconds; model and counter report age remains unknown. Details preserves all source limits.", inventory: "integration", sources: true, start: { grouping: "flat", query: "Model report" }, hostOfflineAfterMs: 3000 },
  { id: "fleet", title: "Fleet: roles and steps", summary: "Roles, their model steps, room and what changes before it applies. The Kontor answers are SIMULATED; append `&fleet=not-active`, `&fleet=refuse`, `&fleet=timeout`, `&fleet=room-unknown`, `&fleet=slow` or `&fleet=other-files` (other files go live too, with restart).", inventory: "base", sources: true, start: { tab: "Fleet" } },
  { id: "baseline", title: "Baseline", summary: "Default inventory in a plain list; Grouped view opens with one epic open.", inventory: "base", sources: true, settings: EXPANDED },
  { id: "desk-review", title: "PR desk", summary: "Synthetic PRs, evidence, limits and blockers.", inventory: "base", sources: true, start: { tab: "Overview" } },
  { id: "mission-control", title: "Mission Control: priority and decisions", summary: "Fictional combined inventory and recorded decisions: live permission and captured decision together, scope, touch, keyboard and Back checks.", inventory: "integration", sources: true, decisions: true },
  { id: "source-health", title: "Source health", summary: "Large synthetic plan catalog with incomplete reads.", inventory: "base", sources: true, start: { tab: "Settings" } },
  { id: "source-stale", title: "Source health offline", summary: "Retained fixture reads after disconnection.", inventory: "base", sources: true, start: { tab: "Settings" }, hostOfflineAfterMs: 4000 },
  { id: "integrated-review", title: "Combined navigator review", summary: "All applicable plugin changes: timestamps, lifecycle, native desks, compact header and model reports. Sessions and plan catalogs are fictional; 19 real-source reads are separate qualification evidence. Host title overlap is not delivered here.", inventory: "integration", sources: true, start: { grouping: "flat" } },
  { id: "integrated-roles", title: "Combined review: Roles", summary: "Combined fictional inventory in Roles, with exact times and model/report Details.", inventory: "integration", sources: true, settings: { layout: "grouped", grouping: "role", expandedGroups: { "roles/role:SWE": true, "roles/role:QA": true, "roles/role:AUD": true, "roles/role:TPM": true } } },
  { id: "integrated-offline", title: "Combined review: stale", summary: "The combined fictional host goes offline after 3 seconds; timestamps and reports remain explicitly last-known.", inventory: "integration", sources: true, start: { grouping: "flat" }, hostOfflineAfterMs: 3000 },
  { id: "native-desks", title: "Native desk grouping", summary: "Fictional desks: unlabelled members, explicit other workstream, same-named projects, empty workspace and zero-workspace desk.", inventory: "desks", sources: false, settings: { layout: "grouped" } },
  { id: "status-lifecycle", title: "Status and retained history", summary: "13 fictional closed/unarchived earlier errors, including ten absent from the active workspace list; one current error, one explicitly archived and one finished notice.", inventory: "lifecycle", sources: true, start: { status: "earlier_error" } },
  { id: "archived-sessions", title: "Archived sessions", summary: "Sessions with the Archived tile chosen: 12 fictional archived sessions in two projects, newest archived first, with one long title and one archived while it waits for an answer. Every other tile leaves them out.", inventory: "archived", sources: true, start: { tab: "Sessions", status: "archived" } },
  { id: "recorded-child-usage", title: "Recorded child usage", summary: "Synthetic partial child response usage with large compact counts, exact Details and unknown lifetime cumulative.", inventory: "usage", sources: true, syntheticTotals: "recorded-child", start: { query: "Model report" } },
  { id: "model-usage", title: "Models and token reports", summary: "Fictional reports: selected and observed models, opaque routes, missing and zero counts, cache, huge counts, context-only and long IDs. No consumed session total is available.", inventory: "usage", sources: true, start: { query: "Model report" } },
  { id: "model-usage-roles", title: "Models: Roles", summary: "The same fictional reports in Role groups; use each row's Details for source, exact model and exact token counts.", inventory: "usage", sources: true, settings: { layout: "grouped", grouping: "role", expandedGroups: { "roles/role:QA": true, "roles/role:SWE": true } } },
  { id: "model-usage-offline", title: "Models: host offline", summary: "Fictional reports; host goes offline at 4 seconds. Details distinguish last known inventory from unknown report age.", inventory: "usage", sources: true, start: { query: "Model report" }, hostOfflineAfterMs: 4000 },
  { id: "model-usage-updates", title: "Models: scripted updates", summary: "Simulated snapshot updates at 4/8/12/16/20 seconds: replace, duplicate, reset, model switch retaining historical counts, provider switch clearing counts. Never sums reports.", inventory: "usage", sources: true, start: { query: "Model report" }, script: [
    { afterMs: 4000, agentId: "agt_model_report_0", patch: { lastUsage: { inputTokens: 24_800, outputTokens: 640, cachedInputTokens: 20_000 } }, note: "Replace snapshot; no accumulation" },
    { afterMs: 8000, agentId: "agt_model_report_0", patch: { lastUsage: { inputTokens: 24_800, outputTokens: 640, cachedInputTokens: 20_000 } }, note: "Duplicate snapshot; counts unchanged" },
    { afterMs: 12000, agentId: "agt_model_report_0", patch: { lastUsage: { inputTokens: 5, outputTokens: 0 } }, note: "Counters reset; show 5 in and explicit 0 out" },
    { afterMs: 16000, agentId: "agt_model_report_0", patch: { model: "other-model", runtimeInfo: { sessionId: null, provider: "codex", model: "other-model" } }, note: "Configured model switched; report model attribution stays unknown" },
    { afterMs: 20000, agentId: "agt_model_report_0", patch: { provider: "another-route", runtimeInfo: undefined, lastUsage: undefined, model: null }, note: "Provider switched; missing report and model remain unknown" },
  ] },
  { id: "time-view", title: "Times: Sessions", summary: "Fictional recent, old, missing, invalid and future timestamps. Updated includes metadata; Details distinguishes prompt, current-turn and attention times.", inventory: "times", sources: true, start: { query: "time" } },
  { id: "time-roles", title: "Times: Roles", summary: "The same eight fictional sessions grouped by role, with the same Updated values and exact Details.", inventory: "times", sources: true, settings: ROLES, start: { grouping: "role" } },
  { id: "time-stale", title: "Times: stale inventory", summary: "The fixture host goes offline after 3 seconds. Rows switch to absolute timestamps; Details gives the last-read time.", inventory: "times", sources: true, start: { query: "time" }, hostOfflineAfterMs: 3000 },
  { id: "filtered-errors", title: "Filtered: errors", summary: "Only current native errors match. Earlier errors remain reachable through More states, including closed unarchived sessions.", inventory: "base", sources: true, settings: EXPANDED, start: { status: "error" } },
  { id: "needs-input", title: "Filtered: needs input", summary: "Needs input filter on: a task QA session and a desk reviewer.", inventory: "base", sources: true, settings: EXPANDED, start: { status: "needs_input" } },
  { id: "provenance", title: "Search: provenance", summary: "Search “swe”: matches across epics, a desk, a session without a workspace and one with no labels.", inventory: "base", sources: true, settings: EXPANDED, start: { query: "swe" } },
  { id: "empty-results", title: "Empty results", summary: "A search that matches nothing.", inventory: "base", sources: true, settings: EXPANDED, start: { query: "no such session" } },
  { id: "clear-restore", title: "Clear restores the tree", summary: "84 sessions. Open groups, scroll, filter, then clear: the tree and scroll come back.", inventory: "large", sources: true, settings: { ...EXPANDED, layout: "grouped" } },
  { id: "long-list", title: "Long list", summary: "A long day of work: more than 412 sessions, titles from one word to three lines. Scroll, live updates and reconnects.", inventory: "long", sources: true },
  { id: "board-tasks", title: "Board: task sessions", summary: "Plan ASMA-99101 on Board: zero, one and several linked sessions per task.", inventory: "base", sources: true, start: { tab: "Board", sourceId: "plan-99101" } },
  { id: "team-declared", title: "Board: declared teams (simulated)", summary: "Plan ASMA-99101 with SIMULATED team, workflow and risk declarations: parallel QA and AUD, missing roles, a partial declaration and undeclared tasks.", inventory: "base", sources: true, start: { tab: "Board", sourceId: "plan-99101" }, simulatedTeams: true },
  { id: "team-unordered", title: "Board: team without order (simulated)", summary: "Plan ASMA-99102 with SIMULATED declarations: roles with no declared handoff, and a declared team with no session yet.", inventory: "base", sources: true, start: { tab: "Board", sourceId: "plan-99102" }, simulatedTeams: true },
  { id: "parallel-roles", title: "Board: parallel roles", summary: "Plan ASMA-99102: two builders and two QA sessions working at once.", inventory: "base", sources: true, start: { tab: "Board", sourceId: "plan-99102" } },
  {
    id: "simulated-updates", title: "Scripted changes", summary: "Native changes every few seconds from a script (simulated, not live).", inventory: "base", sources: true, start: { tab: "Board", sourceId: "plan-99101" },
    script: [
      { afterMs: 4000, agentId: "agt_qa_99103", patch: { pendingPermissions: [], attentionReason: null, requiresAttention: false, status: "running" }, note: "QA permission answered; running" },
      { afterMs: 8000, agentId: "agt_swe_99103", patch: { status: "idle", requiresAttention: true, attentionReason: "finished" }, note: "SWE finished; idle" },
      { afterMs: 12000, agentId: "agt_aud_99103", patch: { status: "error", requiresAttention: true, attentionReason: "error" }, note: "AUD failed" },
      { afterMs: 16000, agentId: "agt_qa_99104", patch: { status: "running" }, note: "QA started on ASMA-99104" },
    ],
  },
  { id: "role-view", title: "Roles: one level", summary: "Role grouping: one header per role, singletons and No role included. QA gathers case and spacing variants; QA1 stays apart; two sessions disagree with their titles or labels. A session row's Details button gives its full place; one AUD session has a long title and workstream.", inventory: "roles", sources: true, settings: ROLES },
  { id: "role-view-offline", title: "Roles: host goes offline", summary: "Role picked in this view; the host drops at 4 s, saved preferences become unavailable, and the role headers give last known counts.", inventory: "roles", sources: true, settings: ROLES, start: { grouping: "role" }, hostOfflineAfterMs: 4000 },
  { id: "host-offline", title: "Host goes offline", summary: "The host drops after 4 s: last known states, marked stale.", inventory: "base", sources: true, start: { tab: "Board", sourceId: "plan-99101" }, hostOfflineAfterMs: 4000 },
  { id: "keyboard-back", title: "Keyboard: Back shortcut", summary: "The Back shortcut is saved as Cmd+` (Cmd+< on Norwegian). Open another view, then press it to go back one view. It does nothing while you type in Search or with a menu open. Settings › Keyboard changes it and has Test shortcut.", inventory: "base", sources: true, settings: EXPANDED, keyboard: { backShortcut: "cmd-backquote" }, start: { tab: "Board", sourceId: "plan-99101" } },
  { id: "no-sessions", title: "No sessions", summary: "An empty host: Board tasks have no linked sessions.", inventory: "none", sources: true, start: { tab: "Board", sourceId: "plan-99101" } },
  { id: "subagents", title: "Working subagents in the row", summary: "Fictional sessions with every kind of work beside their own turn: subagents only, with a background task, under an idle session, waiting work without a spinner, a working child session and one whose subagents are not reported.", inventory: "subagents", sources: false, start: { tab: "Sessions", grouping: "flat" } },
  { id: "teams", title: "Teams in a lead chat", summary: "Five synthetic placements and 19 specialists in the plugin’s Teams view. Open a chat or review a decision. All changes stay in this page.", inventory: "none", sources: false },
  { id: "goal", title: "Goal in a chat", summary: "One approved goal per lead chat: the same chip above the message box on phone and desktop, drawn with the plugin's own goal view in a synthetic Paseo chat. The row at the top changes the status. Add &goal= and &open=1 to link one view.", inventory: "none", sources: false },
  { id: "kontor-folders", title: "Kontor folders (synthetic)", summary: "SYNTHETIC sessions in the shared Kontor folder projection: Adam conversations for proven LSA/TPM/ADAM leads, Tickets and epic projects with ticket workspaces, shared Advisors/Committees/Investigations per owner, PR Review Reviews/Specialists, PR Keeper Follow-ups, unanimous workstream wrappers, duplicate titles and preserved unresolved reasons. Archived rows remain reachable through the native Archived filter.", inventory: "folders", sources: false, settings: { grouping: "folders", layout: "grouped" }, start: { tab: "Sessions", grouping: "folders" } },
  { id: "kontor-folders-sidebar", title: "Kontor folders: Paseo sidebar", summary: "The same SYNTHETIC folder fixture in the supported kontor-sidebar contribution. It shares the folders without Kontor-only workstream wrappers or lead references, and keeps search, order and filters.", inventory: "folders", sources: false, settings: { grouping: "folders", layout: "grouped" }, start: { sheet: "switch" } },
  { id: "kontor-folders-archived", title: "Kontor folders: archived", summary: "The SYNTHETIC folder fixture with the native Archived filter chosen, showing archived rows are still accessible inside their own folders.", inventory: "folders", sources: false, settings: { grouping: "folders", layout: "grouped" }, start: { tab: "Sessions", status: "archived", grouping: "folders" } },
  { id: "kontor-folders-cleanup", title: "Kontor folders: cleanup review", summary: "The same SYNTHETIC folder fixture with the reachable read-only cleanup investigation open in Sessions. Recommendations and protected rows show reasons, evidence and uncertainty; nothing is archived, edited or relabelled.", inventory: "folders", sources: false, settings: { grouping: "folders", layout: "grouped" }, start: { tab: "Sessions", sheet: "cleanup" } },
  { id: "separate-work", title: "Separate work card", summary: "The real topic-offer card and Separate-work time setting in a synthetic LSA lead chat. State buttons change page memory only; no Paseo host, session or setting is real.", inventory: "separate-work", sources: false, start: { agentId: "agt_lsa_separate_work" } },
];
