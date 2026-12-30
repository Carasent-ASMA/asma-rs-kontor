# Kontor plugin web prototype

This is a web rendering of the real Kontor plugin source on React Native Web,
with a synthetic Paseo host. It is **not the native Paseo app**. Nothing is
installed into Paseo. Reloading resets fixture sessions, settings and receipts.
Working as uses this isolated web origin's browser storage.

The entry imports `../paseo-plugin/index.client.tsx` directly. There is no copied
plugin client. [Source-sync audit](SOURCE-SYNC.md) pins the source and records
the reference delta, retained files and remaining boundaries.

## Separate-work card preview

Use `?scenario=separate-work` for a synthetic LSA lead chat carrying the real
`client/topic-offer.tsx` card and the real Separate-work time setting; the state
buttons change page memory only and reach no Paseo host. Run `pnpm --filter @carasent/kontor-paseo-plugin-prototype dev` and open `http://127.0.0.1:58141/?embed=1&scenario=separate-work`.

## AI capacity preview

Use `?scenario=integrated-review` for synthetic host-wide reports in Overview
and Settings. Compare two Codex accounts, a Claude account and **Other reports**.
**History** shows synthetic used-percent series with a gap, a reset boundary, a
stale reading without a percentage, a limit episode and an account block
estimate. Change **Last**, the calendar presets or the **Weekly** /
**5 hours** / **Models** / **All windows** switches, open **Custom**, filter
providers or accounts and page the exact values. **OpenCode usage** includes a
connected provider without usage, historical
usage, missing prices and a separate balance. Switch periods and metrics,
then expand a provider for its models. Open Details for the Codex model report in Sessions or Start
or switch to see an account move and a linked continuation. Append
`&capacity=partial` for incomplete discovery and unavailable stats, or
`&capacity=empty`, `unavailable`, `pending`, `unsupported` or `timeout` to
exercise incomplete data; the same modes gate the history read. The last two affect only ZeroSub. Use `&capacity=large`
to compare abbreviated and exact counts or `&capacity=many` to page through affected sessions.

After building the prototype, run the focused check from the repository root
with `EVIDENCE_DIR` outside the checkout and optionally `CHROMIUM` set to the
browser executable. Run `node apps/kontor-prototype/scripts/capacity.browser.mjs`.
It uses the workspace Playwright dependency and a temporary loopback server.
It captures the settled History chart at phone and desktop widths and asserts
the panel and the next sibling do not overlap. It reports the fixture's missing
PR desk and shared work catalog projections separately from errors in the
account flows.

## Fleet page preview

Use `?scenario=fleet` to open the Fleet page with fictional models, roles, chains
and vendor room. The data has a model used by several roles and shared chains,
so **Replace a model** and the grouped review have something to show. The page
draws the real plugin Fleet layout: full model names and aligned step widths on
wide screens, short chips on phones, role step editing, model replacement and
review before apply. The Kontor answers are simulated in page memory and never
write files. Append `&fleet=not-active`, `&fleet=refuse`, `&fleet=timeout`,
`&fleet=room-unknown`, `&fleet=slow` or `&fleet=other-files` (two other
changes, one long, and a service restart) to exercise those states.

The real card **When a vendor is used up** below the room line shows the host
`limit-switch` setting. Its first line is **Your own chats, not Kontor's
workers.**, it shows the chosen choice's sentence on a phone too, and its one
wrapping chip line after **Moves to** lists the LSA and TPM chain vendors
without free and unavailable models: **ChatGPT · auto-review**, **Claude ·
auto**, **OpenCode · choose mode**, plus the muted note **Cursor cannot be used:
Paseo does not say how strict its modes are.** because the synthetic Cursor
host lists no ranked mode. A tap opens that vendor's ranked modes below the
line, also to change a saved mode; modes without a rank are not offered. On an
embed (`?embed=1&scenario=fleet`), add `&limit=wait`, `&limit=move` or
`&limit=ask` to open with that choice selected, and `&modes=saved` to start
with modes saved for Claude and ChatGPT (`auto` and `auto-review`); without it
every chip says **choose mode**. Choosing a choice or a permission mode saves
to the simulated host setting and logs `limit-switch.save`.

The chat scenarios draw the real plugin timeline renderers in the host chat
shim:

