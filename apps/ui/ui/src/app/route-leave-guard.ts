// POLYMIND: in-app "leave this page?" guards. A page with unsaved work registers one; every in-app navigation (links,
// the sidebar, Back / Forward) asks it first. Kept import-free: the router imports it.
import type { RouteLocation } from "@openclaw/uirouter";

type RouteLeaveGuard = {
  /** True when leaving for `next` would lose work. */
  blocks: (next: RouteLocation) => boolean;
  /** Asks the user; resolves true when the navigation may go on. */
  confirm: () => Promise<boolean>;
};

const guards = new Set<RouteLeaveGuard>();

export function registerRouteLeaveGuard(guard: RouteLeaveGuard): () => void {
  // One question at a time: a second Back press or sidebar click while the dialog is open shares its answer instead of
  // stacking a second dialog on top of the first.
  let asking: Promise<boolean> | undefined;
  const entry: RouteLeaveGuard = {
    blocks: (next) => guard.blocks(next),
    confirm: () => {
      asking ??= Promise.resolve()
        .then(() => guard.confirm())
        .catch(() => false)
        .finally(() => {
          asking = undefined;
        });
      return asking;
    },
  };
  guards.add(entry);
  return () => void guards.delete(entry);
}

export function blockingRouteLeaveGuard(next: RouteLocation): RouteLeaveGuard | undefined {
  return [...guards].find((guard) => guard.blocks(next));
}
