import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { describe, expect, it } from "vitest";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
/** textPrimary itself starts from the accent, so its own file is not read. */
const SOURCE = "session-status-ink.ts";
/** Colors that are not text, or must match a fill beside them. */
const EXCEPTIONS: readonly (readonly [file: string, code: string, reason: string])[] = [
  ["client/plan-graph/graph.tsx", `color: emphasis === "full" || emphasis === "dim" ? colors.foregroundMuted : colors.accent`, "the line of a graph edge, the same as its card's border"],
];

type Named = ReadonlyMap<string, readonly ts.Expression[]>;
/** Whether an expression can produce the accent: through a condition, a fallback, `readableInk`, or a constant or function of this file. */
function takesAccent(node: ts.Expression, named: Named, seen: readonly ts.Node[] = []): boolean {
  if (seen.includes(node)) return false;
  const any = (...nodes: readonly ts.Expression[]) => nodes.some((next) => takesAccent(next, named, [...seen, node]));
  if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node) || ts.isNonNullExpression(node)) return any(node.expression);
  if (ts.isConditionalExpression(node)) return any(node.whenTrue, node.whenFalse);
  if (ts.isBinaryExpression(node)) return any(node.left, node.right);
  if (ts.isPropertyAccessExpression(node)) return node.name.text === "accent";
  if (ts.isIdentifier(node)) return any(...named.get(node.text) ?? []);
  if (!ts.isCallExpression(node) || !ts.isIdentifier(node.expression)) return false;
  return node.expression.text === "readableInk" ? any(node.arguments[0]!) : any(...named.get(node.expression.text) ?? []);
}

/** The places in one file where a text or icon color, a palette's foreground, or a color a function returns is the accent. */
function accentTexts(file: string, code: string): { line: number; code: string }[] {
  const source = ts.createSourceFile(file, code, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
  const named = new Map<string, ts.Expression[]>(), found: { line: number; code: string }[] = [];
  const add = (name: string, value: ts.Expression) => { named.set(name, [...named.get(name) ?? [], value]); };
  const collect = (node: ts.Node, owner?: string): void => {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) {
      owner = node.name.text;
      if (ts.isArrowFunction(node.initializer) && !ts.isBlock(node.initializer.body)) add(owner, node.initializer.body);
      else add(owner, node.initializer);
    }
    if (ts.isFunctionDeclaration(node) && node.name) owner = node.name.text;
    if (ts.isReturnStatement(node) && node.expression && owner) add(owner, node.expression);
    ts.forEachChild(node, (child) => collect(child, owner));
  };
  collect(source);
  const visit = (node: ts.Node): void => {
    let value: ts.Expression | undefined;
    if (ts.isPropertyAssignment(node) && ["color", "foreground"].includes(node.name.getText())) value = node.initializer;
    else if (ts.isJsxAttribute(node) && node.name.getText() === "color" && node.initializer && ts.isJsxExpression(node.initializer)) value = node.initializer.expression;
    else if (ts.isReturnStatement(node)) value = node.expression;
    if (value && takesAccent(value, named)) found.push({ line: source.getLineAndCharacterOfPosition(node.getStart()).line + 1, code: node.getText() });
    ts.forEachChild(node, visit);
  };
  visit(source);
  return found;
}

describe("primary text", () => {
  it("follows the accent through conditions, readableInk, constants and functions, and leaves fills alone", () => {
    const count = (code: string) => accentTexts("sample.tsx", code).length;
    expect(count("<Text style={{ color: colors.accent }} />")).toBe(1);
    expect(count("<Text style={{ color: on ? readableInk(colors.accent, colors, 4.5) : colors.foreground }} />")).toBe(1);
    expect(count("const ink = on ? theme.colors.accent : undefined; <Icon color={ink ?? colors.foreground} />")).toBe(1);
    expect(count("const inkOf = () => colors.accent; <Icon color={inkOf()} />")).toBe(1);
    expect(count("function ink() { return colors.accent; }")).toBe(1);
    expect(count("<Txt colors={{ ...colors, foreground: colors.accent }} />")).toBe(1);
    expect(count("<View style={{ backgroundColor: colors.accent, borderColor: colors.accent }}><Text style={{ color: colors.accentForeground }} /><Icon color={textPrimary(colors)} /></View>")).toBe(0);
  });

  it("takes textPrimary, never the accent, in every client file", () => {
    const files = ["index.client.tsx", ...fs.readdirSync(path.join(root, "client"), { recursive: true, encoding: "utf8" }).map((file) => `client/${file.replaceAll("\\", "/")}`)]
      .filter((file) => /\.tsx?$/.test(file) && !file.endsWith(SOURCE));
    expect(files.length).toBeGreaterThan(100);
    const used = new Set<string>(), wrong: string[] = [];
    for (const file of files) {
      const code = fs.readFileSync(path.join(root, file), "utf8"), lines = code.split(/\r?\n/);
      for (const place of accentTexts(file, code)) {
        const exception = EXCEPTIONS.find(([where, text]) => where === file && lines[place.line - 1]!.includes(text) && text.includes(place.code));
        if (exception) used.add(exception[1]); else wrong.push(`${file}:${place.line} ${place.code.slice(0, 160)}`);
      }
    }
    expect(wrong).toEqual([]);
    // An exception whose code is gone goes too.
    expect(EXCEPTIONS.map(([, text]) => text).filter((text) => !used.has(text))).toEqual([]);
  });
});