- `?scenario=limit-chat-wait` shows the waiting note with made-up times that
  fit together: the limit says **resets 15:30**, and at 15:46 the chat goes on
  with Claude if it has room again, otherwise with ChatGPT.
- `?scenario=limit-chat-resume` shows the same chat after the wait, with
  Claude's room back and Kontor's resume message in the same chat.
- `?scenario=limit-chat-ask` shows **Continue on sol** and **Stay**; pressing
  Continue changes fixture memory only and shows **Continued on sol.**;
  pressing Stay shows **Stayed on Claude.** and drops the buttons.
- `?scenario=limit-chat-back` shows **Claude has room again** with **Back to
  Claude** and **Stay here**; pressing Back changes fixture memory only and
  shows **Moved back to Claude.**; Stay here shows **Stayed here.**

`limit-switch.ask` and `limit-switch.back` are simulated fixture answers, never
a real vendor or chat move.

## Tokenomics report preview

The candidate targets Paseo 0.13.2 or later, matching the SDK used for the native
UI/scrolling contracts and host compiler checks. This preview does not install it.

`?scenario=tokenomics` uses synthetic usage, review and delivery fixtures.
`?scenario=tokenomics-scroll` uses 73 synthetic delivery rows to check continuous
bounded scrolling and complete exports. Copy CSV explicitly writes to this
browser’s clipboard when supported; errors are shown and the harness never reads
the clipboard. Other fixture host effects remain simulated.

Timed Overview previews use the production live-style role timing derived from the
usage ledger's `active` seconds and open on **Hours** and **Role** by default; an
older ledger without `active` falls back to Tokens and omits role timing. It draws
one slim segmented role bar under the selected scope and under every Workstream,
Epic and Task row, with one exact-by-role legend and a shared scale. Each line
toggles its own named role durations and share independently of the row name; role
colours reuse the usage Role palette, with same-colour `Other` roles kept distinct
in the role-time detail. Drill through All work → Workstream → Epic → Task, or group
directly by Epics or Tickets; the selected task keeps its line above sessions.
Open each row's **Role detail** for small or missing roles, epic-only time and
unattributed time. **Coverage & method** holds the scale and method; the rich
scenario also lists seeded missing records and epic-only notes.

Ordinary timed task queries carry bounded PR-only live timelines: recorded role
totals, grouped Oslo-day activity from ledger hours, verified PR opened/merged UTC
timestamps joined by exact issue key from the validated delivery snapshot, and
explicit missing-evidence notes. No spans, QA waits or release timestamps are
inferred from hourly buckets.

`?scenario=tokenomics-stages` additionally attaches the rich synthetic `stages`
fixture — QA rounds, waits, verified releases and seeded missing records — and
keeps its ticket timeline, including QA, PRs, release and missing records, behind a
quiet **Ticket timeline** disclosure. Only this synthetic scenario populates
`stages`; production reads and the plain `tokenomics` scenario use only the live
role-time and PR-only timeline path without demo stages. To reproduce after the frozen install and build:

```sh
pnpm --filter @carasent/kontor-paseo-plugin-prototype build
pnpm --filter @carasent/kontor-paseo-plugin-prototype exec vite preview --host 127.0.0.1 --port 58142 --strictPort
```

Open `http://127.0.0.1:58142/?embed=1&scenario=tokenomics-stages`. Add
`&theme=dark` for the dark palette. All ticket, PR and release records are
fictional; no live source is read. `?scenario=tokenomics` shows the same Overview
with live-style role timing and PR-only task timelines but no synthetic stages.

For report layout diagnostics, append `&textScale=1.3`, `1.5` or `2`. The default
is `1`. The banner labels **SIMULATED TEXT SCALE**; native plugin Text
props and layout scale are emulated, including Kontor’s own navigation. Paseo
host headers remain unscaled. Nested Text inherits unscaled sizes to avoid
double scaling, and opt-out/multiplier caps are respected. This does not qualify
native Dynamic Type, host chrome, keyboards, touch or physical accessibility.
To inspect an existing local report, start the development harness with an
explicit **server-only** root and open `?scenario=tokenomics-local`:

```sh
KONTOR_PLUGIN_TOKENOMICS_ROOT=/srv/example-tokenomics-report node apps/kontor-prototype/node_modules/vite/bin/vite.js --config apps/kontor-prototype/vite.config.ts --port 58143 --strictPort
```

