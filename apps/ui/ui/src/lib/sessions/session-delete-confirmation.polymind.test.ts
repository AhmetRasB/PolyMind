// S2-27: deleting a chat is honest: no archived copy is promised, and the forks deleted with it are named.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Value } from "typebox/value";
import { describe, expect, it } from "vitest";
import { SessionsDeleteResultSchema } from "../../../../packages/gateway-protocol/src/schema/sessions-delete.ts";
import {
  sessionDeleteChildrenNotice,
  sessionDeleteConfirmationMessage,
} from "./session-delete-confirmation.ts";

const src = join(dirname(fileURLToPath(import.meta.url)), "../..");

describe("session delete texts", () => {
  it("no longer promise an archived copy and say forks go too", () => {
    for (const rows of [
      [{ key: "agent:main:dashboard:a" }],
      [{ key: "agent:main:dashboard:a" }, { key: "agent:main:dashboard:b" }],
      [{ key: "agent:main:dashboard:a" }, { key: "agent:main:dashboard:b", incognito: true }],
    ]) {
      const text = sessionDeleteConfirmationMessage(rows);
      expect(text).not.toMatch(/archived cop|is archived/u);
    }
    expect(sessionDeleteConfirmationMessage([{ key: "agent:main:dashboard:a" }])).toContain(
      "forked or started from it are deleted too",
    );
  });

  it("names the forks the server deleted with the chat", () => {
    const notice = sessionDeleteChildrenNotice([
      { key: "agent:main:dashboard:f1", title: "Fork one" },
      { key: "agent:main:dashboard:f2", title: "Fork two" },
    ]);
    expect(notice).toBe("Also deleted with it: “Fork one”, “Fork two”.");
  });

  it("falls back to the key for an untitled fork and counts the rest", () => {
    const children = ["a", "b", "c", "d", "e"].map((id) => ({ key: `k-${id}`, title: id === "a" ? " " : id }));
    expect(sessionDeleteChildrenNotice(children)).toBe("Also deleted with it: “k-a”, “b”, “c” and 2 more.");
  });

  it("the delete result schema carries the server's removedChildren", () => {
    expect(
      Value.Check(SessionsDeleteResultSchema, {
        ok: true,
        key: "agent:main:dashboard:a",
        deleted: true,
        archived: [],
        removedChildren: [
          { key: "agent:main:dashboard:f1", title: "Fork one", parentSessionId: "a" },
          { key: "agent:main:dashboard:f2", title: "Fork two", parentSessionId: null },
        ],
      }),
    ).toBe(true);
  });

  it("says nothing when no other chat was deleted", () => {
    expect(sessionDeleteChildrenNotice(undefined)).toBeNull();
    expect(sessionDeleteChildrenNotice([])).toBeNull();
  });

  it("has Turkish for every changed and new text", () => {
    const tm = readFileSync(join(src, "i18n/.i18n/tr.tm.jsonl"), "utf8")
      .split("\n")
      .filter((line) => line.startsWith("["))
      .map((line) => JSON.parse(line) as string[]);
    const byKey = new Map(tm.map((row) => [row[0], row]));
    for (const key of [
      "deleteSessionConfirm",
      "deleteSessionsConfirm",
      "deleteMixedSessionsConfirm",
      "deleteSessionChildrenRemoved",
      "deleteSessionChildrenRemovedMore",
    ]) {
      const row = byKey.get(`sessionsView.${key}`);
      expect(row?.[2], key).toBeTruthy();
      expect(row?.[2], key).not.toMatch(/arşivlenmiş/u);
    }
    expect(byKey.get("sessionsView.deleteSessionConfirm")?.[1]).toBe(
      sessionDeleteConfirmationMessage([{ key: "agent:main:dashboard:a" }]),
    );
  });
});
