import type { TranslationMap } from "../lib/types.ts";
import { en } from "./en.ts";

const enSessionDeletion = {
  sessionsView: {
    deleteSessionTitle: "Delete “{session}”?",
    // POLYMIND: the Polymind server keeps no archived copy, and deletes forks and sub-chats with the chat (S2-27).
    deleteSessionConfirm:
      "This deletes the chat and its history for good. Chats forked or started from it are deleted too. Work on any attached device stops first.",
    deleteSessionsTitle: "Delete {count} sessions?",
    deleteSessionsConfirm:
      "This deletes the chats and their history for good. Chats forked or started from them are deleted too. Work on any attached devices stops first.",
    deleteIncognitoSessionConfirm:
      "This deletes the incognito session and its chat history without an archive. Work on any attached device stops first.",
    deleteIncognitoSessionsConfirm:
      "This deletes the incognito sessions and their chat history without an archive. Work on any attached devices stops first.",
    deleteMixedSessionsConfirm:
      "This deletes the chats and their history for good, incognito ones included. Chats forked or started from them are deleted too. Work on any attached devices stops first.",
    deleteSessionChildrenRemoved: "Also deleted with it: {names}.",
    deleteSessionChildrenRemovedMore: "Also deleted with it: {names} and {count} more.",
  },
} satisfies TranslationMap;

export const registerSessionDeletionEnglish = Object.assign(
  () => Object.assign(en.sessionsView, enSessionDeletion.sessionsView),
  { catalog: enSessionDeletion },
);
