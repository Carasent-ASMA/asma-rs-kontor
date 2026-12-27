import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { describe, expect, it } from "vitest";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const files = [path.join(root, "index.client.tsx"), ...fs.readdirSync(path.join(root, "client"), { recursive: true, encoding: "utf8" })
  .filter((file) => /\.tsx?$/.test(file)).map((file) => path.join(root, "client", file))];

/** Every number an expression can produce: both arms of a condition, and file constants by name. */
function values(node: ts.Expression, constants: ReadonlyMap<string, ts.Expression>): (number | null)[] {
  if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node)) return values(node.expression, constants);
  if (ts.isNumericLiteral(node)) return [Number(node.text)];
  if (ts.isConditionalExpression(node)) return [...values(node.whenTrue, constants), ...values(node.whenFalse, constants)];
  if (ts.isBinaryExpression(node)) {
    const [left, right] = [values(node.left, constants), values(node.right, constants)], sign = node.operatorToken.kind === ts.SyntaxKind.PlusToken ? 1 : node.operatorToken.kind === ts.SyntaxKind.MinusToken ? -1 : 0;
    return sign ? left.flatMap((a) => right.map((b) => a === null || b === null ? null : a + sign * b)) : [null];
  }
  const named = ts.isIdentifier(node) ? constants.get(node.text) : undefined;
  return named ? values(named, constants) : [null];
}

/** Kontor's text floor: nothing below 12px, and 12px text always sits on a 16px line. */
describe("text scale", () => {
  const small: string[] = [], lines: string[] = [], chart: string[] = [];
  let sizes = 0;
  for (const file of files) {
    const source = ts.createSourceFile(file, fs.readFileSync(file, "utf8"), ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
    const constants = new Map(source.statements.filter(ts.isVariableStatement).flatMap((statement) => statement.declarationList.declarations)
      .flatMap((declaration) => ts.isIdentifier(declaration.name) && declaration.initializer ? [[declaration.name.text, declaration.initializer] as const] : []));
    const at = (node: ts.Node) => `${path.relative(root, file).replaceAll("\\", "/")}:${source.getLineAndCharacterOfPosition(node.getStart()).line + 1} ${node.getText()}`;
    const visit = (node: ts.Node, input: boolean): void => {
      if (ts.isJsxSelfClosingElement(node) || ts.isJsxOpeningElement(node)) input = node.tagName.getText() === "TextInput";
      if (ts.isObjectLiteralExpression(node)) {
        const property = (name: string) => node.properties.find((entry): entry is ts.PropertyAssignment => ts.isPropertyAssignment(entry) && entry.name.getText() === name);
        const size = property("fontSize"), line = property("lineHeight");
        if (size) {
          sizes++;
          const found = values(size.initializer, constants);
          if (found.some((value) => value !== null && value < 12)) small.push(at(size));
          // A single-line input centres its own text, so only drawn text carries the line.
          if (!input && found.includes(12) && !(line && values(line.initializer, constants).includes(16))) lines.push(at(size));
        }
      }
      // SVG chart labels: text(x, y, value, color, anchor, size, weight), and its default size.
      if (ts.isCallExpression(node) && node.expression.getText() === "text" && node.arguments[5] && values(node.arguments[5], constants).some((value) => value !== null && value < 12)) chart.push(at(node));
      if (ts.isParameter(node) && node.name.getText() === "size" && node.initializer && path.basename(file).includes("chart") && values(node.initializer, constants).some((value) => value !== null && value < 12)) chart.push(at(node));
      ts.forEachChild(node, (child) => visit(child, input));
    };
    visit(source, false);
  }

  it("draws no text below 12px", () => { expect(sizes).toBeGreaterThan(400); expect(small).toEqual([]); });
  it("puts every 12px text on a 16px line", () => { expect(lines).toEqual([]); });
  it("draws no chart label below 12px", () => { expect(chart).toEqual([]); });
});
