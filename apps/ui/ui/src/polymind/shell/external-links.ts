// POLYMIND: links to other sites open in the system browser. The desktop window does not open `target=_blank` links
// by itself, so clicks on them are handed to the server (`polymind.system.openUrl`). In a plain browser, or when the
// server cannot open it, the link behaves as usual.
import type { ApplicationContext } from "../../app/context-types.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";

const METHOD = "polymind.system.openUrl";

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

export function installExternalLinks(app: ApplicationContext) {
  document.addEventListener(
    "keydown",
    (e) => {
      const action = zoomAction(e);
      const snap = app.gateway.snapshot;
      if (!action || !snap.client || isGatewayMethodAdvertised(snap, "polymind.system.zoom") !== true) {
        return;
      }
      void snap.client.request<{ ok?: boolean }>("polymind.system.zoom", { action }).then(
        (r) => {
          if (r?.ok) {
            e.preventDefault();
          }
        },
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
      if (!href || !snap.client || isGatewayMethodAdvertised(snap, METHOD) !== true) {
        return;
      }
      e.preventDefault();
      snap.client.request<{ opened?: boolean; unsupported?: boolean }>(METHOD, { url: href }).then(
        (r) => {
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
