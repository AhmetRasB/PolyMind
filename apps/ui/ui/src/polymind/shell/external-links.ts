// POLYMIND: links to other sites open in the system browser. The desktop window does not open `target=_blank` links
// by itself, so clicks on them are handed to the server (`polymind.system.openUrl`). In a plain browser, or when the
// server cannot open it, the link behaves as usual.
import type { ApplicationContext } from "../../app/context-types.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";

const METHOD = "polymind.system.openUrl";
const ZOOM = "polymind.system.zoom";

function externalHref(a: HTMLAnchorElement): string | null {
  const raw = a.getAttribute("href");
  if (!raw || raw.startsWith("#")) {
    return null;
  }
  let url: URL;
  try {
    url = new URL(raw, window.location.href);
  } catch {
    return null;
  }
  if (url.protocol === "mailto:") {
    return url.href;
  }
  if ((url.protocol === "https:" || url.protocol === "http:") && url.origin !== window.location.origin) {
    return url.href;
  }
  return null;
}

/** Cmd/Ctrl + "+", "-", "0" by the character typed, so it works on any keyboard layout (the menu shortcuts cannot). */
function zoomAction(e: KeyboardEvent): "in" | "out" | "reset" | null {
  if (!(e.metaKey || e.ctrlKey) || e.altKey) {
    return null;
  }
  if (e.key === "+" || e.key === "=") {
    return "in";
  }
  if (e.key === "-" || e.key === "_") {
    return "out";
  }
  return e.key === "0" ? "reset" : null;
}

/**
 * What the server said it can do, per connection: `false` once it answered `{unsupported:true}` (plain browser, no
 * desktop shell). Unknown until the first answer. Kept per client so a reconnect to another server asks again.
 */
export class HostSupport {
  #client: unknown;
  #known = new Map<string, boolean>();

  get(client: unknown, method: string): boolean | undefined {
    if (client !== this.#client) {
      this.#client = client;
      this.#known.clear();
    }
    return this.#known.get(method);
  }

  set(client: unknown, method: string, supported: boolean): void {
    if (client === this.#client) {
      this.#known.set(method, supported);
    }
  }
}

export { zoomAction };

export function installExternalLinks(app: ApplicationContext) {
  const support = new HostSupport();
  document.addEventListener(
    "keydown",
    (e) => {
      const action = zoomAction(e);
      const snap = app.gateway.snapshot;
      const client = snap.client;
      if (!action || !client || isGatewayMethodAdvertised(snap, ZOOM) !== true || support.get(client, ZOOM) === false) {
        return;
      }
      // preventDefault has to happen now, not after the answer: the desktop menu has the same shortcuts (Cmd/Ctrl + = - 0)
      // and would zoom a second time. Only a plain browser (server answers "unsupported") keeps its own zoom, from then on.
      e.preventDefault();
      void client.request<{ ok?: boolean; unsupported?: boolean }>(ZOOM, { action }).then(
        (r) => support.set(client, ZOOM, r?.unsupported !== true),
        () => undefined,
      );
    },
    true,
  );
  document.addEventListener(
    "click",
    (e) => {
      if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey) {
        return;
      }
      const target = e.target instanceof Element ? e.target.closest("a[href]") : null;
      if (!(target instanceof HTMLAnchorElement)) {
        return;
      }
      const href = externalHref(target);
      const snap = app.gateway.snapshot;
      const client = snap.client;
      // Once the server said it cannot open links (plain browser), the browser handles them itself: a window.open after
      // the round trip is no longer inside the click, and popup blockers (Safari on a phone) would drop it.
      if (!href || !client || isGatewayMethodAdvertised(snap, METHOD) !== true || support.get(client, METHOD) === false) {
        return;
      }
      e.preventDefault();
      client.request<{ opened?: boolean; unsupported?: boolean }>(METHOD, { url: href }).then(
        (r) => {
          support.set(client, METHOD, r?.unsupported !== true);
          if (!r?.opened) {
            window.open(href, "_blank", "noopener,noreferrer");
          }
        },
        () => window.open(href, "_blank", "noopener,noreferrer"),
      );
    },
    true,
  );
}
