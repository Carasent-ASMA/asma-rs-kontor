import { isValidElement, type ReactNode } from "react";
import * as jsxRuntime from "react/jsx-runtime";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { TopicOffer as Component } from "../client/topic-offer";
import { topicChoice, topicKind, topicOffer } from "../shared/session-create";
import { deferredReact, loadHermesScoped } from "./hermes-scoping";

type Element = { type: unknown; props: Record<string, any>; children?: ReactNode };
type Reply = Record<string, unknown>;
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  vi.useRealTimers();
});

const offer = { id: "11111111-1111-4111-8111-111111111111", topic: "REVIEW STALE PRS",
  handoff: "Decide how to report stale PRs. Open questions: owners. Next step: draft a plan." };

function textOf(node: ReactNode): string {
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(textOf).join("");
  if (isValidElement<Record<string, any>>(node)) return textOf(node.props.children as ReactNode);
  return "";
}
function walk(node: ReactNode, visit: (node: Element) => void) {
  if (Array.isArray(node)) { node.forEach(child => walk(child, visit)); return; }
  if (!isValidElement<Record<string, any>>(node)) return;
  visit(node as unknown as Element);
  walk(node.props.children as ReactNode, visit);
}
const controls = (tree: ReactNode) => {
  const buttons: Array<{ label: string; disabled?: boolean; press(): Promise<unknown> }> = [];
  const texts: string[] = [];
  walk(tree, node => {
    if (node.type === "Action") buttons.push({ label: node.props.label, disabled: node.props.disabled, press: node.props.onPress });
    if (node.type === "Text") texts.push(textOf(node.props.children as ReactNode));
  });
  return { buttons, texts };
};

function mount(rpc: (input: Record<string, unknown>) => Promise<Reply>, data: typeof offer & { key?: string } = offer, dueAt: string | null = null) {
  const { react, render, unmount } = deferredReact();
  cleanups.push(unmount);
  const calls: Array<Record<string, unknown>> = [];
  const respond = vi.fn(async (input: Record<string, unknown>) => { calls.push(input); return await rpc(input); });
  const modules = {
    react,
    "react/jsx-runtime": jsxRuntime,
    "react-native": { Text: "Text", View: "View" },
    "@getpaseo/plugin/client": { useRpc: (contract: { name: string }) => { expect(contract).toBe(topicChoice); return respond; } },
    "../shared/session-create": { topicChoice, topicKind, topicOffer },
    "./page-controls": { Action: "Action" },
    "./session-actions": { handOffOpen: vi.fn(), withdrawHandOff: vi.fn() },
  };
  const { TopicOffer } = loadHermesScoped<{ TopicOffer: typeof Component }>("../client/topic-offer.tsx", modules);
  const open = vi.fn();
  const props = { agentId: "agent-1", item: { data: { ...data, dueAt } }, theme: { colors: { foregroundMuted: "muted" } }, open };
  let tree: ReactNode = render(() => TopicOffer(props as never));
  const settle = async () => {
    for (let i = 0; i < 12; i++) {
      await Promise.resolve();
      tree = render(() => TopicOffer(props as never));
    }
    return controls(tree);
  };
  return {
    calls, open, respond, settle,
    nodes: () => { const found: Element[] = []; walk(tree, node => { if (node.type === "Text") found.push(node); }); return found; },
    view: () => controls(tree),
    async press(label: string) {
      const button = controls(tree).buttons.find(candidate => candidate.label === label);
      expect(button, `button ${label}`).toBeTruthy();
      await button!.press();
      return await settle();
    },
  };
}

const verified = (title = "LSA • EXA-42 • REVIEW STALE PRS") => ({
  state: "started", title, outcome: { requestId: "req", state: "verified", title, agentId: "lead-1", workspaceId: "w1",
    message: "Created and verified.", differences: [], persona: "supported", checkedAt: "2026-01-01T14:32:00.000Z" },
});

