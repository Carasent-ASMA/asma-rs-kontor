# Kontor plugin web prototype

This is a web rendering of the real Kontor plugin source on React Native Web,
with a synthetic Paseo host. It is **not the native Paseo app**. Nothing is
installed into Paseo. Reloading resets fixture sessions, settings and receipts.
Working as uses this isolated web origin's browser storage.

The entry imports `../paseo-plugin/index.client.tsx` directly. There is no copied
plugin client. [Source-sync audit](SOURCE-SYNC.md) pins the source and records
the reference delta, retained files and remaining boundaries.

## Goal of a lead chat

Use `?scenario=goal` for the chip above the message box and the plugin's own
goal view, `client/goal-view.tsx`, in a synthetic lead chat. The buttons at the
top change the status. Add `&goal=start`, `&goal=needs` or another status and
`&open=1` to link one view. No goal reaches a Paseo host.

## Teams in a lead chat

Open `?embed=1&scenario=teams` to preview five fictional runs with nineteen
specialists. The chat uses the plugin's chip text and `client/teams-view.tsx`.
The surrounding chat, specialist navigation and Goal replies are simulated
locally. Reload to reset. Append `&open=1` for the sheet or `&teamState=partial`,
`empty`, `loading`, `error`, `long`, `changed`, `uncertain` or `another` for alternate states.
`long` includes two runs of one ticket and duplicate roles.
Use `&teamState=automatic` for fourteen synthetic native chats across three tickets.
The last ticket includes two engineers and two testers. The browser check follows
both the role indicator and roster row to each of the fourteen chat targets.

After building the prototype, run
`EVIDENCE_DIR=/path/outside/checkout node apps/kontor-prototype/scripts/teams.browser.mjs`
from the repository root. It uses the workspace Playwright dependency. Optionally
set `PLAYWRIGHT` to an absolute Playwright module path and `CHROMIUM` to the browser
executable. The script serves the build from disk, blocks external requests and
checks phone and desktop layouts in both themes at normal and enlarged text sizes.
These screenshots and interactions cover browser simulation only.

## Separate-work card preview

Use `?scenario=separate-work` for a synthetic LSA lead chat carrying the real
`client/topic-offer.tsx` card and the real Separate-work time setting; the state
buttons change page memory only and reach no Paseo host. Run `pnpm --filter @carasent/kontor-paseo-plugin-prototype dev` and open `http://127.0.0.1:58141/?embed=1&scenario=separate-work`.

## AI capacity preview

Use `?scenario=integrated-review` for synthetic host-wide reports in Overview
and Settings. Compare two Codex accounts, a Claude account and **Other reports**.
**History** shows synthetic used-percent series with a gap, a reset boundary, a
stale reading without a percentage, a limit episode, an account block
estimate and both matched and unmatched move receipts in the period view.
Change **Last**, the calendar presets or the **Weekly** /
**5 hours** / **Models** / **All windows** switches, open **Custom**, filter
providers or accounts and page the exact values. **OpenCode usage** includes a
connected provider without usage, historical
usage, missing prices and a separate balance. Switch periods and metrics,
then expand a provider for its models. Open Details for the Codex model report in Sessions or Start
or switch to see an account move and a linked continuation. Append
`&capacity=partial` for incomplete discovery and unavailable stats, or
`&capacity=empty`, `unavailable`, `pending`, `unsupported` or `timeout` to
exercise incomplete data; the same modes gate the history read. `&capacity=stale-records`
shows an imported records snapshot materially older than the period with delay
totals marked incomplete. The last two affect only ZeroSub. Use `&capacity=large`
to compare abbreviated and exact counts or `&capacity=many` to page through affected sessions.

After building the prototype, run the focused check from the repository root
with `EVIDENCE_DIR` outside the checkout and optionally `CHROMIUM` set to the
browser executable. Run `node apps/kontor-prototype/scripts/capacity.browser.mjs`.
It uses the workspace Playwright dependency and a temporary loopback server.
It captures the settled History chart at phone and desktop widths and asserts
the panel and the next sibling do not overlap. It reports the fixture's missing
PR desk and shared work catalog projections separately from errors in the
account flows.

## Epic portfolio effectiveness

Open **Overview → Epic portfolio** in `?scenario=integrated-review`.
The section counts only reported pilot tasks in filtered epics. Compare
known zeros with partial cost coverage. **Scope and measures** explains
the denominators. Append `&quality=empty` for no matching reports or
`&quality=unavailable` for a failed read with a retry button. The fixture
reads no live Fleet data.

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
- `layout=both|phone|desktop|custom`
- `width=320..3840&height=320..3840&pointer=touch` with `layout=custom` only
  (defaults: 1280 × 800 with a mouse). A preset sets the pointer too; any other
  size keeps the last one, and the line under the frame names it
- `sidebar=paseo|kontor`
- `hosts=1|2` (the studio defaults to 2, a single embed to 1)
- `embed=1&pointer=coarse|fine` for a single standalone frame

**Custom size** shows one frame at any size. Drag its right edge, bottom edge or
corner, type a size or choose a preset; the page inside keeps its state. Arrow
keys on a handle or size field step 10 px, with Shift 1 px, to find an exact
breakpoint. **100%**, the default, scrolls; **Fit** scales the frame down to show all of it.

## Host substitutions

- `sdk-client.ts`: fixture host discovery and settings; reuses real SDK hooks/RPC
  validation, supplied with an in-memory Paseo API.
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
- `shell.tsx`, `plugin-host.ts`: call the real contribution entry and render its
  screen. Opening a session/workspace shows a host shim instead of a conversation.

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

## Reorder session groups

Open `http://127.0.0.1:58142/?embed=1&scenario=integrated-review&sidebar=kontor` after
building and starting the preview as above (the editing server uses
`http://127.0.0.1:58141/?embed=1&scenario=integrated-review&sidebar=kontor`).
Open Filter in the sidebar to reorder session groups; the saved order stays in this
browser's storage across reload.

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
| `fleet` | Fleet: fictional roles, full names, replace a model and grouped review (simulated) |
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
| `archived-sessions` | Sessions with the Archived tile chosen: 12 archived sessions in two projects, one with an archived conflict |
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
