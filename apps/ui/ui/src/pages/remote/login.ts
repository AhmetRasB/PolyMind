import type { App } from "../../remote/app.ts";
import { currentLang, setLang, tr, type Lang } from "../../remote/i18n.ts";
import { RelayError, pollUntilApproved } from "../../remote/relay-client.ts";
import { h, replace, safeHref } from "./dom.ts";
import { banner, relayErrorText, spinnerRow, topBar, type Nav, type Page } from "./common.ts";

function termsBlock(app: App, version: string | null, onChange: (accepted: boolean) => void): HTMLElement {
  const cb = h("input", { type: "checkbox", id: "terms-ok" }) as HTMLInputElement;
  cb.addEventListener("change", () => onChange(cb.checked));
  return h(
    "div",
    { class: "r-card" },
    h("h2", null, tr("terms.title")),
    h("p", { class: "r-muted" }, tr("terms.version", { version: version ?? "…" })),
    h("a", { href: safeHref(app.cfg.termsUrl) ?? "#", target: "_blank", rel: "noopener noreferrer" }, tr("terms.read")),
    h("label", { class: "r-check", for: "terms-ok" }, cb, h("span", null, tr("terms.accept"))),
  );
}

/** Language picker for the pages shown before sign-in (Settings, where it also lives, is only reachable after). */
export function langPicker(): HTMLElement {
  const sel = h("select", { class: "r-input", id: "login-lang", "data-testid": "login-lang", "aria-label": tr("settings.language") }, h("option", { value: "en" }, "English"), h("option", { value: "tr" }, "Türkçe")) as HTMLSelectElement;
  sel.value = currentLang();
  sel.onchange = () => {
    setLang(sel.value as Lang);
    location.reload();
  };
  return h("div", { class: "r-field" }, h("label", { for: "login-lang" }, tr("settings.language")), sel);
}

