// POLYMIND: calendar settings dialog: private calendar links (add with a test, rename, refresh, remove), .ics import,
// Google / Microsoft 365 connectors with the shortest setup steps, reminder and refresh settings.
import { createEffect, createSignal, For, Show } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { Icon } from "../../components/solid/icon.tsx";
import { Switch } from "../../components/solid/switch.tsx";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { showToast } from "../../lib/toast.ts";
import type { StudioGateway } from "../studio/api.ts";
import { Badge, ErrorNote, Field, StudioDialog } from "../studio/ui.tsx";
import { focusWhenConnected } from "../access/logic.ts";
import { cal } from "./calendar-i18n.ts";
import { agoParts, connectorBadge, connectorSteps, linkProblem, meetingDayText, timeRange, type CalConnector, type CalSettings, type CalSource } from "./calendar-logic.ts";
import type { CalendarData } from "./calendar-panel.tsx";
import { serverError, serverText } from "./server-i18n.ts";

type TestResult = { ok: boolean; count?: number; error?: string; next?: Array<{ title: string; startMs: number; endMs: number; allDay: boolean; provider?: string | null }> };

const INTERVALS = [5, 10, 15, 30, 60];
const LEADS = [1, 5, 10, 15];

function ago(at: number | null | undefined, now: number): string {
  const p = agoParts(at, now);
  return p ? cal(p.key, { n: p.n }) : cal("links.never");
}

