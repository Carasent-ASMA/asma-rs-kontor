import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("react", () => ({ useSyncExternalStore: (_subscribe: unknown, read: () => unknown) => read() }));
vi.mock("react-native", () => ({ Text: "Text", View: "View" }));
vi.mock("../client/anchored-menu", () => ({ MenuItem: "MenuItem" }));

import { selectSessionServer, useSessionServer } from "../client/session-server";

afterEach(() => { selectSessionServer(undefined); });

describe("shared browser server selection", () => {
  it("keeps one choice across separately evaluated Kontor installations", async () => {
    selectSessionServer(undefined);
    expect(useSessionServer()).toBeUndefined();

    // Paseo evaluates each host's installation as its own module instance; a second evaluation must still see
    // the first one's choice, as the sidebar, screen and composer popover can come from different hosts.
    selectSessionServer("srv_b");
    expect(useSessionServer()).toBe("srv_b");
    vi.resetModules();
    const other = await import("../client/session-server");
    expect(other.useSessionServer()).toBe("srv_b");

    other.selectSessionServer("srv_a");
    expect(useSessionServer()).toBe("srv_a");
    expect(other.useSessionServer()).toBe("srv_a");

    other.selectSessionServer(undefined);
    expect(useSessionServer()).toBeUndefined();
  });
});