export function renderLogin(app: App, nav: Nav): Page {
  const root = h("div", { class: "r-main" });
  const wrap = h("div", { style: "display:contents" }, topBar(tr("login.title")), root);
  let flow: AbortController | null = null;
  let version: string | null = null;
  let accepted = false;
  let busy = false;
  const dynamic = h("div", { class: "r-list" });
  const errBox = h("div", { "aria-live": "polite" });

  const done = async () => {
    await app.onSignedIn();
    const s = app.state.session;
    nav.replace(s?.termsRequired ? { name: "terms" } : app.state.pendingLink ? { name: "pair" } : { name: "computers" });
  };

  const fail = (e: unknown) => {
    if (e instanceof RelayError && e.code === "ABORTED") return;
    replace(errBox, banner("error", relayErrorText(e)));
    busy = false;
    showChoices();
  };

  const startGithub = async () => {
    if (busy || !accepted) return;
    busy = true;
    flow = new AbortController();
    replace(errBox);
    try {
      const s = await app.client.githubStart(version ?? undefined);
      const href = safeHref(s.verification_uri);
      replace(
        dynamic,
        h(
          "div",
          { class: "r-card" },
          h("h2", null, tr("login.github.code")),
          h("div", { class: "r-code", "data-testid": "github-user-code" }, s.user_code),
          href ? h("a", { class: "r-btn primary block", href, target: "_blank", rel: "noopener noreferrer" }, tr("login.github.open")) : null,
          spinnerRow(tr("login.waiting")),
          h("button", { class: "r-btn block", type: "button", onclick: () => cancel() }, tr("common.cancel")),
        ),
      );
      const session = await pollUntilApproved(app.client, "github", s.request_id, { interval: s.interval, signal: flow.signal });
      void session;
      await done();
    } catch (e) {
      fail(e);
    }
  };

  const startEmail = async (raw: string) => {
    const email = raw.trim();
    if (busy || !accepted) return;
    if (!/^[^\s@]+@[^\s@]+$/.test(email)) return replace(errBox, banner("error", tr("login.email.invalid")));
    busy = true;
    flow = new AbortController();
    replace(errBox);
    try {
      const s = await app.client.emailStart(email, version ?? undefined);
      const code = h("input", { class: "r-input", id: "email-code", inputmode: "numeric", autocomplete: "one-time-code", maxlength: 12, placeholder: "00000000", "data-testid": "email-code" }) as HTMLInputElement;
      const verify = async () => {
        if (verifyBtn.disabled) return;
        // Full-width digits from some phone keyboards count as digits too.
        const c = code.value.normalize("NFKC").replace(/[\s-]/g, "");
        if (!/^\d{8}$/.test(c)) return replace(errBox, banner("error", tr("err.CODE_INVALID")));
        verifyBtn.disabled = true;
        replace(errBox);
        try {
          await app.client.emailVerify(s.request_id, c);
        } catch (e) {
          verifyBtn.disabled = false;
          replace(errBox, banner("error", relayErrorText(e)));
        }
      };
      const verifyBtn = h("button", { class: "r-btn primary block", type: "button", onclick: () => void verify() }, tr("login.email.verify")) as HTMLButtonElement;
      code.addEventListener("keydown", (e) => {
        if (e.key === "Enter" && !e.isComposing) {
          e.preventDefault();
          void verify();
        }
      });
      replace(
        dynamic,
        h(
          "div",
          { class: "r-card" },
          h("h2", null, tr("login.email.sent")),
          h("p", { class: "r-muted" }, tr("login.email.spam")),
          h("div", { class: "r-field" }, h("label", { for: "email-code" }, tr("login.email.code")), code),
          verifyBtn,
          spinnerRow(tr("login.waiting")),
          h("button", { class: "r-btn block", type: "button", onclick: () => cancel() }, tr("common.cancel")),
        ),
      );
      // The poll also completes when the user opens the link in the mail instead of typing the code.
      await pollUntilApproved(app.client, "email", s.request_id, { interval: s.interval, signal: flow.signal });
      await done();
    } catch (e) {
      fail(e);
    }
  };

  const cancel = () => {
    flow?.abort();
    busy = false;
    replace(errBox);
    showChoices();
  };

  const showChoices = () => {
    const email = h("input", { class: "r-input", id: "email", type: "email", autocomplete: "email", inputmode: "email", placeholder: "name@example.com", "data-testid": "email-input" }) as HTMLInputElement;
    const gh = h("button", { class: "r-btn primary block", type: "button", "data-testid": "github-btn", onclick: () => void startGithub() }, tr("login.github")) as HTMLButtonElement;
    const em = h("button", { class: "r-btn block", type: "button", "data-testid": "email-btn", onclick: () => void startEmail(email.value) }, tr("login.email")) as HTMLButtonElement;
    gh.disabled = em.disabled = !accepted;
    email.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !e.isComposing) {
        e.preventDefault();
        void startEmail(email.value);
      }
    });
    const t = termsBlock(app, version, (v) => {
      accepted = v;
      gh.disabled = em.disabled = !v;
    });
    (t.querySelector("input") as HTMLInputElement).checked = accepted;
    replace(
      dynamic,
      app.state.pendingLink ? banner("info", tr("login.pendingPair")) : null,
      h("div", { class: "r-card" }, h("p", { class: "r-muted" }, tr("login.explain"))),
      t,
      h("div", { class: "r-card" }, gh, h("div", { class: "r-field" }, h("label", { for: "email" }, tr("login.email.label")), email), em),
    );
  };

  // The last sign-out could not reach the relay: say it once here, where the user lands.
  const offlineNote = app.state.signedOutOffline ? banner("warn", tr("settings.signedOutOffline")) : null;
  if (offlineNote) app.set({ signedOutOffline: false });
  root.append(...(offlineNote ? [offlineNote] : []), errBox, dynamic, h("div", { class: "r-card" }, langPicker()));
  replace(dynamic, spinnerRow(tr("common.loading")));
  app.client
    .termsInfo()
    .then((r) => {
      version = r.current_version;
    })
    .catch((e) => replace(errBox, banner("error", relayErrorText(e))))
    .finally(showChoices);

  return {
    el: wrap,
    dispose: () => flow?.abort(),
  };
}

export function renderTerms(app: App, nav: Nav): Page {
  const root = h("div", { class: "r-main" });
  const wrap = h("div", { style: "display:contents" }, topBar(tr("terms.title")), root);
  const errBox = h("div");
  let ok = false;
  const btn = h("button", { class: "r-btn primary block", type: "button", disabled: true, "data-testid": "terms-accept" }, tr("terms.acceptBtn")) as HTMLButtonElement;
  // The guard keeps a signed-in account with new terms on this page: a failed load must offer a way on (retry or sign out).
  const failed = (e: unknown) =>
    replace(
      root,
      banner("error", relayErrorText(e)),
      h("button", { class: "r-btn primary block", type: "button", onclick: load }, tr("close.retry")),
      h("button", { class: "r-btn block", type: "button", onclick: () => void app.signOut().then(() => nav.replace({ name: "login" })) }, tr("settings.signOut")),
    );
  function load(): void {
    replace(root, spinnerRow(tr("common.loading")));
    app.client.termsStatus().then(show, failed);
  }
  const show = (s: { current_version: string }) => {
    ok = false;
    btn.disabled = true;
    const t = termsBlock(app, s.current_version, (v) => {
      ok = v;
      btn.disabled = !v;
    });
    btn.onclick = async () => {
      if (!ok) return;
      btn.disabled = true;
      try {
        await app.client.acceptTerms(s.current_version);
        await app.log("terms_accepted", s.current_version);
        await app.refreshSession();
        nav.replace(app.state.pendingLink ? { name: "pair" } : { name: "computers" });
      } catch (e) {
        btn.disabled = false;
        replace(errBox, banner("error", relayErrorText(e)));
      }
    };
    replace(root, banner("warn", tr("terms.required")), t, btn, errBox);
  };
  load();
  return { el: wrap, dispose: () => {} };
}
