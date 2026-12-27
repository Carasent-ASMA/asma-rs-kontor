import { existsSync } from "node:fs";
import { realpath } from "node:fs/promises";
import { homedir } from "node:os";
import { isAbsolute, join } from "node:path";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import { readDesk, type DeskSnapshot } from "../shared/pr-desk";
import { configuredRoot, readLiveReport, parseLiveAssignment, readReportFile } from "./tokenomics";

import { projectDesk, type History } from "./desk-projection";
export { projectDesk, deskTrend } from "./desk-projection";

export function deskDirectory(): string {
  const data = process.env.XDG_DATA_HOME || join(homedir(), ".local", "share");
  // The desk inside the Kontor server, or the older one where that has never worked.
  const own = join(data, "kontor", "review-desk");
  const dir = process.env.PR_DESK_DIR
    || (existsSync(join(own, "state.json")) ? own : join(data, "paseo", "desk-projects", "PR-REVIEW"));
  if (dir.startsWith("~/")) return join(homedir(), dir.slice(2));
  if (!isAbsolute(dir)) throw new Error("Invalid desk directory");
  return dir;
}

export async function readDeskSnapshot(folder: string, report: string | null, now = Date.now()) {
  const raw = await readReportFile(join(folder, "state.json"), 64 * 1024 * 1024);
  let history: History | undefined;
  if (report) {
    try {
      history = parseLiveAssignment(await readLiveReport(await realpath(report)));
    } catch { /* Missing history must not hide live desk rows. */ }
  }
  return projectDesk(JSON.parse(raw), now, history);
}

export function contributeDesk(server: PluginServerContext): void {
  // Share one bounded projection across concurrent viewers. Never cache raw desk data.
  let pending: Promise<DeskSnapshot | null> | undefined;
  const read = async () => {
    try {
      const { root } = await configuredRoot();
      if (!root) return null;
      return await readDeskSnapshot(deskDirectory(), root);
    } catch { return null; }
  };
  server.handle(readDesk, async () => {
    pending ??= read().finally(() => { pending = undefined; });
    return pending;
  });
}
