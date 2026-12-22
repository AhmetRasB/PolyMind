// POLYMIND: which Devices entry is the one the reader is using. The backend lists this computer as the single node
// (`node.list`, id "this-computer") and every connected screen as a paired device keyed by the screen's
// `client.instanceId` (`device.pair.list`). The page marks the computer and the screen it is shown on.
import { getLocale } from "../../lib/reactive/i18n.ts";

/** The node id the Polymind backend gives this computer (`LOCAL_NODE_ID` in pm-ui-server feat_logs.rs). */
export const LOCAL_NODE_ID = "this-computer";

export type SelfMarker = "computer" | "screen";

/** Which marker the inventory entry `id` gets, given the id this screen connected with. */
export function selfMarkerFor(id: string, selfInstanceId: string | null | undefined): SelfMarker | null {
  const entryId = id.trim().toLowerCase();
  if (!entryId) {
    return null;
  }
  if (entryId === LOCAL_NODE_ID) {
    return "computer";
  }
  const self = selfInstanceId?.trim().toLowerCase();
  return self && self === entryId ? "screen" : null;
}

export function selfMarkerLabel(marker: SelfMarker): string {
  const tr = getLocale() === "tr";
  if (marker === "computer") {
    return tr ? "Bu bilgisayar" : "This computer";
  }
  return tr ? "Bu ekran" : "This screen";
}

export function selfMarkerTitle(marker: SelfMarker): string {
  const tr = getLocale() === "tr";
  if (marker === "computer") {
    return tr ? "Polymind bu bilgisayarda çalışıyor." : "Polymind runs on this computer.";
  }
  return tr ? "Bu sayfayı gösteren ekran." : "The screen showing this page.";
}