describe("separate-work card", () => {
  it("shows the before text at the due time, Open now and Keep it here, and sends no client selection", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 0, 1, 14, 20, 0));
    const dueAt = new Date(2026, 0, 1, 14, 32, 0).toISOString();
    const h = mount(async () => ({ state: "offered", dueAt }), offer, dueAt);
    const view = await h.settle();
    expect(view.texts).toContain("This looks like separate work. A new chat opens at 14:32 unless you choose. This chat keeps working.");
    expect(view.buttons.map(button => button.label)).toEqual(["Open now", "Keep it here"]);
    expect(h.calls).toEqual([{ agentId: "agent-1", offer: { ...offer, dueAt }, action: "read" }]);
    expect(h.calls[0]).not.toHaveProperty("selection");
  });

  it("shows no time when only a click opens", async () => {
    const h = mount(async () => ({ state: "offered", dueAt: null }), offer, null);
    const view = await h.settle();
    expect(view.texts).toContain("This looks like separate work. This chat keeps working.");
    expect(view.texts.join(" ")).not.toMatch(/ at \d\d:\d\d/);
    expect(view.buttons.map(button => button.label)).toEqual(["Open now", "Keep it here"]);
  });

  it("copies the server refusal and waits for a click without promising a timed open", async () => {
    const dueAt = new Date(2026, 0, 1, 14, 32, 0).toISOString();
    const h = mount(async () => ({ state: "refused", message: "Mode plan cannot be carried. Nothing was created." }), offer, dueAt);
    let view = await h.settle();
    expect(view.texts).toContain("Mode plan cannot be carried. Nothing was created.");
    expect(view.texts.join(" ")).not.toContain("A new chat opens");
    expect(view.buttons.map(button => button.label)).toEqual(["Open now", "Keep it here"]);
    view = await h.press("Open now");
    expect(h.calls.at(-1)).toMatchObject({ action: "start", agentId: "agent-1" });
    expect(h.calls.at(-1)).not.toHaveProperty("selection");
  });

  it("shows the opened lead with Open chat and Bring back here", async () => {
    const h = mount(async () => verified(), offer, null);
    const view = await h.settle();
    expect(view.texts).toContain("Opened: LSA • EXA-42 • REVIEW STALE PRS");
    expect(view.texts).not.toContain("Opened by itself.");
    expect(view.buttons.map(button => button.label)).toEqual(["Open chat", "Bring back here"]);
    const openChat = view.buttons[0]!;
    await openChat.press();
  });

  it("reports an automatic opening separately from a click", async () => {
    const h = mount(async () => ({ ...verified(), trigger: "auto" }), offer, null);
    const view = await h.settle();
    expect(view.texts).toContain("Opened: LSA • EXA-42 • REVIEW STALE PRS");
    expect(view.texts).toContain("Opened by itself.");
    expect(view.buttons.map(button => button.label)).toEqual(["Open chat", "Bring back here"]);
  });

  it("reports a key failure on an ADHOC lead and keeps the created lead usable", async () => {
    const title = "LSA • ADHOC • REVIEW STALE PRS";
    const h = mount(async () => ({ ...verified(title), keyFailed: true, keyMessage: "Jira issue EXA-42 is closed; the chat key was not changed." }), offer, null);
    const view = await h.settle();
    expect(view.texts).toContain("Opened: LSA • ADHOC • REVIEW STALE PRS\nThe key could not be set: Jira issue EXA-42 is closed; the chat key was not changed.");
    expect(view.buttons.map(button => button.label)).toEqual(["Open chat", "Bring back here"]);
  });

  it("presses Open chat with the verified outcome", async () => {
    const outcome = verified().outcome;
    const h = mount(async () => ({ state: "started", title: outcome.title, outcome }), offer, null);
    const view = await h.settle();
    await view.buttons.find(button => button.label === "Open chat")!.press();
    expect(h.open).toHaveBeenCalledExactlyOnceWith(outcome);
  });

  it("shows the exact sent text and hides Bring back here for an existing lead", async () => {
    const h = mount(async () => ({ state: "sent", title: "LSA • EXA-123 • Existing work",
      message: "Sent to LSA • EXA-123 • Existing work, which already works on this." }), offer, null);
    const view = await h.settle();
    expect(view.texts).toContain("Sent to LSA • EXA-123 • Existing work, which already works on this.");
    expect(view.buttons).toHaveLength(0);
  });

  it("shows several named leads and opens nothing", async () => {
    const message = "Several chats already work on EXA-123: LSA • EXA-123 • First, LSA • EXA-123 • Second. Nothing was opened. Open the right chat and give it this summary.";
    const h = mount(async () => ({ state: "ambiguous", names: ["LSA • EXA-123 • First", "LSA • EXA-123 • Second"], message }), offer, null);
    const view = await h.settle();
    expect(view.texts).toContain(message);
    expect(view.buttons).toHaveLength(0);
  });

  it("says why Bring back here did nothing when the new lead is still working", async () => {
    const h = mount(async input => input.action === "bringback"
      ? { ...verified(), message: "It is still working. Bring it back here when it has finished; nothing was archived." }
      : verified(), offer, null);
    await h.settle();
    const view = await h.press("Bring back here");
    expect(view.texts).toContain("Opened: LSA • EXA-42 • REVIEW STALE PRS\nIt is still working. Bring it back here when it has finished; nothing was archived.");
    expect(view.buttons.map(button => button.label)).toEqual(["Open chat", "Bring back here"]);
  });

  it("reports a bring-back send error and keeps the new lead", async () => {
    const h = mount(async input => input.action === "bringback"
      ? { ...verified(), message: "Could not send the answer back here: host unavailable. Nothing was archived." }
      : verified(), offer, null);
    await h.settle();
    const view = await h.press("Bring back here");
    expect(view.texts.join(" ")).toContain("Could not send the answer back here: host unavailable. Nothing was archived.");
    expect(view.buttons.map(button => button.label)).toEqual(["Open chat", "Bring back here"]);
  });

  it("keeps both buttons when the archive step failed after bringing the answer back", async () => {
    const h = mount(async input => input.action === "bringback"
      ? { ...verified(), answerSent: true, message: "The answer was sent here, but the new chat could not be archived: archive unavailable" }
      : verified(), offer, null);
    await h.settle();
    const view = await h.press("Bring back here");
    expect(view.texts.join(" ")).toContain("The answer was sent here, but the new chat could not be archived");
    expect(view.buttons.map(button => button.label)).toEqual(["Open chat", "Bring back here"]);
  });

  it("shows only Brought back here and no buttons after it was brought back", async () => {
    const h = mount(async input => input.action === "bringback"
      ? { ...verified(), broughtBack: true, message: "Brought back here." }
      : verified(), offer, null);
    await h.settle();
    const view = await h.press("Bring back here");
    expect(view.texts).toContain("Brought back here.");
    expect(view.texts.join(" ")).not.toContain("Opened:");
    expect(view.buttons).toEqual([]);
  });

  it("re-reads when the due time arrives and reports the lead the timer opened", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 0, 1, 14, 31, 50));
    const dueAt = new Date(2026, 0, 1, 14, 32, 0).toISOString();
    let reads = 0;
    const h = mount(async input => {
      expect(input.action).toBe("read");
      reads += 1;
      return reads === 1 ? { state: "offered", dueAt } : verified();
    }, offer, dueAt);
    expect((await h.settle()).buttons.map(button => button.label)).toEqual(["Open now", "Keep it here"]);
    await vi.advanceTimersByTimeAsync(10_200);
    const view = await h.settle();
    expect(view.texts).toContain("Opened: LSA • EXA-42 • REVIEW STALE PRS");
    expect(view.buttons.map(button => button.label)).toEqual(["Open chat", "Bring back here"]);
  });

  it("re-reads at retryAt and moves a refused card to the next time and then the opened lead", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 0, 1, 5, 20, 0));
    const firstRetryAt = new Date(2026, 0, 1, 5, 20, 5).toISOString();
    const nextRetryAt = new Date(2026, 0, 1, 5, 21, 5).toISOString();
    let reads = 0;
    const h = mount(async input => {
      expect(input.action).toBe("read");
      reads += 1;
      if (reads === 1) return { state: "refused", trigger: "auto", retryAt: firstRetryAt,
        message: "OpenCode: Provider loading. Nothing was created." };
      if (reads === 2) return { state: "refused", trigger: "auto", retryAt: nextRetryAt,
        message: "OpenCode: Provider loading. Nothing was created." };
      return verified();
    }, offer, null);
    let view = await h.settle();
    expect(view.texts).toContain("OpenCode: Provider loading. Nothing was created.\nKontor tries again at 05:20.");
    expect(h.calls).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(6_400);
    await h.settle();
    expect(h.calls).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(100);
    view = await h.settle();
    expect(h.calls).toHaveLength(2);
    expect(view.texts).toContain("OpenCode: Provider loading. Nothing was created.\nKontor tries again at 05:21.");
    await vi.advanceTimersByTimeAsync(60_000);
    view = await h.settle();
    expect(h.calls).toHaveLength(3);
    expect(view.texts).toContain("Opened: LSA • EXA-42 • REVIEW STALE PRS");
    expect(view.buttons.map(button => button.label)).toEqual(["Open chat", "Bring back here"]);
  });

  it("re-reads at retryAt for an unknown outcome and reports when the lead opens", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 0, 1, 5, 20, 0));
    const retryAt = new Date(2026, 0, 1, 5, 20, 5).toISOString();
    let reads = 0;
    const h = mount(async input => {
      expect(input.action).toBe("read");
      reads += 1;
      return reads === 1 ? { state: "started", trigger: "auto", retryAt,
        outcome: { requestId: "req", state: "unknown", title: "LSA • ADHOC • REVIEW STALE PRS", agentId: null, workspaceId: null,
          message: "The creation outcome is unknown.", differences: [], persona: "supported", checkedAt: retryAt },
        message: "The creation outcome is unknown." } : verified();
    }, offer, null);
    let view = await h.settle();
    expect(view.texts).toContain("The creation outcome is unknown.\nKontor tries again at 05:20.");
    await vi.advanceTimersByTimeAsync(6_500);
    view = await h.settle();
    expect(h.calls).toHaveLength(2);
    expect(view.texts).toContain("Opened: LSA • EXA-42 • REVIEW STALE PRS");
    expect(view.buttons.map(button => button.label)).toEqual(["Open chat", "Bring back here"]);
  });

  it("shows Continuing here after Keep it here", async () => {
    const h = mount(async input => input.action === "stay" ? { state: "stayed" } : { state: "offered", dueAt: null }, offer, null);
    await h.settle();
    const view = await h.press("Keep it here");
    expect(view.texts).toEqual(["Continuing here"]);
  });

  it("shows the offer's Jira key as its own muted line under the summary", async () => {
    const h = mount(async () => ({ state: "offered", dueAt: null }), { ...offer, key: "ASMA-99124" }, null);
    const view = await h.settle();
    expect(view.texts).toContain("Jira: ASMA-99124");
    const keyNode = h.nodes().find(node => textOf(node.props.children) === "Jira: ASMA-99124");
    expect(keyNode?.props.style).toMatchObject({ color: "muted" });
  });

  it("says when Kontor will try again while a retry is planned, and omits the line after the last try", async () => {
    const retryAt = new Date(2026, 0, 1, 5, 25, 0).toISOString();
    const h = mount(async () => ({ state: "refused", trigger: "auto", retryAt,
      message: "OpenCode: Provider loading. Nothing was created." }), offer, null);
    let view = await h.settle();
    expect(view.texts).toContain("OpenCode: Provider loading. Nothing was created.\nKontor tries again at 05:25.");
    expect(view.buttons.map(button => button.label)).toEqual(["Open now", "Keep it here"]);
    const g = mount(async () => ({ state: "started", trigger: "auto", retryAt,
      outcome: { requestId: "req", state: "unknown", title: "LSA • ADHOC • REVIEW STALE PRS", agentId: null, workspaceId: null,
        message: "The creation outcome is unknown.", differences: [], persona: "supported", checkedAt: retryAt },
      message: "The creation outcome is unknown." }), offer, null);
    view = await g.settle();
    expect(view.texts).toContain("The creation outcome is unknown.\nKontor tries again at 05:25.");
    const exhausted = mount(async () => ({ state: "refused", trigger: "auto",
      message: "OpenCode: Provider loading. Nothing was created." }), offer, null);
    view = await exhausted.settle();
    expect(view.texts).toContain("OpenCode: Provider loading. Nothing was created.");
    expect(view.texts.join(" ")).not.toContain("Kontor tries again at");
  });
});
