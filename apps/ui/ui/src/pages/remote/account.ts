import type { App } from "../../remote/app.ts";
import { currentLang, setLang, tr } from "../../remote/i18n.ts";
import { h, relTime, replace } from "./dom.ts";
import { banner, relayErrorText, topBar, type Nav, type Page } from "./common.ts";
import { installHint } from "./install.ts";
import { defaultDeviceName } from "../../remote/device.ts";
import { accountLabel, clipCodePoints } from "../../remote/page-logic.ts";

/** The phone name limit, counted in characters (code points) like the check in app.renameThisPhone. */
const NAME_MAX = 64;

export function renderActivity(app: App, nav: Nav): Page {
  const local = h("div", { class: "r-list" });
  const remote = h("div", { class: "r-list" });
  const lang = currentLang();
  const when = (ms: number) => relTime(ms, Date.now(), lang);
  const entry = (kind: string, at: number, detail?: string | null) =>
    h("div", { class: "r-row", "data-testid": "activity-row" }, h("div", { class: "grow" }, h("strong", null, tr(`activity.kind.${kind}`, {}, null) ?? kind), detail ? h("span", { class: "r-muted" }, ` · ${detail}`) : null), h("span", { class: "r-muted" }, when(at)));
  replace(local, ...(app.activity.length ? app.activity.map((a) => entry(a.kind, a.at, a.detail)) : [h("div", { class: "r-muted" }, tr("activity.empty"))]));
  replace(remote, h("div", { class: "r-muted" }, tr("common.loading")));
  app.client
    .accountEvents()
    .then((r) => replace(remote, ...(r.events.length ? r.events.slice(0, 30).map((e) => entry(e.kind, e.at * 1000, null)) : [h("div", { class: "r-muted" }, tr("activity.empty"))])))
    .catch((e) => replace(remote, banner("error", relayErrorText(e))));
  const el = h(
    "div",
    { style: "display:contents" },
    topBar(tr("activity.title"), { back: () => nav.go({ name: "computers" }) }),
    h(
      "div",
      { class: "r-main" },
      h("div", { class: "r-card" }, h("h2", null, tr("activity.thisPhone")), local),
      h("div", { class: "r-card" }, h("h2", null, tr("activity.account")), h("p", { class: "r-muted" }, tr("activity.accountHelp")), remote),
      banner("info", tr("activity.desktopNote")),
    ),
  );
  return { el, dispose: () => {} };
}

export function renderSettings(app: App, nav: Nav): Page {
  const msg = h("div", { "aria-live": "polite" });
  // No maxlength attribute: it counts UTF-16 units, so only 32 emoji fit. The input is clipped to 64 code points instead.
  const name = h("input", { class: "r-input", id: "dev-name", "aria-describedby": "dev-name-help", value: app.state.identity?.name ?? "", "data-testid": "device-name" }) as HTMLInputElement;
  name.addEventListener("input", () => {
    const clipped = clipCodePoints(name.value, NAME_MAX);
    if (clipped !== name.value) name.value = clipped;
  });
  const who = h("p", { class: "r-muted", "data-testid": "account-who" }, tr("common.loading"));
  app.client
    .account()
    .then((info) => {
      const l = accountLabel(info);
      if (l) who.textContent = tr(l.key, l.vars);
      else who.remove();
    })
    .catch(() => who.remove());
  if (!app.state.identity) {
    // not paired yet: the name it will enrol with
    void app.keys.getSetting<string>(`phoneName:${app.origin}`).then((n) => {
      if (!name.value) name.value = n || defaultDeviceName();
    });
  }
  const langSel = h("select", { class: "r-input", id: "lang" }, h("option", { value: "en" }, "English"), h("option", { value: "tr" }, "Türkçe")) as HTMLSelectElement;
  langSel.value = currentLang();
  langSel.onchange = () => {
    setLang(langSel.value as "en" | "tr");
    location.reload();
  };
  const action = (label: string, cls: string, fn: () => Promise<void>, testid?: string) =>
    h("button", { class: `r-btn block ${cls}`, type: "button", "data-testid": testid, onclick: () => void fn().catch((e) => replace(msg, banner("error", relayErrorText(e)))) }, label);
  const el = h(
    "div",
    { style: "display:contents" },
    topBar(tr("settings.title"), { back: () => nav.go({ name: "computers" }) }),
    h(
      "div",
      { class: "r-main" },
      installHint(app.keys, { dismissible: false }),
      h(
        "div",
        { class: "r-card" },
        h("h2", null, tr("settings.thisPhone")),
        h("div", { class: "r-field" }, h("label", { for: "dev-name" }, tr("settings.deviceName")), name, h("p", { class: "r-muted", id: "dev-name-help" }, tr("settings.deviceNameHelp"))),
        action(tr("settings.rename"), "", async () => {
          const saved = await app.renameThisPhone(name.value);
          name.value = saved;
          replace(msg, banner("ok", tr("settings.saved")));
        }),
        h("p", { class: "r-muted" }, tr("settings.relay", { host: new URL(app.origin).host })),
        h("div", { class: "r-field" }, h("label", { for: "lang" }, tr("settings.language")), langSel),
      ),
      h("div", { class: "r-card" }, h("h2", null, tr("settings.notifications")), h("p", { class: "r-muted" }, tr("settings.notificationsHelp"))),
      h(
        "div",
        { class: "r-card" },
        h("h2", null, tr("settings.account")),
        who,
        action(tr("settings.signOut"), "", async () => {
          await app.signOut();
          nav.replace({ name: "login" });
        }, "sign-out"),
        action(tr("settings.removePhone"), "danger", async () => {
          if (!confirm(tr("settings.removePhoneConfirm"))) return;
          const id = app.state.identity?.deviceId;
          if (id) await app.client.revokeDevice(id);
          await app.forgetEverything();
          nav.replace({ name: "login" });
        }, "remove-phone"),
      ),
      msg,
    ),
  );
  return { el, dispose: () => {} };
}
