import type { TeamDecision, TeamRun, TeamSnapshot } from "../../../paseo-plugin/shared/team-runs";

/** Synthetic placements. A fresh object per page keeps simulated replies and lost sessions isolated. */
export function teamSnapshot(state = ""): TeamSnapshot {
  const observed = Date.UTC(2026, 11, 31, 10);
  const decision: TeamDecision = {
    goalId: "demo-goal", version: 7, slot: "Architect", kind: "Architecture",
    question: "Should drafts sync across devices?",
    why: "This changes where unfinished answers are stored.",
    recommended: 0,
    reason: "I recommend keeping drafts on this device. It solves accidental data loss without sending unfinished answers to a server.",
    options: [
      { label: "This device only", consequence: "Works offline. Drafts stay on the original device and won’t follow people to another one." },
      { label: "Sync across devices", consequence: "People can resume anywhere. Drafts would be stored on the server, changing the privacy and retention requirements." },
    ],
  };
  const labels = ["Waiting for a storage decision", "Waiting for the design", "Preparing recovery tests", "Waiting for test results"];
  const seats: Record<string, string> = { SA: "Architect", SWE: "Engineer", QA: "Tester", AUD: "Auditor", UX: "Designer", UAT: "Acceptance" };
  const models = ["Opus 4.6", "DeepSeek V4.1 Flash", "Sonnet 4.6", "GPT-6.2", "GPT-6.2"];
  function run(id: string, ticket: number, title: string, template: string, roles: string[], current: number): TeamRun {
    return {
      id, ticket: "DEMO-" + ticket, title, template, templateId: "template-" + id, templateRevision: "v1",
      started: observed - ticket * 1000, revision: 1, decision: current === 0 ? decision : null,
      slots: roles.map((role, index) => ({
        id: seats[role]!, role, stamp: "fixture-" + id + index, agentId: "specialist-" + id + "-" + index, model: models[index]!,
        state: index < current ? "done" : index !== current ? "idle" : current === 0 ? "blocked" : "working",
        detail: current === 0 ? labels[index]! : index < current ? "Verified" : index === current ? "Working on this ticket" : "Waiting for the previous step",
      })),
    };
  }
  const core = ["SA", "SWE", "QA", "AUD"];
  const drafts = run("drafts", 9940, "Protect unsaved drafts", "High-stakes", core, 0);
  const forms = run("forms", 9938, "Save form progress", "Standard", core, 1);
  const runs = [
    drafts, forms,
    run("prompt", 9942, "Design the recovery prompt", "UX", ["UX", "SWE", "QA", "AUD"], 2),
    run("restore", 9939, "Restore a previous version", "Plan, build and verify", [...core, "UAT"], 3),
    run("save", 9941, "Fix the save confirmation", "Tickets basic", ["SWE", "QA"], 2),
  ];
  const snapshot: TeamSnapshot = {
    schema: 1, lead: "10000000-0000-4000-8000-000000000001", serverId: "demo-host", project: "DEMO",
    workspaceId: "demo-lead", observed, revision: 1, runs, ungrouped: [],
  };
  if (state === "batch") {
    const sample = teamSnapshot("seats").runs[0]!;
    snapshot.runs = [0, 1, 2].map(i => ({ ...sample, id: "batch-" + i, ticket: "DEMO-" + (10001 + i),
      slots: sample.slots.slice(0, i === 2 ? 2 : 9).map(slot => ({ ...slot, agentId: i + "-" + slot.agentId })) }));
    return snapshot;
  }
  if (state === "archive") {
    const closed = teamSnapshot("seats").runs[0]!;
    closed.title = "Preview local session trees";
    closed.slots[0]!.caption = "SWE • DEMO-10002 • Preview local session trees";
    const mixed = teamSnapshot("active-room");
    mixed.runs[0]!.slots[0]!.state = "idle";
    mixed.runs.unshift(closed);
    return mixed;
  }
  if (state === "seats") {
    const team = run("seats", 10002, "", "Direct", ["SWE", "QA", "QA", ...Array(6).fill("AUD")], 1);
    team.title = null;
    team.slots = team.slots.map((s, i) => ({
      ...s, id: "native-" + i, state: "closed", detail: "Session closed",
      model: i === 0 ? "GPT-6.3 Astra" : i === 2 ? "DeepSeek V4.1 Flash" : "Claude Opus 5.6",
      effort: i === 1 ? undefined : i === 2 ? "max" : "xhigh",
    }));
    snapshot.runs = [team];
    return snapshot;
  }
  if (state === "room" || state === "active-room") {
    const active = state === "active-room";
    const roles = active ? ["SWE", "QA", "AUD", "UX"] : ["SWE", "QA"];
    const team = run("room", 10001, "Prevent duplicate reviews when a pull request changes during review", "Direct", roles, 1);
    team.slots = team.slots.map((s, i) => ({
      ...s, caption: "Specialist", state: active ? (["done", "working", "blocked", "permission"] as const)[i]! : "idle",
      detail: active ? ["Verified", "In progress", "Waiting for test results", "Open chat for native controls"][i]! : "No active turn",
      effort: "xhigh", model: ["GPT-6.2", "Sonnet 4.6", "Opus 4.6", "GPT-6.2"][i]!,
    }));
    snapshot.runs = [team];
    if (active) {
      snapshot.ungrouped = [{ agentId: "other", title: "Review notes", workspaceId: "demo-lead", state: "closed" }];
      snapshot.backgroundSessions = [{ agentId: "build", title: "Build monitor", workspaceId: "demo-lead", state: "working" }];
    }
    return snapshot;
  }
  if (state === "automatic") {
    let nextSlot = 0;
    function ticket(id: string, key: number, title: string, roles: string[], current: number, captions: string[]): TeamRun {
      const group = run(id, key, title, "Direct", roles, current);
      return { ...group, templateId: "", templateRevision: "", revision: 0, slots: group.slots.map((slot, index) => ({
        ...slot, id: "native-" + (++nextSlot), caption: captions[index]!, model: models[index % models.length]!,
        state: index === current ? "working" : index === 0 ? "closed" : "idle",
        detail: index === current ? "In progress" : index === 0 ? "Session closed" : "No active turn",
      })) };
    }
    snapshot.runs = [
      ticket("drafts", 9937, "Protect unsaved drafts", ["SA", "SWE", "QA"], 1,
        ["Storage design", "Draft storage", "Recovery checks"]),
      ticket("forms", 9938, "Save form progress", ["SA", "SWE", "QA", "AUD", "UAT"], 2,
        ["Form design", "Save progress", "Form checks", "Form review", "Check the recovery prompt"]),
      ticket("restore", 9939, "Restore a previous version", ["SA", "SWE", "SWE", "QA", "QA", "AUD"], 2,
        ["Version history", "Desktop recovery", "Phone recovery", "Offline checks", "Sync checks", "Version review"]),
    ];
  }
  if (state === "empty") snapshot.runs = [];
  if (state === "partial") {
    drafts.slots[3] = { ...drafts.slots[3]!, state: "unknown", agentId: null, detail: "", model: null };
    forms.slots[1] = { ...forms.slots[1]!, state: "permission", detail: "Waiting for a native permission" };
    snapshot.ungrouped = [{ agentId: "other-specialist", title: "Unassigned specialist", workspaceId: "demo-lead", state: "idle" }];
    snapshot.backgroundSessions = [{ agentId: "build-monitor", title: "Build monitor", workspaceId: "demo-lead", state: "working" }];
  }
  if (state === "another") {
    forms.decision = { ...decision, goalId: "other-goal", question: "Where should form progress be saved?" };
    forms.slots[0] = { ...forms.slots[0]!, state: "blocked", detail: "Waiting for a storage decision" };
  }
  if (state === "long") {
    forms.title = "Recover unfinished changes across multiple open documents when a temporary connection drops during an automatic save";
    runs.push({ ...forms, id: "again", started: observed - 60000,
      slots: forms.slots.map((slot, i) => ({ ...slot, ...(i === 3 ? { id: "Regression", role: "QA" } : {}), agentId: "second-" + i })) });
  }
  return snapshot;
}

/** A simulated readback after the lead acts, separate from the local button press. */
export function afterDecision(snapshot: TeamSnapshot, runId: string, changed: boolean): TeamSnapshot {
  return { ...snapshot, observed: snapshot.observed + 1000, revision: snapshot.revision + 1,
    runs: snapshot.runs.map(run => {
      if (run.id !== runId || !run.decision) return run;
      if (changed) return { ...run, revision: run.revision + 1, decision: {
        ...run.decision, version: run.decision.version + 1, question: "Which devices should keep these drafts?",
      } };
      return { ...run, revision: run.revision + 1, decision: null, slots: run.slots.map((slot, index) => {
        if (index === 0) return { ...slot, state: "done", detail: "Design accepted" };
        if (index === 1) return { ...slot, state: "working", detail: "Implementing draft storage" };
        return slot;
      }) };
    }),
  };
}
