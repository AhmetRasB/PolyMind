// Native folder picking. The desktop (Tauri) host implements `polymind.projects.pickFolder` and answers with the
// chosen path; the browser dev server answers `{ unsupported: true }` and callers fall back to the in-page browser.
type Requester = { request<T>(method: string, params?: unknown): Promise<T> };
type PickResult = { path?: string | null; cancelled?: boolean; unsupported?: boolean };

/** Returns the picked folder path, or null when the caller should use the in-page folder browser. */
export async function pickPolymindFolder(client: Requester): Promise<string | null> {
  try {
    const result = await client.request<PickResult>("polymind.projects.pickFolder", {});
    return typeof result?.path === "string" && result.path ? result.path : null;
  } catch {
    return null;
  }
}
