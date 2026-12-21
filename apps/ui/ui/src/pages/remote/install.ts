import { tr } from "../../remote/i18n.ts";
import { h } from "./dom.ts";

let deferred: (Event & { prompt?: () => Promise<void> }) | null = null;
if (typeof window !== "undefined") {
  window.addEventListener("beforeinstallprompt", (e) => {
    e.preventDefault();
    deferred = e as Event & { prompt?: () => Promise<void> };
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
          h("button", { class: "r-btn primary block", type: "button", style: "margin-top:8px", onclick: () => void deferred?.prompt?.() }, tr("install.button")),
        ),
      );
    } else if (ios) {
      box.append(h("div", { class: "r-banner" }, tr("install.ios")));
    }
  };
  render();
  window.addEventListener("beforeinstallprompt", () => setTimeout(render, 0));
  return box;
}