The existing native plugin client calls the same bounded report adapter through
the development server. The server binds loopback, checks Host/Origin, limits
JSON requests to 2 MiB and replies to 32 MiB, validates native RPC contracts,
and disables response caching. Missing configuration returns unavailable.
Report paths and files are never exposed as Vite aliases, allowed filesystem
roots, client environment variables or bundled assets. Static builds keep the
synthetic scenarios; local reports require the development server. The frame
labels local report data and the simulated surrounding Paseo host explicitly.

The Tokenomics browser interaction check attaches to Chrome already started by
`asma debug chrome`. It creates and closes only its own tabs (Node 24; no package
install or separate browser launch):

```sh
EVIDENCE_DIR=/tmp/tokenomics-browser PROTOTYPE_URL=http://127.0.0.1:58143/ node apps/paseo-plugin/test/tokenomics.browser.cjs
```

Paired original-report visual evidence is a separate check on identical input,
content dimensions, theme and selections; a render-count report is not visual
acceptance.

## Run

From the repository root:

```sh
pnpm install --frozen-lockfile
pnpm --filter @carasent/kontor-paseo-plugin-prototype typecheck
pnpm --filter @carasent/kontor-paseo-plugin-prototype test
pnpm --filter @carasent/kontor-paseo-plugin-prototype build
pnpm --filter @carasent/kontor-paseo-plugin-prototype preview
```

The review URL is <http://127.0.0.1:58142/>; the optional editing server (`dev`)
uses port 58141. Both bind only to loopback and refuse an occupied port.
The Content Security Policy blocks all fetch/WebSocket connections. Development
HMR is disabled for that reason; reload after editing.

The studio frames the same source at phone and desktop sizes. Its toolbar selects
scenarios and light/dark appearance. Query parameters:

- `scenario=<id>`
- `theme=light|dark`
- `layout=both|phone|desktop`
- `sidebar=paseo|kontor`
- `hosts=1|2` (the studio defaults to 2, a single embed to 1)
- `embed=1&pointer=coarse|fine` for a single standalone frame

## Host substitutions

- `sdk-client.ts`: fixture host discovery and settings; reuses real SDK
  hooks/RPC validation, supplied with an in-memory Paseo API, and replaces
  `useAgent` with a fixture chat reader so timeline choice cards update.
- `sdk-react-native.tsx`, `sdk-ui.tsx`, `theme.ts`: approximate host chrome,
  icons, modals, toasts and palette. Clipboard and links only enter the host log.
- `react-native.ts`: React Native Web, a web-only hardware Back no-op, the unused
  native Settings import, and logged Linking calls.
- `runtime.ts`: paginated fixture agents, projects and workspaces; source,
  registry, responsibility and Kontor-status RPCs. Unknown calls fail visibly.
- `session-lifecycle.ts`: disposable fixture reviews, archive outcomes (Resume is refused, as on the host),
  exact-ID availability, dispositions and reconciliation. These simulate effects
  only in the page's map; they do not qualify the production server behavior.
- `session-create.ts`: synthetic New LSA options and idempotent outcomes. Creation
  adds a fictional entry to the page's map; it never dispatches a native request.
- `task-team-source.ts`: delegates to the production reader except for explicitly
  marked simulated team scenarios. Those declarations are not an authoritative
  production assignment source.
- `shell.tsx`, `plugin-host.ts`: call the real contribution entry, render its
  screen and registered timeline renderers. Opening a session/workspace shows a
  host shim instead of a conversation; the limit chat scenarios render their
  fixture timeline items through the real renderers.

## Project switch and host selection

The studio connects two servers, each with its own Kontor. Choose **Sidebar: Kontor**,
then tap **Server** at the top of the sidebar to switch between them.
**1 server** hides the switcher, as Kontor does with a single connection.
The parameters below apply to a single frame (`embed=1`).

Use `?scenario=integrated-review&sidebar=kontor` and open **All projects**.
Browse the synthetic home folder, add a shortcut or open Project discovery.
The fixtures keep changes in page memory and do not access the local disk.
Use `?scenario=integrated-review&hosts=2` for a second server with a synthetic
session. Add `&nativePicker=0` to hide the simulated Paseo picker and switch
through Kontor’s project selector. A single host has no server picker.
Add `&kontor=2` to give the second server its own Kontor: it then draws the
sidebar and opens its own page while it is chosen.
Add `&sidebar=kontor&mismatch=1` to the two-host example to browse existing
sessions when the installation identity differs. Local commands stay hidden.
After the build, run `EVIDENCE_DIR=/tmp/kontor-project-check node scripts/project-switch.browser.mjs`
for the desktop, narrow drawer and host selection cases.

