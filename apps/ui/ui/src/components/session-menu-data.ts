import { normalizeOptionalString } from "@openclaw/normalization-core/string-coerce";
import type { GatewaySessionRow } from "../api/types.ts";
import { isMainSessionRow } from "../lib/sessions/session-key.ts";
import type { SessionMenuActionsState, SessionMenuData } from "./session-menu-actions.ts";

export function sessionMenuDataFromRow(
  row: GatewaySessionRow,
  presentation: Pick<
    SessionMenuData,
    "label" | "placementAction" | "isChild" | "pinned" | "pinnable" | "archiving"
  >,
): SessionMenuData {
  return {
    ...presentation,
    target: { key: row.key, agentId: row.agentId },
    sessionId: row.sessionId ?? null,
    snoozedUntil: row.snoozedUntil ?? null,
    unread: row.unread === true,
    hiddenFromInvolvingMe: row.hiddenFromInvolvingMe,
    communication: row.communication,
    effectiveCommunication: row.effectiveCommunication,
    archived: row.archived === true,
    category: normalizeOptionalString(row.category) ?? null,
    icon: normalizeOptionalString(row.icon) ?? null,
    color: normalizeOptionalString(row.color) ?? null,
    categoryClearReturnsToGroups: false,
  };
}

/** POLYMIND: the server never deletes a Main chat, so its menu does not offer it. */
export function sessionMenuOffersDelete(
  state: Pick<SessionMenuActionsState, "session" | "mainKey">,
): boolean {
  return !isMainSessionRow({ key: state.session.target?.key ?? "" }, state.mainKey);
}

export const EMPTY_SESSION_MENU_DATA: SessionMenuData = {
  label: "",
  sessionId: null,
  pinned: false,
  unread: false,
  archived: false,
  snoozedUntil: null,
  category: null,
  icon: null,
  color: null,
  categoryClearReturnsToGroups: false,
};
