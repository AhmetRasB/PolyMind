// POLYMIND: optional GitHub sign-in (Device Flow) card. The token never reaches the UI: the server keeps it in the OS
// keychain and only sends the profile (login, name, avatar).
import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { advertised } from "./store.ts";
import { ta } from "./strings.ts";

type Status = {
  signedIn: boolean;
  profile: { login: string; name?: string | null; avatarUrl?: string | null; profileUrl?: string | null } | null;
  pending: { userCode: string; verificationUri: string; expiresAt: number } | null;
  error: string | null;
};

const S = {
  title: ["GitHub account", "GitHub hesabı"],
  hint: ["Optional. Polymind works fully without it; it only gives you an identity (name and avatar).", "İsteğe bağlı. Polymind bunsuz da tam çalışır; yalnızca bir kimlik (ad ve avatar) verir."],
  signIn: ["Sign in with GitHub", "GitHub ile giriş yap"],
  signOut: ["Sign out", "Çıkış yap"],
  cancel: ["Cancel", "Vazgeç"],
  open: ["Open GitHub", "GitHub'ı aç"],
  code: ["Enter this code on GitHub:", "GitHub'da şu kodu girin:"],
  waiting: ["Waiting for approval…", "Onay bekleniyor…"],
  signedAs: ["Signed in as", "Giriş yapıldı:"],
} as const;
const g = (k: keyof typeof S) => (getLocale().toLowerCase().startsWith("tr") ? S[k][1] : S[k][0]);

export function GithubCard(props: { app: ApplicationContext }) {
  const [status, setStatus] = createSignal<Status | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  // One call at a time: a double click must not start two sign-ins or race a sign-out.
  const [busy, setBusy] = createSignal(false);
  const call = <T,>(method: string) => {
    const client = props.app.gateway.snapshot.client;
    return client ? client.request<T>(method, {}) : Promise.reject(new Error(ta("notConnected")));
  };
  const load = () => call<Status>("polymind.github.status").then(setStatus, () => undefined);
  // Load when the method becomes available (first `hello`, and again after a reconnect), not only once at mount:
  // a mount before the connection is up would otherwise leave the card hidden for good.
  createEffect(
    () => advertised("polymind.github.status"),
    (ok) => {
      if (ok) {
        void load();
      }
    },
  );
  const off = props.app.gateway.subscribeEvents((e) => {
    if ((e as { event?: string }).event === "polymind.github.changed") {
      void load();
    }
  });
  onCleanup(off);

  // Plain flag, not the signal: two clicks in one tick must send one request.
  let running = false;
  const run = (method: string) => async () => {
    if (running) {
      return;
    }
    running = true;
    setBusy(true);
    setError(null);
    try {
      await call(method);
      await load();
    } catch (e) {
      setError(formatUiError(e));
    } finally {
      running = false;
      setBusy(false);
    }
  };
  const start = run("polymind.github.login.start");

  return (
    <Show when={advertised("polymind.github.status") && status()}>
      {(s) => (
        <section class="pm-acc-github">
          <h3>{g("title")}</h3>
          <p class="muted">{g("hint")}</p>
          <Show when={s().signedIn && s().profile}>
            {(p) => (
              <div class="pm-acc-github-row">
                <Show when={p().avatarUrl}>{(u) => <img class="pm-acc-github-avatar" src={u()} alt="" width="28" height="28" referrerpolicy="no-referrer" />}</Show>
                <span>
                  {g("signedAs")} <a href={p().profileUrl ?? `https://github.com/${p().login}`} target="_blank" rel="noopener noreferrer">{p().name || p().login}</a>
                </span>
                <button class="btn btn--sm" type="button" disabled={busy()} onClick={() => void run("polymind.github.logout")()}>{g("signOut")}</button>
              </div>
            )}
          </Show>
          <Show when={!s().signedIn && s().pending}>
            {(p) => (
              <div class="pm-acc-github-row">
                <span>{g("code")}</span>
                <code class="pm-acc-github-code">{p().userCode}</code>
                <a class="btn btn--sm" href={p().verificationUri} target="_blank" rel="noopener noreferrer">{g("open")}</a>
                <span class="muted">{g("waiting")}</span>
                <button class="btn btn--sm" type="button" disabled={busy()} onClick={() => void run("polymind.github.login.cancel")()}>{g("cancel")}</button>
              </div>
            )}
          </Show>
          <Show when={!s().signedIn && !s().pending}>
            <div class="pm-acc-github-row">
              <button class="btn btn--sm" type="button" disabled={busy()} onClick={() => void start()}>{g("signIn")}</button>
            </div>
          </Show>
          <Show when={error() ?? s().error}>{(m) => <p class="pm-acc-github-error">{m()}</p>}</Show>
        </section>
      )}
    </Show>
  );
}
