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

export type FolderPick = { kind: "picked"; path: string } | { kind: "cancelled" } | { kind: "fallback" };

/** Like `pickPolymindFolder`, but tells a closed dialog ("cancelled": do nothing) apart from a host without a native
 *  dialog or a failed call ("fallback": show the in-page folder browser). */
export async function pickPolymindFolderResult(client: Requester): Promise<FolderPick> {
  try {
    const result = await client.request<PickResult>("polymind.projects.pickFolder", {});
    if (typeof result?.path === "string" && result.path) {
      return { kind: "picked", path: result.path };
    }
    return result?.cancelled === true ? { kind: "cancelled" } : { kind: "fallback" };
  } catch {
    return { kind: "fallback" };
  }
}
