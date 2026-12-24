import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";

vi.mock("react-native", () => ({ Text: "Text", View: "View", Pressable: "Pressable" }));
vi.mock("../client/page-controls", () => ({ CONTROL_HEIGHT: 40 }));

import { SidebarFailureBoundary, failurePlace } from "../client/sidebar-failure";

type Instance = { state: { failure: { message: string; at: string } | null }; props: Record<string, unknown>; setState: (next: unknown) => void; render: () => unknown;
  componentDidCatch: (error: unknown, info: { componentStack: string }) => void; componentDidUpdate: (previous: unknown) => void };
const Boundary = SidebarFailureBoundary as unknown as { new (props: unknown): Instance; getDerivedStateFromError: (error: unknown) => Instance["state"] };
const mount = (resetKey = "a") => {
  const instance = new Boundary({ colors: {}, resetKey, children: "sidebar" });
  instance.setState = (next) => { const value = typeof next === "function" ? next(instance.state) : next; if (value) instance.state = { ...instance.state, ...value }; };
  return instance;
};

describe("Kontor sidebar failure", () => {
  it("draws the sidebar until it fails, then the reason instead of nothing", () => {
    const view = mount();
    expect(view.render()).toBe("sidebar");
    view.state = Boundary.getDerivedStateFromError(new Error("undefined is not a function"));
    vi.spyOn(console, "warn").mockImplementationOnce(() => {});
    view.componentDidCatch(new Error("undefined is not a function"), { componentStack: "\n    at DenseSessionRow (x:1:2)\n    at HostSidebar (x:3:4)" });
    const drawn = JSON.stringify(view.render());
    expect(drawn).toContain("undefined is not a function");
    expect(drawn).toContain("DenseSessionRow < HostSidebar");
  });

  it("draws the sidebar again when another session opens, and not before", () => {
    const view = mount("b");
    view.state = Boundary.getDerivedStateFromError("plain text");
    view.componentDidUpdate({ resetKey: "b" });
    expect(view.state.failure?.message).toBe("plain text");
    view.componentDidUpdate({ resetKey: "a" });
    expect(view.render()).toBe("sidebar");
  });

  it("names nothing it cannot read, and stays free of class syntax for native", () => {
    expect(failurePlace("text", null)).toBe("");
    expect(readFileSync(fileURLToPath(import.meta.resolve("../client/sidebar-failure.tsx")), "utf8")).not.toMatch(/^\s*(export )?class /m);
  });
});
