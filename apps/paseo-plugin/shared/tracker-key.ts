/** Wire grammar only. The server also enforces the selected project for every operation. */
export const ISSUE_KEY = /^[A-Z][A-Z0-9_]{0,31}-[1-9]\d*$/;
export function belongsToProject(key: string, project: string): boolean {
  return ISSUE_KEY.test(key) && key.startsWith(project + "-");
}
