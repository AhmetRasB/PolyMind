import { tr } from "../../remote/i18n.ts";
import type { KeyStore } from "../../remote/key-store.ts";
import { h } from "./dom.ts";

/** KeyStore setting that remembers "Not now" on the install hint (kept across reloads, for every relay). */
export const INSTALL_DISMISSED_SETTING = "installHintDismissed";

type Settings = Pick<KeyStore, "getSetting" | "setSetting">;

/** True when the user chose "Not now" on the install hint before. A store that cannot be read shows the hint. */
export async function installHintDismissed(keys: Settings): Promise<boolean> {
  try {
    return (await keys.getSetting<boolean>(INSTALL_DISMISSED_SETTING)) === true;
  } catch {
    return false;
  }
}

/** Remembers "Not now"; a store that cannot be written only hides the hint for this page. */
export async function dismissInstallHint(keys: Settings): Promise<void> {
  try {
    await keys.setSetting(INSTALL_DISMISSED_SETTING, true);
  } catch {
    /* storage blocked */
  }
}

let deferred: (Event & { prompt?: () => Promise<void> }) | null = null;
if (typeof window !== "undefined") {
  window.addEventListener("beforeinstallprompt", (e) => {
    e.preventDefault();
    deferred = e as Event & { prompt?: () => Promise<void> };
  });
  // Installed: the hint has nothing left to offer.
  window.addEventListener("appinstalled", () => {
    deferred = null;
  });
}

function standalone(): boolean {
  return window.matchMedia?.("(display-mode: standalone)").matches || (navigator as unknown as { standalone?: boolean }).standalone === true;
}

/**
 * Install hint: Android shows a real install button (beforeinstallprompt), iOS Safari shows the manual steps. Both have
 * "Not now", which hides the hint and is remembered in `keys`. Settings passes `dismissible: false`: there the hint is
 * always offered (without "Not now"), so a dismissed hint can still be found.
 */
export function installHint(keys: Settings, opts: { dismissible?: boolean } = {}): HTMLElement {
  const dismissible = opts.dismissible !== false;
  const box = h("div");
  if (standalone()) return box;
  const ua = navigator.userAgent;
  const ios = /iPhone|iPad|iPod/.test(ua);
  // Nothing is shown until the saved choice is read (a dismissed hint must not flash in and out).
  let dismissed: boolean | null = dismissible ? null : false;
  const notNow = () =>
    dismissible
      ? h(
          "button",
          {
            class: "r-btn ghost block",
            type: "button",
            "data-testid": "install-not-now",
            style: "margin-top:8px",
            onclick: () => {
              dismissed = true;
              render();
              void dismissInstallHint(keys);
            },
          },
          tr("install.notNow"),
        )
      : null;
  const render = () => {
    box.replaceChildren();
    if (dismissed !== false) return;
    if (deferred?.prompt) {
      box.append(
        h(
          "div",
          { class: "r-banner" },
          h("div", null, tr("install.android")),
          h(
            "button",
            {
              class: "r-btn primary block",
              type: "button",
              style: "margin-top:8px",
              onclick: () => {
                // The browser allows one prompt per event: drop it, so a second tap does not throw and the hint goes away.
                const d = deferred;
                deferred = null;
                void d?.prompt?.().catch(() => {});
                render();
              },
            },
            tr("install.button"),
          ),
          notNow(),
        ),
      );
    } else if (ios) {
      box.append(h("div", { class: "r-banner" }, h("div", null, tr("install.ios")), notNow()));
    }
  };
  if (dismissible)
    void installHintDismissed(keys).then((d) => {
      dismissed = d;
      render();
    });
  else render();
  // Every page mount builds a new hint: a listener whose box left the page removes itself instead of piling up.
  const onPrompt = () =>
    setTimeout(() => {
      if (!box.isConnected) window.removeEventListener("beforeinstallprompt", onPrompt);
      else render();
    }, 0);
  window.addEventListener("beforeinstallprompt", onPrompt);
  return box;
}
