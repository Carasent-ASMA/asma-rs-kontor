import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { describe, expect, it } from "vitest";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "client");
const files = fs.readdirSync(root, { recursive: true, encoding: "utf8" }).filter((file) => file.endsWith(".tsx")).map((file) => file.replaceAll("\\", "/")).sort();

/** Pressables that are not a button, select or field, so they keep their own height: how many a file has, and what they are. */
const OTHER: Record<string, readonly [number, string]> = {
  "ai-capacity.tsx": [4, "section headers and account rows"],
  "anchored-menu.tsx": [2, "backdrop and menu rows"],
  "board-sessions.tsx": [1, "session lines on a card"],
  "capacity-history.tsx": [2, "chart and series rows"],
  "dense-session-row.tsx": [1, "session row"],
  "fleet-page.tsx": [1, "role row"],
  "goal-control.tsx": [1, "waiting goal row"],
  "goal-view.tsx": [1, "review card"],
  "graph-page.tsx": [1, "board card"],
  "host-monitor/footer.tsx": [1, "item in Paseo's own footer"],
  "mobile-quick-chooser.tsx": [1, "quick filter rows with their meaning"],
  "model-picker.tsx": [3, "model rows"],
  "organization-row.tsx": [1, "group row"],
  "overview-page.tsx": [5, "session, waiting goal, section and epic rows"],
  "plan-graph/graph.tsx": [1, "plan card"],
  "pr-desk-panel.tsx": [1, "pull request row"],
  "project-panel.tsx": [1, "project and folder rows"],
  "provider-usage.tsx": [1, "provider row"],
  "read-only-pages.tsx": [1, "record row"],
  "search-picker.tsx": [1, "option row"],
  "session-actions-menu.tsx": [1, "menu row"],
  "session-scope-selector.tsx": [1, "option row"],
  "source-lookup.tsx": [1, "source row"],
  "start-switch-sheet.tsx": [2, "device note and session row"],
  "teams-role-cards.tsx": [1, "role card"],
  "tokenomics-charts.tsx": [1, "chart"],
  "tokenomics-choice.tsx": [1, "option row"],
  "tokenomics-mobile-table.tsx": [1, "table row"],
  "tokenomics-mobile.tsx": [1, "page row"],
  "tokenomics-page.tsx": [6, "table headers, cells and rows, links in text, notices"],
  "usage-overview.tsx": [2, "chart column and usage row"],
};

/** Kontor's one control height: every button, select and single-line field takes CONTROL_HEIGHT, never a number of its own. */
describe("control height", () => {
  const inputs: string[] = [], pressables: Record<string, string[]> = {};
  let controls = 0;
  for (const file of files) {
    const source = ts.createSourceFile(file, fs.readFileSync(path.join(root, file), "utf8"), ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
    const declared = new Map<string, string>();
    const collect = (node: ts.Node): void => { if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) declared.set(node.name.text, node.initializer.getText()); ts.forEachChild(node, collect); };
    collect(source);
    // A style is often a shared constant, spread or height variable of the same file: follow the names it uses, two steps deep.
    const usesHeight = (text: string, depth = 0): boolean => /\bCONTROL_HEIGHT\b/.test(text)
      || depth < 2 && [...text.matchAll(/\b[a-zA-Z_]\w*\b/g)].some(([name]) => { const value = declared.get(name); return value !== undefined && value.length < 1200 && usesHeight(value, depth + 1); });
    const visit = (node: ts.Node): void => {
      if (ts.isJsxSelfClosingElement(node) || ts.isJsxOpeningElement(node)) {
        const tag = node.tagName.getText(), attribute = (name: string) => { const found = node.attributes.properties.find((entry): entry is ts.JsxAttribute => ts.isJsxAttribute(entry) && entry.name.getText() === name); return found && (found.initializer?.getText() ?? "true"); };
        if (tag === "Pressable" || tag === "TextInput" && attribute("multiline") === undefined) {
          if (usesHeight(attribute("style") ?? "")) controls++;
          else {
            const at = `${file}:${source.getLineAndCharacterOfPosition(node.getStart()).line + 1}`;
            if (tag === "TextInput") inputs.push(at); else (pressables[file] ??= []).push(at);
          }
        }
      }
      ts.forEachChild(node, visit);
    };
    visit(source);
  }

  it("gives every single-line field the control height", () => { expect(controls).toBeGreaterThan(80); expect(inputs).toEqual([]); });
  it("gives every button and select the control height; only listed rows, cards and bars differ", () => {
    for (const file of new Set([...Object.keys(OTHER), ...Object.keys(pressables)])) expect(pressables[file]?.length ?? 0, (pressables[file] ?? [file]).join(", ")).toBe(OTHER[file]?.[0] ?? 0);
  });
});
