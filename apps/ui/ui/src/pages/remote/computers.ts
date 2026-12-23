import type { App } from "../../remote/app.ts";
import { currentLang, tr } from "../../remote/i18n.ts";
import type { RelayDevice } from "../../remote/relay-client.ts";
import { h, relTime, replace } from "./dom.ts";
import { banner, relayErrorText, topBar, type Nav, type Page } from "./common.ts";
import { installHint } from "./install.ts";
import { computerCardState } from "../../remote/page-logic.ts";

export function renderComputers(app: App, nav: Nav): Page {
  const list = h("div", { class: "r-list" });
  const note = h("div");
  const root = h(
    "div",
    { class: "r-main" },
    installHint(app.keys),
    note,
    list,
    h("button", { class: "r-btn primary block", type: "button", "data-testid": "pair-new", onclick: () => nav.go({ name: "pair" }) }, tr("computers.pairNew")),
  );
  const wrap = h(
    "div",
    { style: "display:contents" },
    topBar(tr("computers.title"), {
      right: [
        h("a", { class: "r-btn ghost", href: "#/activity", "aria-label": tr("activity.title") }, "☰"),
        h("a", { class: "r-btn ghost", href: "#/settings", "aria-label": tr("settings.title") }, "⚙"),
      ],
    }),
    root,
  );
  let disposed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const card = (d: RelayDevice) => {
    const pinned = app.state.computers.find((c) => c.id === d.id);
    const st = computerCardState(d, pinned);
    const pill = st.status === "removed" ? h("span", { class: "r-pill danger" }, tr("computers.removed")) : h("span", { class: `r-pill ${st.status === "online" ? "ok" : ""}` }, st.status === "online" ? tr("computers.online") : tr("computers.offline"));
    return h(
      "div",
      { class: "r-card", "data-testid": "computer-card", "data-online": String(st.status === "online"), "data-removed": String(st.status === "removed") },
      h("div", { class: "r-row" }, h("span", { class: `r-dot ${st.status === "online" ? "on" : ""}`, "aria-hidden": "true" }), h("strong", { class: "grow" }, d.name), pill),
      st.status === "removed" ? h("div", { class: "r-muted" }, tr("computers.removedHint")) : null,
      st.status === "offline" ? h("div", { class: "r-muted" }, d.last_seen ? tr("computers.lastSeen", { when: relTime(d.last_seen * 1000, Date.now(), currentLang()) }) : tr("computers.neverSeen")) : null,
      st.status === "offline" ? h("div", { class: "r-muted" }, tr("computers.offlineHint")) : null,
      st.action === "chat"
        ? h(
            "div",
            { class: "r-actions" },
            h("a", { class: "r-btn primary", href: `#/c/${d.id}`, "data-testid": "open-chat" }, tr("computers.chat")),
            h("a", { class: "r-btn", href: `#/c/${d.id}/approvals`, "data-testid": "open-approvals" }, tr("computers.approvals")),
          )
        : st.action === "pairAgain"
          ? h("button", { class: "r-btn primary block", type: "button", "data-testid": "pair-again", onclick: () => nav.go({ name: "pair" }) }, tr("computers.pairAgain"))
          : h("button", { class: "r-btn block", type: "button", onclick: () => nav.go({ name: "pair" }) }, tr("computers.pairThis")),
      pinned ? h("button", { class: "r-btn ghost", type: "button", onclick: () => void forget(d.id) }, tr("computers.forget")) : null,
    );
  };

  const forget = async (id: string) => {
    if (!confirm(tr("computers.forgetConfirm"))) return;
    try {
      await app.forgetComputer(id);
    } catch (e) {
      replace(note, banner("error", relayErrorText(e)));
      return;
    }
    if (!disposed) void load();
  };

  const draw = () => {
    const computers = app.state.devices.filter((d) => d.kind === "desktop" && !d.revoked_at);
    if (!computers.length) {
      replace(list, h("div", { class: "r-card" }, h("h2", null, tr("computers.none")), h("p", { class: "r-muted" }, tr("computers.noneHint"))));
      return;
    }
    const last = (d: RelayDevice) => app.state.computers.find((c) => c.id === d.id)?.lastConnectedAt ?? 0;
    const live = (d: RelayDevice) => Number(computerCardState(d, app.state.computers.find((c) => c.id === d.id)).status === "online");
    replace(list, ...[...computers].sort((a, b) => live(b) - live(a) || last(b) - last(a)).map(card));
  };

  // One polling loop: a load started while another runs (after "forget") only marks that a fresh one is due.
  let loading = false;
  let again = false;
  const load = async () => {
    clearTimeout(timer);
    if (loading) {
      again = true;
      return;
    }
    loading = true;
    try {
      await app.refreshDevices();
      if (!disposed) replace(note);
    } catch (e) {
      if (!disposed) replace(note, banner("error", relayErrorText(e)));
    }
    loading = false;
    if (disposed) return;
    draw();
    if (again) {
      again = false;
      return void load();
    }
    timer = setTimeout(load, 8000);
  };
  replace(list, h("div", { class: "r-muted" }, tr("common.loading")));
  void load();
  return {
    el: wrap,
    dispose: () => {
      disposed = true;
      clearTimeout(timer);
    },
  };
}
