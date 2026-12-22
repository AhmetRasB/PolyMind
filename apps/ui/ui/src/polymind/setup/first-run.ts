// POLYMIND: decides when the setup wizard opens by itself: once, on the very first launch, only when no provider has a
// key yet and the user is not already somewhere specific. Skipping or finishing remembers the choice.
import type { ApplicationContext } from "../../app/context-types.ts";
import { isLandingPath } from "./logic.ts";

const FLAG = "polymind.setup.v1";

export function markSetupDone(how: "done" | "skipped"): void {
  try {
    localStorage.setItem(FLAG, how);
  } catch {
    // private mode: the wizard may show again, which is harmless
  }
}

function alreadyHandled(): boolean {
  try {
    return localStorage.getItem(FLAG) !== null;
  } catch {
    return true;
  }
}

export function installFirstRun(app: ApplicationContext): void {
  if (alreadyHandled()) {
    return;
  }
  let checked = false;
  let stop: (() => void) | undefined;
  const check = (snapshot: typeof app.gateway.snapshot) => {
    if (checked || snapshot.phase !== "connected" || !snapshot.client) {
      return;
    }
    const methods = snapshot.hello?.features?.methods;
    if (!Array.isArray(methods) || !methods.includes("polymind.providers.list")) {
      return;
    }
    checked = true;
    stop?.();
    if (!isLandingPath(location.pathname)) {
      return;
    }
    snapshot.client
      .request<{ providers: Array<{ tier: string; keys: unknown[] }> }>("polymind.providers.list", {})
      .then((r) => {
        const anyKey = r.providers.some((p) => p.keys.length > 0);
        // the user may have moved on while the list loaded: never pull them away from where they went
        if (!anyKey && !alreadyHandled() && isLandingPath(location.pathname)) {
          app.navigate("setup");
        }
      })
      .catch(() => undefined);
  };
  stop = app.gateway.subscribe(check);
  // the gateway may already be connected (warm boot): no further snapshot would arrive to trigger the check
  check(app.gateway.snapshot);
}
