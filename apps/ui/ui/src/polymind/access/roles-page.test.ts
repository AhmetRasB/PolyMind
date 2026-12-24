// POLYMIND: Roles page, what is said after a role was deleted or taken off.
import { beforeEach, describe, expect, it, vi } from "vitest";

const showToast = vi.hoisted(() => vi.fn());
vi.mock("../../lib/toast.ts", async (original) => ({ ...(await original<object>()), showToast }));
// the page's parts need a browser; only its message is tested here
vi.mock("../../components/solid/settings-select.tsx", () => ({}));
vi.mock("../../components/solid/settings-ui.tsx", () => ({}));
vi.mock("./ui.tsx", () => ({}));

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", async (original) => ({ ...(await original<object>()), getLocale: () => locale.value }));

import { roleGivenText, sayRoleGone } from "./roles-page.tsx";
import { ta } from "./strings.ts";

describe("roleGivenText (S2-239)", () => {
  beforeEach(() => {
    locale.value = "en";
  });

  it("says how many chats keep the mode the user chose, in English and Turkish", () => {
    expect(roleGivenText({ sessionsUpdated: 3, sessionsKept: 2 })).toBe(
      "Role given. 3 sessions updated. 2 chats keep the permission mode you chose for them; this role does not apply there.",
    );
    expect(roleGivenText({ sessionsUpdated: 0, sessionsKept: 1 })).toContain("1 chat keeps the permission mode you chose for it");
    locale.value = "tr";
    expect(roleGivenText({ sessionsUpdated: 3, sessionsKept: 2 })).toBe(
      "Rol verildi. 3 oturum güncellendi. 2 sohbet, sizin seçtiğiniz izin modunu koruyor; bu rol o sohbetlere uygulanmaz.",
    );
  });

  it("names the first kept chats and says how many more there are", () => {
    const chat = (title: string) => ({ key: `k-${title}`, title });
    expect(roleGivenText({ sessionsUpdated: 0, sessionsKept: 1, keptSessions: [chat("Fix\u202e it")] })).toMatch(/Kept: “Fix\\u\{202E\} it”\.$/);
    const five = { sessionsUpdated: 0, sessionsKept: 5, keptSessions: ["a", "b", "c", "d", "e"].map(chat) };
    expect(roleGivenText(five)).toMatch(/Kept: “a”, “b”, “c” and 2 more\.$/);
    locale.value = "tr";
    expect(roleGivenText(five)).toMatch(/Koruyanlar: “a”, “b”, “c” ve 2 sohbet daha\.$/);
  });

  it("says which chats get the role later because their folder does not answer", () => {
    expect(roleGivenText({ sessionsUpdated: 1, sessionsKept: 0, sessionsLate: 1 })).toContain("1 chat is in a folder that does not answer right now");
    expect(roleGivenText({ sessionsUpdated: 1, sessionsLate: 4 })).toContain("4 chats are in a folder that does not answer right now");
    expect(roleGivenText({ sessionsUpdated: 1, sessionsLate: 0 })).toBe("Role given. 1 sessions updated.");
    locale.value = "tr";
    expect(roleGivenText({ sessionsUpdated: 1, sessionsLate: 4 })).toContain("4 sohbet şu anda yanıt vermeyen bir klasörde");
  });

  it("does not promise that a mode chosen by hand changes", () => {
    expect(ta("rolAssignConfirm", { role: "r", name: "n" })).toContain("except the ones whose permission mode you chose yourself");
    locale.value = "tr";
    expect(ta("rolAssignConfirm", { role: "r", name: "n" })).toContain("kendiniz seçtiğiniz oturumlar dışında");
  });

  it("adds nothing when no chat keeps its mode, or when the server does not say", () => {
    expect(roleGivenText({ sessionsUpdated: 3, sessionsKept: 0 })).toBe("Role given. 3 sessions updated.");
    expect(roleGivenText({ sessionsUpdated: 3 })).toBe("Role given. 3 sessions updated.");
  });
});

describe("sayRoleGone", () => {
  beforeEach(() => showToast.mockClear());

  it("shows what the server adds as a toast too, where the user is", () => {
    const say = vi.fn();
    sayRoleGone(say, "Role removed.", "YOLO stayed off.");
    expect(say).toHaveBeenCalledWith("success", "Role removed. YOLO stayed off.");
    expect(showToast).toHaveBeenCalledWith({ message: "YOLO stayed off.", severity: "warning" });
  });

  it("shows no toast when the server adds nothing", () => {
    const say = vi.fn();
    sayRoleGone(say, "Role removed.");
    expect(say).toHaveBeenCalledWith("success", "Role removed.");
    expect(showToast).not.toHaveBeenCalled();
  });
});
