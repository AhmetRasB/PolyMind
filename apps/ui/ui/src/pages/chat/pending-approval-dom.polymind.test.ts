import { describe, expect, it, vi } from "vitest";
import { isApprovalExpiredAt } from "./approval-expiry.ts";
import { chatPaneHasPendingApproval } from "./pending-approval-dom.ts";

vi.mock("../../lib/reactive/visible-clock.ts", () => ({ readVisibleTime: () => 0 }));

type Fake = { closest: (sel: string) => Fake | null; querySelectorAll: (sel: string) => Fake[]; querySelector: (sel: string) => Fake | null };

function pane(cards: { button: boolean }[]): { pane: Fake; textarea: Fake } {
  const cardEls: Fake[] = cards.map((c) => ({
    closest: () => null,
    querySelectorAll: () => [],
    querySelector: (sel) => (sel === "button" && c.button ? ({} as Fake) : null),
  }));
  const root: Fake = {
    closest: (sel) => (sel === "openclaw-chat-pane" ? root : null),
    querySelectorAll: () => cardEls,
    querySelector: () => null,
  };
  const textarea: Fake = { closest: (sel) => (sel === "openclaw-chat-pane" ? root : null), querySelectorAll: () => [], querySelector: () => null };
  return { pane: root, textarea };
}

describe("Esc and pending approvals (Polymind)", () => {
  it("sees a pending card in the pane of the focused element", () => {
    const { pane: p, textarea } = pane([{ button: true }]);
    expect(chatPaneHasPendingApproval(textarea)).toBe(true);
    expect(chatPaneHasPendingApproval(p as unknown as Element)).toBe(true);
  });

  it("ignores an empty approval slot and non-elements", () => {
    expect(chatPaneHasPendingApproval(pane([{ button: false }]).textarea as unknown as Element)).toBe(false);
    expect(chatPaneHasPendingApproval(pane([]).textarea as unknown as Element)).toBe(false);
    expect(chatPaneHasPendingApproval(null)).toBe(false);
    expect(chatPaneHasPendingApproval({} as Element)).toBe(false);
  });
});

describe("approval expiry", () => {
  it("is expired only at or after the deadline", () => {
    expect(isApprovalExpiredAt({ expiresAtMs: 1000 }, 999)).toBe(false);
    expect(isApprovalExpiredAt({ expiresAtMs: 1000 }, 1000)).toBe(true);
    expect(isApprovalExpiredAt({ expiresAtMs: 0 }, 5000)).toBe(false);
    expect(isApprovalExpiredAt(null, 5000)).toBe(false);
  });
});