## Browser verification

Use an installed Playwright-compatible module and Chromium executable. The
checker launches its own browser with a fresh profile, accepts only the isolated
loopback preview and blocks every request except GETs to that exact origin.
It checks every scenario, current profile/sort controls, synthetic lifecycle
outcomes, selected child-first bulk archive, exact-owner recovery acknowledgement,
metadata-only source loading, K/M/model-route labels and responsive screenshots.
Evidence stays outside the repository.

```sh
node apps/kontor-prototype/scripts/browser-check.mjs \
  --playwright <absolute-installed-module> \
  --executable <absolute-chromium-executable> \
  --origin http://127.0.0.1:58142 \
  --output <outside-repository-evidence-directory>
```

No native device, VoiceOver/TalkBack, packaged Electron or real host/session
check is claimed. Fonts, touch behavior and host chrome remain web approximations.
Start/Switch comes from the current pinned plugin. Its creation options and
New LSA outcome are synthetic; a created session exists only in the fixture map. Bulk takeover remains unavailable in the
pinned production client.

## Retained scenarios

All reference scenario IDs remain available. Each uses fictional data only.

| ID | Scenario |
| --- | --- |
| `fleet` | Fleet: fictional roles, full names, replace a model, grouped review and When a vendor is used up choices and mode chips (simulated) |
| `limit-chat-wait` | Limit chat: fictional waiting note (simulated) |
| `limit-chat-resume` | Limit chat: fictional resumed chat after the wait (simulated) |
| `limit-chat-ask` | Limit chat: fictional Continue on sol / Stay question and messages after a press (simulated) |
| `limit-chat-back` | Limit chat: fictional Claude has room again back offer and messages after a press (simulated) |
| `tokenomics` | Native Tokenomics: all 19 report pages, synthetic usage/review/delivery data; timed Overview opens on Hours and Role with live-type role timing and bounded PR-only task timelines |
| `tokenomics-stages` | Synthetic Overview: interactive role time by row on Hours and Role, coverage, and rich synthetic ticket timelines with QA rounds, waits, verified releases and missing-release example |
| `tokenomics-scroll` | 73 synthetic delivery rows, continuous bounded reads and complete CSV |
| `tokenomics-local` | The same native client over the explicit bounded server-side local report source |
| `tokenomics-offline` | Tokenomics source becomes stale when the synthetic host disconnects |
| `session-recovery` | Native availability and archive (simulated) |
| `compact-icons` | Compact controls: combined review |
| `compact-icons-stale` | Compact controls: stale inventory |
| `baseline` | Baseline |
| `integrated-review` | Combined navigator review |
| `integrated-roles` | Combined review: Roles |
| `integrated-offline` | Combined review: stale |
| `native-desks` | Native desk grouping |
| `status-lifecycle` | Status and retained history |
| `model-usage` | Models and token reports |
| `model-usage-roles` | Models: Roles |
| `model-usage-offline` | Models: host offline |
| `model-usage-updates` | Models: scripted updates |
| `time-view` | Times: Sessions |
| `time-roles` | Times: Roles |
| `time-stale` | Times: stale inventory |
| `filtered-errors` | Filtered: errors |
| `needs-input` | Filtered: needs input |
| `provenance` | Search: provenance |
| `empty-results` | Empty results |
| `clear-restore` | Clear restores the tree |
| `long-list` | Long list: 436 sessions for scroll, live updates and reconnects |
| `board-tasks` | Board: task sessions |
| `team-declared` | Board: declared teams (simulated) |
| `team-unordered` | Board: team without order (simulated) |
| `parallel-roles` | Board: parallel roles |
| `simulated-updates` | Scripted changes |
| `role-view` | Roles: one level |
| `role-view-offline` | Roles: host goes offline |
| `host-offline` | Host goes offline |
| `keyboard-back` | Keyboard: Back shortcut |
| `no-sessions` | No sessions |
