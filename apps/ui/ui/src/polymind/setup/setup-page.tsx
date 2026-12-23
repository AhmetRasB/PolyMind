// POLYMIND: first-run setup wizard. Walks the user through getting free API keys, one provider at a time:
// pick providers, open each provider's own sign-up page, paste the key, test it. Keys go through the same
// `polymind.keys.add` call as the Accounts page (stored by the host, never shown again, never logged).
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { SettingsSecretInput } from "../../components/solid/settings-ui.tsx";
import { openDefaultAgentMainChat } from "../../app/agent-main-chat.ts";
import { EXTERNAL_LINK_TARGET, buildExternalLinkRel } from "../../lib/external-link.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { addKey, advertised, bindApp, loadProviders, METHOD, providers, removeKey, testProvider, type ProviderView } from "../accounts/store.ts";
import { sanitizeDescription } from "../accounts/logic.ts";
import { GENERIC_STEPS, GUIDES } from "./guides.ts";
import { markSetupDone } from "./first-run.ts";
import { gatewayRevision } from "../shell/gateway-revision.ts";
import { addedKeyLabel, decodeWizard, encodeWizard, orderPicked, pickedForMore, WIZARD_STORAGE_KEY, wizardBack } from "./logic.ts";
import { apiKeyProblem, cleanSecretValue, knownServerError } from "../secrets/logic.ts";
import { tsec } from "../secrets/strings.ts";
import { L, SS } from "./strings.ts";
import "./setup.css";

type Step = "welcome" | "pick" | "key" | "done";

// sessionStorage: a reload (or the page being opened again in the same window) keeps the step and the picks.
function readSaved() {
  try {
    return decodeWizard(sessionStorage.getItem(WIZARD_STORAGE_KEY));
  } catch {
    return null;
  }
}
function writeSaved(raw: string | null) {
  try {
    if (raw === null) {
      sessionStorage.removeItem(WIZARD_STORAGE_KEY);
    } else {
      sessionStorage.setItem(WIZARD_STORAGE_KEY, raw);
    }
  } catch {
    // private mode or storage full: a reload then starts again, which is harmless
  }
}
type Outcome = { state: "ok"; latencyMs: number } | { state: "failed"; error: string } | { state: "skipped" };

const rankOf = (p: ProviderView) => GUIDES[p.id]?.rank ?? 50;
/** Media-only providers (fal, Replicate, Runway, ElevenLabs) hold keys for Studio, not chat models: not listed here
 * (S2-127). The server flag is read when it sends one. */
const mediaOnly = (p: ProviderView) => (p as ProviderView & { mediaOnly?: unknown }).mediaOnly === true;

