// POLYMIND: in-app updates. The desktop shell checks the signed releases on GitHub; a plain browser has no updater and the
// card stays hidden ({unsupported:true}).
import { createSignal, Show } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { advertised } from "./store.ts";

type Check = { unsupported?: boolean; current?: string; available?: boolean; version?: string | null; notes?: string | null };

const S = {
  title: ["Updates", "Güncellemeler"],
  check: ["Check for updates", "Güncellemeleri denetle"],
  checking: ["Checking…", "Denetleniyor…"],
  upToDate: ["You are on the latest version", "En son sürümdesiniz"],
  available: ["New version available:", "Yeni sürüm var:"],
  install: ["Update and restart", "Güncelle ve yeniden başlat"],
  installing: ["Downloading and installing…", "İndiriliyor ve kuruluyor…"],
  current: ["Current version", "Geçerli sürüm"],
} as const;
const g = (k: keyof typeof S) => (getLocale().toLowerCase().startsWith("tr") ? S[k][1] : S[k][0]);

export function UpdateCard(props: { app: ApplicationContext }) {
  const [res, setRes] = createSignal<Check | null>(null);
  const [busy, setBusy] = createSignal<"check" | "install" | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [supported, setSupported] = createSignal(true);
  const call = <T,>(method: string) => {
    const client = props.app.gateway.snapshot.client;
    return client ? client.request<T>(method, {}) : Promise.reject(new Error("not connected"));
  };
  const check = async () => {
    setBusy("check");
    setError(null);
    try {
      const r = await call<Check>("polymind.update.check");
      if (r.unsupported) {
        setSupported(false);
      }
      setRes(r);
    } catch (e) {
      setError(formatUiError(e));
    } finally {
      setBusy(null);
    }
  };
  const install = async () => {
    setBusy("install");
    setError(null);
    try {
      await call("polymind.update.install");
    } catch (e) {
      setError(formatUiError(e));
      setBusy(null);
    }
  };

  return (
    <Show when={advertised("polymind.update.check") && supported()}>
      <section class="pm-acc-github">
        <h3>{g("title")}</h3>
        <div class="pm-acc-github-row">
          <button class="btn btn--sm" type="button" disabled={busy() !== null} onClick={() => void check()}>
            {busy() === "check" ? g("checking") : g("check")}
          </button>
          <Show when={res()}>
            {(r) => (
              <>
                <Show when={r().current}><span class="muted">{g("current")}: {r().current}</span></Show>
                <Show when={!r().available}><span>{g("upToDate")}</span></Show>
                <Show when={r().available}>
                  <span>{g("available")} <strong>{r().version}</strong></span>
                  <button class="btn btn--sm" type="button" disabled={busy() !== null} onClick={() => void install()}>
                    {busy() === "install" ? g("installing") : g("install")}
                  </button>
                </Show>
              </>
            )}
          </Show>
        </div>
        <Show when={res()?.available && res()?.notes}>{(n) => <p class="muted">{n()}</p>}</Show>
        <Show when={error()}>{(m) => <p class="pm-acc-github-error">{m()}</p>}</Show>
      </section>
    </Show>
  );
}
