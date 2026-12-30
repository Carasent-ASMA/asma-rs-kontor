import { tmpdir } from "node:os";
import { join } from "node:path";

/** Tests that start the whole plugin must never read or write the goals and records of this computer. */
export default { test: { env: { XDG_STATE_HOME: join(tmpdir(), `kontor-plugin-tests-${process.pid}`) } } };