export function CalendarSourcesDialog(props: {
  gateway: StudioGateway;
  data: CalendarData;
  now: number;
  onClose: () => void;
  onChanged: () => void;
  onImportFile: (file: File) => void;
}) {
  const gw = props.gateway;
  const lang = () => (getLocale() === "tr" ? "tr" : "en");
  const [url, setUrl] = createSignal("");
  const [name, setName] = createSignal("");
  const [busy, setBusy] = createSignal<string | null>(null);
  const [err, setErr] = createSignal<string | null>(null);
  const [test, setTest] = createSignal<TestResult | null>(null);
  const [editing, setEditing] = createSignal<string | null>(null);
  const [draft, setDraft] = createSignal("");
  const [email, setEmail] = createSignal(props.data.settings.googleEmail);

  const settings = (): CalSettings => props.data.settings;
  // Errors from any section show at the top of the dialog: bring them into view, the user may be far below.
  let errBox: HTMLDivElement | undefined;
  createEffect(
    () => err(),
    (message) => {
      if (message && errBox) {
        errBox.scrollIntoView({ block: "nearest", behavior: "smooth" });
      }
    },
  );
  let fileInput: HTMLInputElement | undefined;

  async function run<T>(key: string, fn: () => Promise<T>): Promise<T | undefined> {
    setBusy(key);
    setErr(null);
    try {
      return await fn();
    } catch (e) {
      setErr(serverError(e));
      return undefined;
    } finally {
      // Another row's action may have started meanwhile: only clear our own mark.
      setBusy((cur) => (cur === key ? null : cur));
    }
  }

  const checkLink = (): boolean => {
    const p = linkProblem(url());
    if (p) {
      setErr(p === "empty" ? cal("links.url") : cal("links.badLink"));
      return false;
    }
    return true;
  };

  async function doTest() {
    if (!checkLink()) {
      return;
    }
    const r = await run("test", () => gw.call<TestResult>("polymind.calendar.sources.test", { url: url().trim() }));
    if (r) {
      setTest(r);
    }
  }

  async function doAdd() {
    if (!checkLink()) {
      return;
    }
    const r = await run("add", () => gw.call("polymind.calendar.sources.add", { url: url().trim(), name: name().trim() || undefined }));
    if (r) {
      setUrl("");
      setName("");
      setTest(null);
      showToast({ message: cal("links.added"), severity: "success" });
      props.onChanged();
    }
  }

  async function saveSettings(patch: Record<string, unknown>) {
    const r = await run("settings", () => gw.call("polymind.calendar.settings.set", patch));
    if (r) {
      showToast({ message: cal("settings.saved"), severity: "success" });
      props.onChanged();
    }
  }

  async function rename(s: CalSource) {
    const n = draft().trim();
    setEditing(null);
    if (n && n !== s.name) {
      await run(s.id, () => gw.call("polymind.calendar.sources.update", { id: s.id, name: n }));
      props.onChanged();
    }
  }

  async function remove(s: CalSource) {
    const ok = await showConfirmDialog({
      title: cal("links.removeTitle", { name: s.name }),
      message: cal("links.removeMessage"),
      confirmLabel: cal("links.remove"),
      danger: true,
    });
    if (ok) {
      await run(s.id, () => gw.call("polymind.calendar.sources.remove", { id: s.id }));
      props.onChanged();
    }
  }

  async function refresh(id: string) {
    const r = await run(id, () => gw.call<{ results: Array<{ ok: boolean; error?: string }> }>("polymind.calendar.sources.refresh", { id }));
    if (r?.results?.[0] && !r.results[0].ok) {
      setErr(r.results[0].error ? serverText(r.results[0].error) : null);
    }
    props.onChanged();
  }

  const openMarket = () => {
    props.onClose();
    gw.app.navigate("studio", { search: "?tab=tools&view=market" });
  };

  return (
    <StudioDialog
      label={cal("dialog.title")}
      width={680}
      busy={busy() !== null}
      onClose={props.onClose}
      footer={
        <button type="button" class="btn" onClick={props.onClose}>
          {cal("dialog.close")}
        </button>
      }
    >
      <div ref={errBox}>
        <ErrorNote message={err()} />
      </div>

      <section class="calset">
        <h3 class="calset__title">{cal("links.title")}</h3>
        <p class="calset__hint">{cal("links.hint")}</p>
        <Show when={props.data.sources.length > 0} fallback={<p class="studio-note">{cal("links.none")}</p>}>
          <ul class="calsrc">
            <For each={props.data.sources} keyed={(s) => s.id}>
              {(s) => (
                <li class="calsrc__row">
                  <div class="calsrc__main">
                    <Show
                      when={editing() === s().id}
                      fallback={
                        <span class="calsrc__name">
                          {s().name}
                          <Show when={s().kind === "ics-file"}>
                            <Badge>{cal("links.file")}</Badge>
                          </Show>
                        </span>
                      }
                    >
                      <input
                        class="settings-input"
                        type="text"
                        maxlength={80}
                        aria-label={cal("links.rename")}
                        placeholder={cal("links.renamePrompt")}
                        value={draft()}
                        ref={(el) => focusWhenConnected(el)}
                        onInput={(e) => setDraft(e.currentTarget.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            void rename(s());
                          } else if (e.key === "Escape") {
                            // Cancels the rename only: without preventDefault the dialog would close too.
                            e.preventDefault();
                            e.stopPropagation();
                            setEditing(null);
                          }
                        }}
                      />
                    </Show>
                    <span class={["calsrc__state", { "calsrc__state--bad": s().lastOk === false }]}>
                      <Show when={s().urlHint}>
                        <span class="calsrc__host">{s().urlHint}</span>
                        {" · "}
                      </Show>
                      {s().lastOk === false ? cal("links.error", { message: serverText(s().lastError) }) : s().lastSyncAt ? cal("links.synced", { n: s().eventCount, time: ago(s().lastSyncAt, props.now) }) : cal("links.never")}
                    </span>
                  </div>
                  <div class="calsrc__actions">
                    <Switch ariaLabel={cal("links.enable", { name: s().name })} checked={s().enabled} saving={busy() === s().id} onChange={(on) => {
                      void run(s().id, () => gw.call("polymind.calendar.sources.update", { id: s().id, enabled: on })).then(() => props.onChanged());
                      return false;
                    }} />
                    <Show when={s().kind === "ics-url"}>
                      <button type="button" class="btn btn--sm btn--ghost" disabled={busy() === s().id} title={cal("links.refresh")} aria-label={cal("links.refresh")} onClick={() => void refresh(s().id)}>
                        <Icon name="repeat" />
                      </button>
                    </Show>
                    <button
                      type="button"
                      class="btn btn--sm btn--ghost"
                      title={cal("links.rename")}
                      aria-label={cal("links.rename")}
                      onClick={() => {
                        if (editing() === s().id) {
                          void rename(s());
                        } else {
                          setDraft(s().name);
                          setEditing(s().id);
                        }
                      }}
                    >
                      <Icon name={editing() === s().id ? "check" : "pencil"} />
                    </button>
                    <button type="button" class="btn btn--sm btn--ghost" title={cal("links.remove")} aria-label={cal("links.remove")} onClick={() => void remove(s())}>
                      <Icon name="x" />
                    </button>
                  </div>
                </li>
              )}
            </For>
          </ul>
        </Show>

        <div class="calset__form">
          <Field label={cal("links.url")} hint={cal("links.secret")}>
            <input
              class="settings-input"
              type="text"
              autocomplete="off"
              spellcheck={false}
              placeholder={cal("links.urlPlaceholder")}
              value={url()}
              onInput={(e) => {
                setUrl(e.currentTarget.value);
                setTest(null);
              }}
              onKeyDown={(e) => {
                // Enter tests the link (nothing is stored until Add).
                if (e.key === "Enter" && !e.isComposing && busy() === null && url().trim()) {
                  e.preventDefault();
                  void doTest();
                }
              }}
            />
          </Field>
          <Field label={cal("links.name")}>
            <input class="settings-input" type="text" maxlength={80} value={name()} onInput={(e) => setName(e.currentTarget.value)} />
          </Field>
          <div class="calset__buttons">
            <button type="button" class="btn" disabled={busy() !== null || !url().trim()} onClick={() => void doTest()}>
              {cal("links.test")}
            </button>
            <button type="button" class="btn primary" disabled={busy() !== null || !url().trim()} onClick={() => void doAdd()}>
              <Icon name="plus" /> {cal("links.add")}
            </button>
          </div>
          <Show when={test()}>
            <div class={["caltest", { "caltest--bad": test()!.ok === false }]} role="status">
              <Show when={test()!.ok} fallback={<span>{cal("links.testFail", { message: serverText(test()!.error) })}</span>}>
                <strong>{cal("links.testOk", { n: test()!.count ?? 0 })}</strong>
                <Show when={(test()!.next ?? []).length > 0}>
                  <span class="caltest__label">{cal("links.testNext")}</span>
                  <ul>
                    <For each={test()!.next ?? []} keyed={(n) => `${n.startMs}-${n.title}`}>
                      {(n) => (
                        <li>
                          {meetingDayText(n().startMs, lang())}{" "}
                          {n().allDay ? cal("row.allDay") : timeRange(n(), lang())} {n().title || cal("row.noTitle")}
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
              </Show>
            </div>
          </Show>
          <ul class="calset__steps">
            <li>{cal("links.google")}</li>
            <li>{cal("links.outlook")}</li>
            <li>{cal("links.apple")}</li>
          </ul>
        </div>
      </section>

      <section class="calset">
        <h3 class="calset__title">{cal("import.title")}</h3>
        <p class="calset__hint">{cal("import.hint")}</p>
        {/* A real button (a label around a hidden input is never reached with Tab). */}
        <input
          ref={fileInput}
          type="file"
          accept=".ics,text/calendar"
          hidden
          onChange={(e) => {
            const f = e.currentTarget.files?.[0];
            e.currentTarget.value = "";
            if (f) {
              props.onImportFile(f);
            }
          }}
        />
        <button type="button" class="btn calset__file" onClick={() => fileInput?.click()}>
          <Icon name="plus" /> {cal("import.choose")}
        </button>
      </section>

      <section class="calset">
        <h3 class="calset__title">{cal("conn.title")}</h3>
        <p class="calset__hint">{cal("conn.hint")}</p>
        <For each={props.data.connectors} keyed={(c) => c.id}>
          {(c) => (
            <ConnectorRow
              c={c()}
              settings={settings()}
              now={props.now}
              busy={busy() === c().id || busy() === "settings"}
              email={email()}
              onEmail={setEmail}
              onMarket={openMarket}
              onToggle={(on) => void saveSettings(c().key === "google" ? { useGoogleMcp: on } : { useMicrosoftMcp: on })}
              onSaveEmail={() => void saveSettings({ googleEmail: email().trim() })}
              onRefresh={() => void refresh(c().id)}
            />
          )}
        </For>
      </section>

      <section class="calset">
        <h3 class="calset__title">{cal("settings.title")}</h3>
        <div class="calset__grid">
          <label class="calset__inline">
            <span>{cal("settings.interval")}</span>
            <select class="settings-input" value={String(settings().intervalMinutes)} onChange={(e) => void saveSettings({ intervalMinutes: Number(e.currentTarget.value) })}>
              <For each={INTERVALS} keyed={(n) => String(n)}>
                {(n) => <option value={String(n())}>{cal("settings.minutes", { n: n() })}</option>}
              </For>
            </select>
          </label>
          <div class="calset__inline">
            <span>
              {cal("settings.notify")}
              <small class="calset__sub">{cal("settings.notifyHint")}</small>
            </span>
            <Switch ariaLabel={cal("settings.notify")} checked={settings().notify} saving={busy() === "settings"} onChange={(on) => {
              void saveSettings({ notify: on });
              return false;
            }} />
          </div>
          <label class="calset__inline">
            <span>{cal("settings.lead")}</span>
            <select class="settings-input" disabled={!settings().notify} value={String(settings().leadMinutes)} onChange={(e) => void saveSettings({ leadMinutes: Number(e.currentTarget.value) })}>
              <For each={LEADS} keyed={(n) => String(n)}>
                {(n) => <option value={String(n())}>{cal("settings.leadValue", { n: n() })}</option>}
              </For>
            </select>
          </label>
        </div>
      </section>
    </StudioDialog>
  );
}

function ConnectorRow(props: {
  c: CalConnector;
  settings: CalSettings;
  now: number;
  busy: boolean;
  email: string;
  onEmail: (v: string) => void;
  onMarket: () => void;
  onToggle: (on: boolean) => void;
  onSaveEmail: () => void;
  onRefresh: () => void;
}) {
  const c = () => props.c;
  const steps = () => connectorSteps(c());
  // A source that is on can always be switched off, even when its server stopped or fails: otherwise its error
  // would stay forever.
  const canToggle = () => c().enabled || (c().installed && c().state !== "noTool" && c().state !== "stopped" && c().state !== "error" && c().state !== "starting");
  return (
    <div class="calconn">
      <div class="calconn__head">
        <strong>{c().key === "google" ? cal("conn.google") : cal("conn.microsoft")}</strong>
        <Badge kind={connectorBadge(c().state)}>{cal(`conn.state.${c().state}`)}</Badge>
      </div>
      <Show when={steps().length > 0}>
        <ul class="calset__steps">
          <For each={steps()} keyed={(k) => k}>
            {(k) => <li>{cal(k())}</li>}
          </For>
        </ul>
      </Show>
      <Show when={c().key === "google" && c().installed}>
        <Field label={cal("conn.email")} hint={cal("conn.emailHint")}>
          <input
            class="settings-input"
            type="email"
            autocomplete="off"
            value={props.email}
            onInput={(e) => props.onEmail(e.currentTarget.value)}
            onBlur={() => {
              if (props.email.trim() !== props.settings.googleEmail) {
                props.onSaveEmail();
              }
            }}
          />
        </Field>
      </Show>
      <Show when={c().enabled && (c().lastOk === false || c().lastSyncAt)}>
        <p class={["calsrc__state", { "calsrc__state--bad": c().lastOk === false }]}>
          {c().lastOk === false ? cal("conn.lastError", { message: serverText(c().lastError) }) : cal("conn.lastOk", { n: c().eventCount, time: ago(c().lastSyncAt, props.now) })}
        </p>
      </Show>
      <div class="calset__buttons">
        <Show when={!c().installed || c().state === "notInstalled"}>
          <button type="button" class="btn" onClick={props.onMarket}>
            <Icon name="link" /> {cal("conn.open")}
          </button>
        </Show>
        <Show when={canToggle()}>
          <span class="calset__inline">
            <span>{cal("conn.use")}</span>
            <Switch ariaLabel={`${cal("conn.use")}: ${c().key === "google" ? cal("conn.google") : cal("conn.microsoft")}`} checked={c().enabled} saving={props.busy} onChange={(on) => {
              props.onToggle(on);
              return false;
            }} />
          </span>
        </Show>
        <Show when={c().enabled}>
          <button type="button" class="btn btn--sm btn--ghost" disabled={props.busy} onClick={props.onRefresh}>
            <Icon name="repeat" /> {cal("conn.refresh")}
          </button>
        </Show>
      </div>
    </div>
  );
}
