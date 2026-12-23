import { createEffect, createRoot, createSignal, flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createApprovalExpired, isApprovalExpiredAt } from "./approval-expiry.ts";
import { chatPaneHasPendingApproval } from "./pending-approval-dom.ts";

const clock = vi.hoisted(() => ({ read: () => 0 }));
vi.mock("../../lib/reactive/visible-clock.ts", () => ({ readVisibleTime: () => clock.read() }));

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

  it("tells the card once, at the deadline, and not on every tick of the clock", () => {
    vi.useFakeTimers({ now: 1_000 });
    const [tick, setTick] = createSignal(0);
    clock.read = tick;
    const seen: boolean[] = [];
    const dispose = createRoot((end) => {
      const expired = createApprovalExpired(() => ({ expiresAtMs: 5_000 }));
      createEffect(
        () => ({ busy: expired() }), // a new object each time, like the props of the card
        (props) => {
          seen.push(props.busy);
        },
      );
      return end;
    });
    flush();
    for (const now of [2_000, 3_000, 4_000]) {
      vi.setSystemTime(now);
      setTick((n) => n + 1);
      flush();
    }
    expect(seen).toEqual([false]);
    vi.setSystemTime(5_000);
    setTick((n) => n + 1);
    flush();
    expect(seen).toEqual([false, true]);
    dispose();
  });
});

afterEach(() => {
  clock.read = () => 0;
  vi.useRealTimers();
});
