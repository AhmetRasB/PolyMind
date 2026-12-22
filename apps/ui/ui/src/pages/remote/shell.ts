// Router and layout of the remote build: hash routes, guards (signed in, terms accepted, pending pairing link), service worker
// registration with a visible "new version" prompt.
import { parseRoute, routeHash, type App, type Route } from "../../remote/app.ts";
import { tr } from "../../remote/i18n.ts";
import { h, replace } from "./dom.ts";
import { banner, topBar, type Nav, type Page } from "./common.ts";
import { renderLogin, renderTerms } from "./login.ts";
import { renderComputers } from "./computers.ts";
import { renderPair } from "./pair.ts";
import { renderChat } from "./chat.ts";
import { renderApprovals } from "./approvals.ts";
import { renderActivity, renderSettings } from "./account.ts";

export function guard(app: App, wanted: Route): Route | "loading" | "identity-error" {
  const s = app.state;
  if (!s.ready) return "loading";
  if (!s.session) return { name: "login" };
  if (s.session.termsRequired) return { name: "terms" };
  if (s.identityError) return "identity-error";
  if (s.pendingLink && (wanted.name === "computers" || wanted.name === "login" || wanted.name === "terms")) return { name: "pair" };
  if (wanted.name === "login") return { name: "computers" };
  if (wanted.name === "terms") return { name: "computers" };
  return wanted;
}

export function startShell(app: App, root: HTMLElement): void {
  let current: Page | null = null;
  let currentKey = "";
  const nav: Nav = {
    go: (r) => {
      location.hash = routeHash(r);
    },
    replace: (r) => {
      history.replaceState(null, "", routeHash(r));
      render();
    },
  };

  const mount = (page: Page, key: string) => {
    current?.dispose();
    current = page;
    currentKey = key;
    replace(root, page.el);
    window.scrollTo(0, 0);
  };

  function render(): void {
    const wanted = parseRoute(location.hash);
    const g = guard(app, wanted);
    if (g === "loading") return mount({ el: h("div", { class: "r-main" }, h("div", { class: "r-muted", role: "status" }, tr("common.loading"))), dispose() {} }, "loading");
    if (g === "identity-error") {
      if (currentKey === `identity-error:${app.state.identityError}`) return;
      const el = h("div", { style: "display:contents" }, topBar("Polymind"), h("div", { class: "r-main" }, banner("error", tr(`err.${app.state.identityError}`, {}, null) ?? tr("err.generic")), h("button", { class: "r-btn block", type: "button", onclick: () => void app.signOut().then(render) }, tr("settings.signOut"))));
      return mount({ el, dispose() {} }, `identity-error:${app.state.identityError}`);
    }
    const key = JSON.stringify(g);
    if (key === currentKey) return;
    if (g.name !== wanted.name && location.hash !== routeHash(g)) history.replaceState(null, "", routeHash(g));
    switch (g.name) {
      case "login":
        return mount(renderLogin(app, nav), key);
      case "terms":
        return mount(renderTerms(app, nav), key);
      case "computers":
        return mount(renderComputers(app, nav), key);
      case "pair":
        return mount(renderPair(app, nav), key);
      case "chat":
        return mount(renderChat(app, nav, g.c), key);
      case "approvals":
        return mount(renderApprovals(app, nav, g.c, g.focus), key);
      case "activity":
        return mount(renderActivity(app, nav), key);
      case "settings":
        return mount(renderSettings(app, nav), key);
    }
  }

  window.addEventListener("hashchange", render);
  let lastGuard = "";
  app.onChange(() => {
    // re-evaluate only when the guard outcome can change (sign-in, sign-out, terms, link arrives), not on every status tick
    const s = app.state;
    const sig = `${s.ready}|${!!s.session}|${s.session?.termsRequired}|${s.identityError}|${!!s.pendingLink}`;
    if (sig !== lastGuard) {
      lastGuard = sig;
      render(); // remounts only when the guarded route actually changes
    }
  });
  render();
  registerServiceWorker();
}

function registerServiceWorker(): void {
  if (!("serviceWorker" in navigator) || !window.isSecureContext) return;
  const showUpdate = (reg: ServiceWorkerRegistration) => {
    if (document.getElementById("sw-update")) return;
    const bar: HTMLElement = h(
      "div",
      { class: "r-update", id: "sw-update", role: "status" },
      h("span", { class: "grow" }, tr("update.available")),
      // The bar sits over the chat composer: it can be put off (it comes back on the next start).
      h("button", { class: "r-btn ghost", type: "button", onclick: () => bar.remove() }, tr("update.later")),
      h("button", { class: "r-btn primary", type: "button", onclick: () => reg.waiting?.postMessage({ type: "SKIP_WAITING" }) }, tr("update.reload")),
    );
    document.body.append(bar);
  };
  navigator.serviceWorker
    .register("/sw.js", { scope: "/", updateViaCache: "none" })
    .then((reg) => {
      if (reg.waiting && navigator.serviceWorker.controller) showUpdate(reg);
      reg.addEventListener("updatefound", () => {
        const w = reg.installing;
        w?.addEventListener("statechange", () => {
          if (w.state === "installed" && navigator.serviceWorker.controller) showUpdate(reg);
        });
      });
      setInterval(() => void reg.update().catch(() => {}), 60 * 60 * 1000);
    })
    .catch(() => {});
  let reloading = false;
  navigator.serviceWorker.addEventListener("controllerchange", () => {
    if (reloading) return;
    reloading = true;
    location.reload();
  });
}
