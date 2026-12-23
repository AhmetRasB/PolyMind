// POLYMIND: the id this window gives the server as `client.instanceId` (S2-90). The server keys a screen's
// Devices alias on it (crates/pm-ui-server clients.rs device_id), and a new id on every page load lost the alias
// on reload. The id is kept per tab across reloads: it is written to sessionStorage only when the page goes away
// and removed again on load, so a duplicated tab (which copies sessionStorage while the page is live) still gets
// its own id and every tab stays its own screen.

import { getSafeSessionStorage } from "../local-storage.ts";
import { generateUUID } from "../lib/uuid.ts";

const STORAGE_KEY = "polymind.ui-instance-id";
const VALID_ID = /^[A-Za-z0-9-]{8,64}$/u;

type Flags = Pick<Storage, "getItem" | "setItem" | "removeItem">;
type PageEvents = Pick<Window, "addEventListener">;

let current: string | undefined;

export function stableInstanceId(
  storage: Flags | null = getSafeSessionStorage(),
  page: PageEvents | null = typeof window === "undefined" ? null : window,
  newId: () => string = generateUUID,
): string {
  if (current) {
    return current;
  }
  let saved: string | null = null;
  try {
    saved = storage?.getItem(STORAGE_KEY) ?? null;
    storage?.removeItem(STORAGE_KEY);
  } catch {
    // storage blocked: a fresh id each load, as before
  }
  const id = saved && VALID_ID.test(saved) ? saved : newId();
  current = id;
  page?.addEventListener("pagehide", () => {
    try {
      storage?.setItem(STORAGE_KEY, id);
    } catch {
      // storage blocked or full
    }
  });
  return id;
}

/** Tests only: forget the id of this module instance. */
export function resetStableInstanceIdForTest(): void {
  current = undefined;
}
