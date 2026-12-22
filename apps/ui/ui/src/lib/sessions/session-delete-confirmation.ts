import { isIncognitoSessionKey } from "../../../../src/shared/incognito-session-key.js";
import { t } from "../../i18n/index.ts";
import { registerSessionDeletionEnglish } from "../../i18n/locales/en-session-deletion.ts";

registerSessionDeletionEnglish();

export function sessionDeleteConfirmationMessage(
  sessions: readonly { key: string; incognito?: boolean }[],
): string {
  const incognitoCount = sessions.filter(
    (session) => session.incognito === true || isIncognitoSessionKey(session.key),
  ).length;
  if (sessions.length === 1) {
    return t(
      incognitoCount
        ? "sessionsView.deleteIncognitoSessionConfirm"
        : "sessionsView.deleteSessionConfirm",
    );
  }
  return t(
    incognitoCount === 0
      ? "sessionsView.deleteSessionsConfirm"
      : incognitoCount === sessions.length
        ? "sessionsView.deleteIncognitoSessionsConfirm"
        : "sessionsView.deleteMixedSessionsConfirm",
  );
}

/** Most chat names listed in the notice; the rest are counted. */
const MAX_NAMED_CHILDREN = 3;

/**
 * POLYMIND: the notice after a delete that also removed forks or sub-chats (the server's `removedChildren`), naming
 * them (S2-27). Null when nothing else was deleted.
 */
export function sessionDeleteChildrenNotice(
  children: readonly { key: string; title?: string | null }[] | undefined,
): string | null {
  const names = (children ?? [])
    .map((child) => child.title?.trim() || child.key)
    .filter((name) => name.length > 0)
    .map((name) => `“${name}”`);
  if (names.length === 0) {
    return null;
  }
  const shown = names.slice(0, MAX_NAMED_CHILDREN).join(", ");
  return names.length > MAX_NAMED_CHILDREN
    ? t("sessionsView.deleteSessionChildrenRemovedMore", {
        names: shown,
        count: String(names.length - MAX_NAMED_CHILDREN),
      })
    : t("sessionsView.deleteSessionChildrenRemoved", { names: shown });
}
