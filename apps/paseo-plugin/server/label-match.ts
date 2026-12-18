/**
 * Scope, provenance, routing and supervisor labels a verified lead pins. Harmless host metadata
 * (for example review/takeover routing or parent-server identifiers) is neither authority nor a mismatch.
 */
const PROTECTED_LABEL_KEYS = new Set([
  "role", "epic", "task", "ticket", "title.auto", "persona", "persona.revision", "create.request",
  "orchestration", "workflow", "paseo.parent-agent-id", "supervisor", "write.scope",
]);

/** A Kontor-owned label is always protected; every other protected key is a known scope or provenance field. */
export function isProtectedLabel(key: string): boolean {
  return PROTECTED_LABEL_KEYS.has(key) || key.startsWith("kontor.");
}

/** The protected subset of a trusted label map, suitable for a successor's carried labels. */
export function protectedLabels(labels: Readonly<Record<string, string>>): Record<string, string> {
  return Object.fromEntries(Object.entries(labels).filter(([key]) => isProtectedLabel(key)));
}

/** Every protected label in `actual` that the trusted map does not pin, including changed, missing and extra keys. */
export function protectedLabelDifferences(
  actual: Record<string, string> | null | undefined,
  expected: Readonly<Record<string, string>>,
): string[] {
  const labels = actual ?? {};
  const differences: string[] = [];
  for (const [key, value] of Object.entries(expected)) {
    if (!isProtectedLabel(key)) continue;
    if (labels[key] !== value) differences.push(`Label ${key} reads ${labels[key] ?? "missing"}.`);
  }
  for (const key of Object.keys(labels)) {
    if (isProtectedLabel(key) && !Object.prototype.hasOwnProperty.call(expected, key)) {
      differences.push(`Unexpected label ${key} reads ${labels[key] ?? "missing"}.`);
    }
  }
  return differences;
}

/** The first protected-label mismatch, or null. Unprotected host metadata is ignored and never carried as authority. */
export function protectedLabelDifference(
  actual: Record<string, string> | null | undefined,
  expected: Readonly<Record<string, string>>,
): string | null {
  return protectedLabelDifferences(actual, expected)[0] ?? null;
}
