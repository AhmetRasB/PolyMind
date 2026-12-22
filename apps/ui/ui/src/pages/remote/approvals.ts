import type { App } from "../../remote/app.ts";
import { capabilities, parseApproval, type ApprovalView } from "../../remote/chat-model.ts";
import { GatewayRequestError } from "../../remote/gateway-lite.ts";
import { countdown as clock, tr } from "../../remote/i18n.ts";
import { h, replace } from "./dom.ts";
import { banner, topBar, type Nav, type Page } from "./common.ts";
import { connectionBanner, openErrorBanner, openErrorText } from "./chat.ts";

type Card = ApprovalView & { phase: "idle" | "sending" | "waiting-desktop" | "error"; error?: string; open: boolean; renderedExpired?: boolean };

export function renderApprovals(app: App, nav: Nav, computerId: string, focus?: string): Page {
  const cards = new Map<string, Card>();
  const notices: Array<{ kind: "ok" | "warn"; text: string }> = [];
  let handledFocus = false;
  /** the approval lists were read at least once since this page opened (before that, "none" or "gone" would be a guess) */
  let loaded = false;
  let disposed = false;
  let openError: ReturnType<typeof openErrorText> | null = null;
  const list = h("div", { class: "r-list", "data-testid": "approval-list" });
  const bannerBox = h("div");
  const noticeBox = h("div", { class: "r-list", "aria-live": "polite" });
  const tabs = h("div", { class: "r-tabs" }, h("a", { href: `#/c/${computerId}` }, tr("tabs.chat")), h("a", { href: `#/c/${computerId}/approvals`, class: "on" }, tr("tabs.approvals")));
  const root = h("div", { class: "r-main" }, tabs, bannerBox, noticeBox, list);
  const wrap = h("div", { style: "display:contents" }, topBar(tr("approvals.title") + " · " + app.computerName(computerId), { back: () => nav.go({ name: "computers" }) }), root);

  const caps = () => capabilities(app.state.hello?.scopes ?? []);

  const decide = async (c: Card, decision: "allow-once" | "deny") => {
    const g = app.gateway;
    if (!g || app.state.activeComputer !== computerId || c.phase === "sending") return;
    c.phase = "sending";
    c.error = undefined;
    draw();
    try {
      await g.request("approval.resolve", { id: c.id, decision });
      cards.delete(c.id);
      notices.unshift({ kind: "ok", text: decision === "deny" ? tr("approvals.denied") : tr("approvals.approved") });
      void app.log("approval_" + (decision === "deny" ? "denied" : "approved"));
    } catch (e) {
      if (e instanceof GatewayRequestError && e.needsDesktopConfirm) {
        // Dangerous approval from a phone without the approveDangerous flag: the desktop asks the user again.
        c.phase = "waiting-desktop";
        void app.log("approval_needs_desktop_confirm");
      } else if (e instanceof GatewayRequestError && e.approvalGone) {
        cards.delete(c.id);
        notices.unshift({ kind: "warn", text: tr("approvals.gone") });
      } else if (e instanceof GatewayRequestError && e.methodDenied) {
        // The scope was lowered on the computer after this phone connected: the policy refuses the call.
        c.phase = "error";
        c.error = tr("approvals.err.denied");
        void app.log("approval_method_denied");
      } else if (e instanceof GatewayRequestError && e.rateLimited) {
        c.phase = "error";
        c.error = tr("approvals.err.rate", { s: e.retryAfterSecs });
      } else {
        c.phase = "error";
        c.error = e instanceof GatewayRequestError && e.code === "NOT_CONNECTED" ? tr("conn.connecting") : tr("approvals.failed");
      }
    }
    draw();
  };

  const countdown = (c: Card) => {
    const left = Math.max(0, Math.round((c.expiresAtMs - Date.now()) / 1000));
    if (!c.expiresAtMs) return "";
    if (left <= 0) return tr("approvals.expired");
    return tr("approvals.expiresIn", { t: clock(left) });
  };

  const cardEl = (c: Card) => {
    const expired = c.expiresAtMs > 0 && c.expiresAtMs <= Date.now();
    c.renderedExpired = expired;
    const can = caps().canApprove && c.canDecide && !expired;
    const pre = h("pre", { class: c.open ? "open" : "" }, c.title + (c.detail ? `\n\n${c.detail}` : ""));
    return h(
      "div",
      { class: `r-card r-appr ${c.dangerous ? "dangerous" : ""}`, "data-testid": "approval-card", "data-id": c.id, "data-dangerous": String(c.dangerous), "data-phase": c.phase, id: `ap-${c.id}` },
      h("div", { class: "r-row" }, h("strong", { class: "grow" }, c.tool || tr("approvals.action")), h("span", { class: `r-pill ${c.dangerous ? "danger" : "warn"}` }, c.dangerous ? tr("approvals.dangerous") : tr("approvals.normal"))),
      pre,
      h("button", { class: "r-btn ghost", type: "button", onclick: () => ((c.open = !c.open), draw()) }, c.open ? tr("approvals.hideDetails") : tr("approvals.showDetails")),
      c.dangerous && c.phase !== "waiting-desktop" ? banner("warn", tr("approvals.dangerHint")) : null,
      c.phase === "waiting-desktop" ? h("div", { class: "r-banner warn", "data-testid": "needs-desktop", role: "status" }, h("div", { class: "r-row" }, h("span", { class: "r-spin" }), h("strong", null, tr("approvals.needsDesktop"))), h("div", null, tr("approvals.needsDesktopHelp"))) : null,
      c.error ? banner("error", c.error) : null,
      h("div", { class: "r-muted", "data-countdown": c.id }, countdown(c)),
      !caps().canApprove ? banner("info", tr("approvals.noScope")) : null,
      h(
        "div",
        { class: "r-actions" },
        h("button", { class: "r-btn danger", type: "button", "data-testid": "deny", disabled: !can || c.phase === "sending", onclick: () => void decide(c, "deny") }, tr("approvals.deny")),
        h("button", { class: "r-btn primary", type: "button", "data-testid": "approve", disabled: !can || c.phase === "sending" || c.phase === "waiting-desktop", onclick: () => void decide(c, "allow-once") }, c.phase === "sending" ? tr("common.loading") : tr("approvals.approve")),
      ),
    );
  };

  const draw = () => {
    if (disposed) return;
    const ready = app.state.activeComputer === computerId && app.state.gateway === "ready";
    replace(bannerBox, openError ? openErrorBanner(openError, nav, open) : connectionBanner(app, nav, computerId));
    notices.length = Math.min(notices.length, 3);
    replace(noticeBox, ...notices.map((n) => banner(n.kind, n.text)));
    const items = [...cards.values()].sort((a, b) => (a.expiresAtMs || Infinity) - (b.expiresAtMs || Infinity));
    if (!items.length) replace(list, ready && loaded ? h("div", { class: "r-card" }, h("strong", null, tr("approvals.none")), h("div", { class: "r-muted" }, tr("approvals.noneHelp"))) : null);
    else replace(list, ...items.map(cardEl));
    if (focus && !handledFocus && loaded && ready) {
      handledFocus = true;
      if (cards.has(focus)) document.getElementById(`ap-${focus}`)?.scrollIntoView({ block: "center" });
      else {
        notices.unshift({ kind: "warn", text: tr("approvals.gone") });
        draw();
      }
    }
  };

  const load = async () => {
    const g = app.gateway;
    if (!g || app.state.activeComputer !== computerId) return;
    try {
      const [ex, pl] = await Promise.all([g.request<unknown[]>("exec.approval.list"), g.request<unknown[]>("plugin.approval.list").catch(() => [])]);
      const keep = new Map(cards);
      cards.clear();
      for (const [kind, arr] of [["exec", ex], ["plugin", pl]] as const) {
        for (const p of Array.isArray(arr) ? arr : []) {
          const v = parseApproval(kind, p);
          if (v) cards.set(v.id, { ...(keep.get(v.id) ?? { phase: "idle" as const, open: false }), ...v });
        }
      }
      loaded = true;
      draw();
    } catch (e) {
      // A dropped connection resyncs on the next ready; a refusal must be visible instead of an empty page.
      if (disposed || !(e instanceof GatewayRequestError) || ["DISCONNECTED", "STOPPED", "NOT_CONNECTED"].includes(e.code)) return;
      loaded = true;
      notices.unshift({ kind: "warn", text: e.methodDenied ? tr("approvals.err.denied") : tr("approvals.loadFailed") });
      draw();
    }
  };

  const offEvent = app.onGatewayEvent((event, payload) => {
    const m = /^(exec|plugin)\.approval\.(requested|resolved)$/.exec(event);
    if (!m) return;
    if (m[2] === "requested") {
      const v = parseApproval(m[1] as "exec" | "plugin", payload);
      if (v) cards.set(v.id, { phase: "idle", open: false, ...v });
      if (v && document.visibilityState !== "visible") void app.log("approval_requested");
    } else {
      const id = (payload as { id?: string } | null)?.id ?? "";
      if (cards.delete(id)) notices.unshift({ kind: "ok", text: tr("approvals.handledElsewhere") });
    }
    draw();
  });
  // A ready from the session of another computer (still open when this page mounts) must not fill this list.
  const offReady = app.onGatewayReady(() => {
    if (app.state.activeComputer === computerId) void load();
  });
  const offChange = app.onChange(draw);
  const tick = setInterval(() => {
    // update the countdown text in place (a full redraw every second would eat taps); redraw only when a card just expired
    let redraw = false;
    for (const c of cards.values()) {
      const el = list.querySelector(`[data-countdown="${CSS.escape(c.id)}"]`);
      if (el) el.textContent = countdown(c);
      const exp = c.expiresAtMs > 0 && c.expiresAtMs <= Date.now();
      if (exp !== !!c.renderedExpired) redraw = true;
    }
    if (redraw) draw();
  }, 1000);
  function open(): void {
    openError = null;
    draw();
    app.openComputer(computerId).catch((e) => {
      if (disposed) return;
      openError = openErrorText(e);
      draw();
    });
  }
  open();
  return {
    el: wrap,
    dispose: () => {
      disposed = true;
      clearInterval(tick);
      offEvent();
      offReady();
      offChange();
    },
  };
}
