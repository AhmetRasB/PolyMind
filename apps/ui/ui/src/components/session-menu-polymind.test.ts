// S2-31: the Main chat has no archive button, and menu actions with no Polymind server method are not offered.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { isProtectedSessionLifecycleKey } from "../lib/sessions/session-key.ts";

const src = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (path: string) => readFileSync(join(src, path), "utf8");

describe("session actions the Polymind server cannot do", () => {
  it("the session menu offers no Icon & color and no Assign to", () => {
    const view = read("components/session-menu-view.tsx");
    expect(view).not.toContain('t("sessionsView.setIconColorMenu")');
    expect(view).not.toContain('"sessionsView.assignTo"');
    expect(view).not.toContain('view: "assign-owner"');
  });

  it("the session row hides its archive button for protected rows", () => {
    expect(read("pages/sessions/session-row.tsx")).toContain(
      'isProtectedSessionLifecycleKey(row(), props.mainKey ?? "main")',
    );
  });

  it("treats the Polymind Main chat and global rows as protected, other chats not", () => {
    expect(isProtectedSessionLifecycleKey({ key: "agent:main:main" }, "main")).toBe(true);
    expect(isProtectedSessionLifecycleKey({ key: "agent:coder:main" }, "main")).toBe(true);
    expect(isProtectedSessionLifecycleKey({ key: "global", kind: "global" }, "main")).toBe(true);
    expect(isProtectedSessionLifecycleKey({ key: "agent:main:dashboard:abc-123" }, "main")).toBe(false);
  });
});
