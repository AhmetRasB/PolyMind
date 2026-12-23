// POLYMIND: Roles page, what is said after a role was deleted or taken off.
import { beforeEach, describe, expect, it, vi } from "vitest";

const showToast = vi.hoisted(() => vi.fn());
vi.mock("../../lib/toast.ts", async (original) => ({ ...(await original<object>()), showToast }));
// the page's parts need a browser; only its message is tested here
vi.mock("../../components/solid/settings-select.tsx", () => ({}));
vi.mock("../../components/solid/settings-ui.tsx", () => ({}));
vi.mock("./ui.tsx", () => ({}));

import { sayRoleGone } from "./roles-page.tsx";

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