export function SetupPage() {
  const app = useApplication();
  bindApp(app);
  const connected = () => (gatewayRevision(), app.gateway.snapshot.phase === "connected");
  const saved = readSaved();
  const [step, setStep] = createSignal<Step>(saved?.step ?? "welcome");
  const [picked, setPicked] = createSignal<string[]>(saved?.picked ?? []);
  const [index, setIndex] = createSignal(saved?.index ?? 0);
  const [outcomes, setOutcomes] = createSignal<Record<string, Outcome>>(saved?.outcomes ?? {});
  const [secret, setSecret] = createSignal("");
  const [visible, setVisible] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [message, setMessage] = createSignal<string | null>(null);
  // restored picks are the user's own choice: do not overwrite them with the preselection
  let seeded = saved !== null;
  // A plain flag: finishing clears the saved state, and the effect below must not write it back afterwards.
  let finished = false;
  createEffect(
    () => encodeWizard({ step: step(), picked: picked(), index: index(), outcomes: outcomes() }),
    (raw) => {
      if (!finished) {
        writeSaved(raw);
      }
    },
  );
  // A plain flag, not `busy()`: Solid batches signal writes, so a second click in the same tick would read the old value.
  let saveInFlight = false;

  const reload = () => {
    setMessage(null);
    void loadProviders().catch((e) => setMessage(formatUiError(e)));
  };
  // The memo matters: an effect's apply runs every time its compute runs, and `advertised()` re-runs on every gateway
  // snapshot change. Without it the provider list would be fetched again on each of them.
  const ready = createMemo(() => advertised(METHOD.providers));
  createEffect(ready, (ok) => {
    if (ok) {
      reload();
    }
  });

  const keyless = createMemo(() => (providers() ?? []).filter((p) => p.tier === "free" && p.auth === "none"));
  const keyed = createMemo(() =>
    (providers() ?? []).filter((p) => p.tier === "free" && p.auth === "api_key" && !mediaOnly(p)).sort((a, b) => rankOf(a) - rankOf(b)),
  );
  const current = createMemo(() => (providers() ?? []).find((p) => p.id === picked()[index()]));
  // A restored key step whose provider is gone (or no longer listed) would show an empty page: go back to the list.
  createEffect(
    () => step() === "key" && providers() !== null && !current(),
    (lost) => {
      if (lost) {
        setIndex(0);
        setStep("pick");
      }
    },
  );
  const hasKey = (p: ProviderView) => p.keys.length > 0;

  // Preselect the simple ones (no card, no extra account data, no key yet) once, when the list first arrives.
  createEffect(
    () => keyed().length,
    (n) => {
      if (n > 0 && !seeded) {
        seeded = true;
        setPicked(keyed().filter((p) => !hasKey(p) && !GUIDES[p.id]?.needsCard && !GUIDES[p.id]?.advanced && rankOf(p) <= 5).map((p) => p.id));
      }
    },
  );

  const toggle = (id: string) => setPicked((cur) => (cur.includes(id) ? cur.filter((x) => x !== id) : [...cur, id]));

  function begin() {
    // keep the order of the list, not the order of clicking
    const next = orderPicked(
      keyed().map((p) => p.id),
      picked(),
    );
    setPicked(next);
    setIndex(0);
    setSecret("");
    setVisible(false);
    setMessage(null);
    setStep(next.length ? "key" : "done");
  }

  function advance() {
    setSecret("");
    setVisible(false);
    setMessage(null);
    if (index() + 1 >= picked().length) {
      setStep("done");
    } else {
      setIndex((i) => i + 1);
    }
  }

  function skip() {
    const p = current();
    if (p) {
      setOutcomes((o) => ({ ...o, [p.id]: { state: "skipped" } }));
    }
    advance();
  }

  /** A known server refusal in the reader's language; other text as it came. */
  const readable = (text: string) => {
    const known = knownServerError(text);
    return known ? tsec(known) : text;
  };

  async function saveAndTest() {
    const p = current();
    const key = cleanSecretValue(secret());
    if (!p || !key || saveInFlight) {
      return;
    }
    // A key that cannot be one is a form problem, not a failed test: say what is wrong and keep the field.
    const problem = apiKeyProblem(key);
    if (problem) {
      setMessage(tsec(problem));
      return;
    }
    saveInFlight = true;
    setBusy(true);
    setMessage(null);
    const before = p.keys.map((k) => k.label);
    let saved = false;
    // a key that failed its test must not linger next to the corrected one
    const dropAdded = async () => {
      const after = ((providers() ?? []).find((x) => x.id === p.id)?.keys ?? []).map((k) => k.label);
      const label = addedKeyLabel(before, after);
      if (label !== null) {
        await removeKey(p.id, label).catch(() => undefined);
      }
    };
    try {
      await addKey(p.id, key, "");
      saved = true;
      setSecret("");
      const r = await testProvider(p.id);
      if (!r.ok) {
        await dropAdded();
      }
      setOutcomes((o) => ({ ...o, [p.id]: r.ok ? { state: "ok", latencyMs: r.latencyMs } : { state: "failed", error: r.error ?? "" } }));
    } catch (e) {
      if (saved) {
        await dropAdded();
        setOutcomes((o) => ({ ...o, [p.id]: { state: "failed", error: readable(formatUiError(e)) } }));
      } else {
        // Refused before any test ran (the key was not stored): a form message, not "the test failed".
        setMessage(readable(formatUiError(e)));
      }
    } finally {
      saveInFlight = false;
      setBusy(false);
    }
  }

  const outcome = () => (current() ? outcomes()[current()!.id] : undefined);
  const goBack = () => {
    const b = wizardBack(step(), index());
    setSecret("");
    setVisible(false);
    setMessage(null);
    setIndex(b.index);
    setStep(b.step);
  };
  const forget = () => {
    finished = true;
    writeSaved(null);
  };
  const finish = () => {
    forget();
    markSetupDone("done");
    openDefaultAgentMainChat(app); // POLYMIND: a bare /chat has no session and logs a not-found navigation error
  };
  const later = () => {
    forget();
    markSetupDone("skipped");
    openDefaultAgentMainChat(app); // POLYMIND: a bare /chat has no session and logs a not-found navigation error
  };

  // A failed provider load must be visible (and retryable) on every step, not only while entering a key.
  const LoadProblem = () => (
    <Show when={step() !== "key" && message()}>
      {(m) => (
        <div class="pm-setup__actions" role="alert">
          <p class="pm-setup__warn">{m()}</p>
          <button class="btn btn--sm" type="button" onClick={reload}>
            {L(SS.retry)}
          </button>
        </div>
      )}
    </Show>
  );

  return (
    <div class="pm-setup">
      <header class="pm-setup__head">
        <h1>{L(SS.title)}</h1>
        <p>{L(SS.subtitle)}</p>
      </header>

      <Show when={advertised(METHOD.providers)} fallback={<p class="pm-setup__muted">{L(connected() ? SS.unavailable : SS.reconnecting)}</p>}>
        <Show when={step() === "welcome"}>
          <section class="pm-setup__card">
            <h2>{L(SS.welcomeTitle)}</h2>
            <p>{L(SS.welcomeBody)}</p>
            <Show when={keyless().length > 0}>
              <p class="pm-setup__muted">
                {L(SS.keylessNow)} <strong>{keyless().map((p) => p.displayName).join(", ")}</strong>
              </p>
            </Show>
            <p class="pm-setup__muted">{L(SS.privacy)}</p>
            <LoadProblem />
            <div class="pm-setup__actions">
              <button class="btn primary" type="button" onClick={() => setStep("pick")}>
                {L(SS.start)}
              </button>
              <button class="btn btn--ghost" type="button" onClick={later}>
                {L(SS.later)}
              </button>
            </div>
          </section>
        </Show>

        <Show when={step() === "pick"}>
          <section class="pm-setup__card">
            <h2>{L(SS.pickTitle)}</h2>
            <p class="pm-setup__muted">{L(SS.pickBody)}</p>
            <LoadProblem />
            <Show when={providers() === null && !message()}>
              <p class="pm-setup__muted" role="status">
                {L(SS.loading)}
              </p>
            </Show>
            <Show when={providers() !== null && keyed().length === 0}>
              <p class="pm-setup__muted">{L(SS.noProviders)}</p>
            </Show>
            <ul class="pm-setup__list">
              <For each={keyed()}>
                {(p) => {
                  const g = () => GUIDES[p.id];
                  return (
                    <li class="pm-setup__row">
                      <label>
                        <input type="checkbox" checked={picked().includes(p.id)} disabled={hasKey(p)} onChange={() => toggle(p.id)} />
                        <span class="pm-setup__name">{p.displayName}</span>
                      </label>
                      <span class="pm-setup__gets">{g() ? L(g()!.gets) : (sanitizeDescription(p.description) ?? "")}</span>
                      <span class="pm-setup__badges">
                        <Show when={hasKey(p)}>
                          <span class="pm-setup__badge pm-setup__badge--ok">{L(SS.hasKey)}</span>
                        </Show>
                        <Show when={g()?.needsCard}>
                          <span class="pm-setup__badge pm-setup__badge--warn">{L(SS.needsCard)}</span>
                        </Show>
                        <Show when={g()?.advanced}>
                          <span class="pm-setup__badge">{L(SS.advanced)}</span>
                        </Show>
                      </span>
                      <Show when={g()?.advanced}>
                        <span class="pm-setup__note">{L(g()!.advanced!)}</span>
                      </Show>
                    </li>
                  );
                }}
              </For>
            </ul>
            <div class="pm-setup__actions">
              <button class="btn primary" type="button" onClick={begin}>
                {picked().length ? L(SS.continue) : L(SS.noneSelected)}
              </button>
              <button class="btn btn--ghost" type="button" onClick={goBack}>
                {L(SS.back)}
              </button>
            </div>
          </section>
        </Show>

        <Show when={step() === "key" && current()}>
          {(_) => {
            const p = () => current()!;
            const g = () => GUIDES[p().id];
            const steps = () => g()?.steps ?? GENERIC_STEPS;
            const prefixWarn = () => {
              const pre = g()?.prefix;
              const v = secret().trim();
              return Boolean(pre && v.length > 6 && !v.startsWith(pre));
            };
            return (
              <section class="pm-setup__card">
                <p class="pm-setup__progress">
                  {L(SS.stepOf)} {index() + 1} / {picked().length}
                </p>
                <h2>{p().displayName}</h2>
                <p class="pm-setup__muted">{g() ? L(g()!.gets) : (sanitizeDescription(p().description) ?? "")}</p>
                <Show when={g()?.needsCard}>
                  <p class="pm-setup__warn">{L(SS.cardWarning)}</p>
                </Show>
                <Show when={g()?.advanced}>
                  {(adv) => <p class="pm-setup__warn">{L(adv())}</p>}
                </Show>
                <ol class="pm-setup__steps">
                  <For each={steps()}>{(s) => <li>{L(s)}</li>}</For>
                </ol>
                <Show when={p().signupUrl}>
                  <a class="btn" href={p().signupUrl!} target={EXTERNAL_LINK_TARGET} rel={buildExternalLinkRel()}>
                    {L(SS.openSite)} ↗
                  </a>
                </Show>

                <Show when={outcome()?.state !== "ok"}>
                  <form
                    class="pm-setup__field"
                    onSubmit={(e) => {
                      e.preventDefault();
                      void saveAndTest();
                    }}
                  >
                    <label>{L(SS.pasteKey)}</label>
                    <SettingsSecretInput
                      ariaLabel={L(SS.keyAria).replace("{name}", p().displayName)}
                      value={secret()}
                      placeholder={g()?.prefix ? `${g()!.prefix}…` : "…"}
                      visible={visible()}
                      disabled={busy()}
                      toggleLabel={L(SS.show)}
                      onInput={(v) => {
                        setSecret(v);
                        setMessage(null);
                      }}
                      onToggle={() => setVisible((v) => !v)}
                    />
                    <Show when={prefixWarn()}>
                      <span class="pm-setup__note">{L(SS.prefixHint)} {g()!.prefix}</span>
                    </Show>
                  </form>
                </Show>

                <Show when={outcome()?.state === "ok"}>
                  <p class="pm-setup__ok">
                    {L(SS.works)} <Show when={outcome()?.state === "ok"}>({(outcome() as { latencyMs: number }).latencyMs} ms)</Show>
                  </p>
                </Show>
                <Show when={outcome()?.state === "failed"}>
                  <p class="pm-setup__warn">
                    {L(SS.failed)} {readable((outcome() as { error: string }).error) || L(SS.failedGeneric)}
                  </p>
                </Show>
                <Show when={message()}>
                  <p class="pm-setup__warn">{message()}</p>
                </Show>

                <div class="pm-setup__actions">
                  <Show
                    when={outcome()?.state === "ok"}
                    fallback={
                      <>
                        <button class="btn primary" type="button" disabled={busy() || !cleanSecretValue(secret())} onClick={() => void saveAndTest()}>
                          {busy() ? L(SS.testing) : L(SS.saveTest)}
                        </button>
                        <button class="btn btn--ghost" type="button" disabled={busy()} onClick={skip}>
                          {L(SS.skip)}
                        </button>
                        <button class="btn btn--ghost" type="button" disabled={busy()} onClick={goBack}>
                          {L(SS.back)}
                        </button>
                      </>
                    }
                  >
                    <button class="btn primary" type="button" onClick={advance}>
                      {index() + 1 >= picked().length ? L(SS.finish) : L(SS.next)}
                    </button>
                    <button class="btn btn--ghost" type="button" onClick={goBack}>
                      {L(SS.back)}
                    </button>
                  </Show>
                </div>
              </section>
            );
          }}
        </Show>

        <Show when={step() === "done"}>
          <section class="pm-setup__card">
            <h2>{L(SS.doneTitle)}</h2>
            <ul class="pm-setup__list">
              <For each={picked()}>
                {(id) => {
                  const o = () => outcomes()[id];
                  const name = () => (providers() ?? []).find((p) => p.id === id)?.displayName ?? id;
                  return (
                    <li class="pm-setup__row">
                      <span class="pm-setup__name">{name()}</span>
                      <span class={`pm-setup__badge ${o()?.state === "ok" ? "pm-setup__badge--ok" : o()?.state === "failed" ? "pm-setup__badge--warn" : ""}`}>
                        {o()?.state === "ok" ? L(SS.works) : o()?.state === "failed" ? L(SS.failedShort) : L(SS.skipped)}
                      </span>
                    </li>
                  );
                }}
              </For>
            </ul>
            <p class="pm-setup__muted">{L(SS.doneBody)}</p>
            <div class="pm-setup__actions">
              <button class="btn primary" type="button" onClick={finish}>
                {L(SS.startChat)}
              </button>
              <button class="btn btn--ghost" type="button" onClick={() => {
                  setPicked(pickedForMore(picked(), outcomes()));
                  setStep("pick");
                }}>
                {L(SS.addMore)}
              </button>
            </div>
          </section>
        </Show>
      </Show>
    </div>
  );
}
