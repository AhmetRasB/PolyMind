import { tr } from "../../remote/i18n.ts";
import { h } from "./dom.ts";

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

/** Install hint: Android shows a real install button (beforeinstallprompt), iOS Safari shows the manual steps. */
export function installHint(): HTMLElement {
  const box = h("div");
  if (standalone()) return box;
  const ua = navigator.userAgent;
  const ios = /iPhone|iPad|iPod/.test(ua);
  const render = () => {
    box.replaceChildren();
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
        ),
      );
    } else if (ios) {
      box.append(h("div", { class: "r-banner" }, tr("install.ios")));
    }
  };
  render();
  // Every page mount builds a new hint: a listener whose box left the page removes itself instead of piling up.
  const onPrompt = () =>
    setTimeout(() => {
      if (!box.isConnected) window.removeEventListener("beforeinstallprompt", onPrompt);
      else render();
    }, 0);
  window.addEventListener("beforeinstallprompt", onPrompt);
  return box;
}
