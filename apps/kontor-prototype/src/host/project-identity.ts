import { belongsToProject } from "../../../paseo-plugin/shared/tracker-key";
import type { ProjectIdentity } from "../../../paseo-plugin/server/project-identity";

/** Stand-in for the server's `./project-identity`: a browser has no selected config folder, so the fixtures use the plugin's own default. */
export const projectIdentity = (): ProjectIdentity => ({ key: "ASMA", organization: "Carasent-ASMA", site: "https://carasent.atlassian.net" });
export const selectedIssue = (key: string, identity = projectIdentity()): boolean => belongsToProject(key, identity.key);
