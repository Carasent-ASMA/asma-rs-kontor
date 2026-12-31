/** Live source ids mapped to their public display names. Display names are
 * never a storage vocabulary: only CAPACITY_STORED_PROVIDER_NAMES may be
 * written to history.json so the prior plugin version can still read it. */
export const CAPACITY_SOURCES: ReadonlyMap<string, string> = new Map(Object.entries({
  opencode: "OpenCode", codex: "Codex", claude: "Claude", cursor: "Cursor", copilot: "Copilot", kimi: "Kimi", grok: "Grok",
  zai: "Z.ai", "zai-coding-plan": "Z.ai Coding Plan", minimax: "MiniMax", "opencode-go": "OpenCode Go", "openrouter-host": "OpenRouter",
  pi: "Pi", antigravity: "Antigravity",
}));

export const CAPACITY_DISPLAY_PROVIDER_NAMES: ReadonlySet<string> = new Set([...CAPACITY_SOURCES.values(), "Other"]);
/** Exactly the provider vocabulary accepted by the prior capacity history reader. */
export const CAPACITY_STORED_PROVIDER_NAMES: ReadonlySet<string> = new Set(
  [...CAPACITY_SOURCES.values()].filter(name => name !== "OpenCode").concat("Other"),
);
export const CAPACITY_SOURCE_IDS: ReadonlySet<string> = new Set(CAPACITY_SOURCES.keys());

export function safeDisplayProviderName(value: string) {
  return CAPACITY_DISPLAY_PROVIDER_NAMES.has(value);
}
export function safeStoredProviderName(value: string) {
  return CAPACITY_STORED_PROVIDER_NAMES.has(value);
}
