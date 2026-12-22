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
  guards.add(guard);
  return () => void guards.delete(guard);
}

export function blockingRouteLeaveGuard(next: RouteLocation): RouteLeaveGuard | undefined {
  return [...guards].find((guard) => guard.blocks(next));
}
