// POLYMIND: live recording panel of the Meetings page. Records the microphone and the audio of the meeting app on
// this computer, shows level meters, a timer, pause/resume/stop and a live transcript, walks the user through the
// OS permissions, asks for the one-time recording notice and holds the detection settings.
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { showToast } from "../../lib/toast.ts";
import { errorMessage, useStudioGateway } from "../studio/api.ts";
import { Badge, ErrorNote, StudioDialog } from "../studio/ui.tsx";
import { clock, speakerKey, type Meeting } from "./logic.ts";
import { pmr } from "./record-i18n.ts";
import { serverCode, serverError, serverText } from "./server-i18n.ts";
import { stopAlreadyDone } from "./record-global.tsx";
import {
  applySegmentEvent,
  isBusyElsewhere,
  isSilent,
  isThisMeeting,
  levelPercent,
  permissionProblems,
  sentence,
  stageKey,
  systemUsable,
  type Level,
  type PermReport,
  type RecDevices,
  type RecSettings,
  type RecStatus,
} from "./record-logic.ts";
import "./record.css";

const START = "polymind.meetings.record.start";

function Meter(props: { label: string; level: Level | null | undefined; off?: boolean }) {
  // A source that stopped sending (or a paused recording) shows no level, not the last one it had.
  const pct = () => (props.off || props.level?.live === false ? 0 : levelPercent(props.level?.peak ?? props.level?.rms));
  return (
    <div class="recmeter" data-off={props.off ? "true" : undefined}>
      <span class="recmeter__label">{props.label}</span>
      <div
        class="recmeter__bar"
        role="meter"
        aria-label={props.label}
        aria-valuemin="0"
        aria-valuemax="100"
        aria-valuenow={pct()}
      >
        <div class="recmeter__fill" style={{ width: `${pct()}%` }} />
      </div>
      <span class="recmeter__note">
        {props.off ? pmr("meter.off") : isSilent(props.level) ? pmr("meter.silent") : `${pct()}%`}
      </span>
    </div>
  );
}

export function RecordPanel(props: {
  meeting: Meeting;
  /** The page's own transcribing/uploading state: recording is paused from starting while it runs. */
  blocked?: boolean;
  onChange: (m: Meeting) => void;
  onListChange?: () => void;
}) {
  const gw = useStudioGateway();
  const [status, setStatus] = createSignal<RecStatus | null>(null);
  const [perm, setPerm] = createSignal<PermReport | null>(null);
  const [devices, setDevices] = createSignal<RecDevices | null>(null);
  const [settings, setSettings] = createSignal<RecSettings | null>(null);
  const [wantMic, setWantMic] = createSignal(true);
  const [wantSystem, setWantSystem] = createSignal(true);
  const [consentOpen, setConsentOpen] = createSignal(false);
  const [starting, setStarting] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [permOpen, setPermOpen] = createSignal(false);
  const [browserNote, setBrowserNote] = createSignal<string | null>(null);
  // Between "stopped" and "done" the summary is being written: say so, or the panel looks finished and idle.
  const [summarizing, setSummarizing] = createSignal(false);

  const lang = () => (getLocale() === "tr" ? "tr" : "en");
  const advertised = createMemo(() => {
    gw.revision();
    return isGatewayMethodAdvertised(gw.app.gateway.snapshot, START) === true;
  });
  const mine = () => isThisMeeting(status(), props.meeting.id);
  const elsewhere = () => isBusyElsewhere(status(), props.meeting.id);
  const state = () => status()?.state ?? "idle";
  const active = () => mine() && state() !== "idle";
  const systemOk = () => systemUsable(devices());
  const problems = createMemo(() => permissionProblems(perm(), wantMic(), wantSystem() && systemOk()));
  const isMac = () => perm()?.platform === "macos";
  const isWin = () => perm()?.platform === "windows";

  async function refreshStatus() {
    try {
      setStatus(await gw.call<RecStatus>("polymind.meetings.record.status"));
    } catch {
      // the next poll tries again
    }
  }
  async function refreshPermission(notify = false) {
    try {
      setPerm(await gw.call<PermReport>("polymind.meetings.record.permission"));
      if (notify) {
        showToast({ message: pmr("perm.checked"), severity: "info" });
      }
    } catch (e) {
      setError(serverError(e));
    }
  }
  async function loadAll() {
    try {
      const [d, s] = await Promise.all([
        gw.call<RecDevices>("polymind.meetings.record.devices"),
        gw.call<{ settings: RecSettings }>("polymind.meetings.record.settings"),
      ]);
      setDevices(d);
      setSettings(s.settings);
      if (!d.system.supported) {
        setWantSystem(false);
      }
      const saved = s.settings.sources;
      if (Array.isArray(saved) && saved.length > 0) {
        setWantMic(saved.includes("mic"));
        setWantSystem(saved.includes("system") && d.system.supported);
      }
      await Promise.all([refreshStatus(), refreshPermission()]);
      void gw
        .call<{ browserNote?: string | null }>("polymind.meetings.record.detect")
        .then((r) => setBrowserNote(r.browserNote ?? null))
        .catch(() => undefined);
    } catch (e) {
      setError(serverError(e));
    }
  }

  createEffect(
    () => (gw.connected() && advertised() ? gw.revision() : -1),
    (rev) => {
      if (rev >= 0) {
        void loadAll();
      }
    },
  );
  // Meters and the timer need a fast poll while recording; an idle panel only checks now and then.
  createEffect(
    () => (gw.connected() && advertised() ? (state() === "idle" ? 4000 : 500) : 0),
    (ms) => {
      if (!ms) {
        return undefined;
      }
      const t = setInterval(() => void refreshStatus(), ms);
      return () => clearInterval(t);
    },
  );

  async function reloadMeeting() {
    try {
      const r = await gw.call<{ meeting: Meeting }>("polymind.meetings.get", { id: props.meeting.id });
      props.onChange(r.meeting);
    } catch {
      // the page reloads on its own timer
    }
  }

  gw.onEvent((event, payload) => {
    if (event !== "polymind.meetings.event") {
      return;
    }
    const kind = payload.kind;
    if (kind === "segment" && payload.meetingId === props.meeting.id) {
      const r = applySegmentEvent(props.meeting.segments, {
        index: Number(payload.index),
        segment: payload.segment as Meeting["segments"][number],
        segmentCount: Number(payload.segmentCount),
      });
      if (r.reload) {
        void reloadMeeting();
      } else {
        props.onChange({ ...props.meeting, segments: r.segments, status: "recording" });
      }
    } else if (kind === "state") {
      void refreshStatus();
      if (payload.meetingId === props.meeting.id) {
        // A new state replaces an error of the step before it (a stop that "failed" while the recording was finishing).
        setError(null);
        setSummarizing(payload.state === "summarizing");
        if (payload.state === "stopped" || payload.state === "done" || payload.state === "recording") {
          void reloadMeeting();
        }
        if (payload.state === "stopped" || payload.state === "done") {
          props.onListChange?.();
        }
        if (payload.state === "done") {
          showToast({ message: payload.summary === true ? pmr("toast.summary") : pmr("toast.done"), severity: "success" });
        }
      }
    } else if (kind === "settings") {
      // Saved in some window. The source switches above are this recording's choice and stay as they are.
      void gw
        .call<{ settings: RecSettings }>("polymind.meetings.record.settings")
        .then((r) => setSettings(r.settings))
        .catch(() => undefined);
    } else if (kind === "warning" && payload.meetingId === props.meeting.id) {
      showToast({ message: pmr("toast.warning", { message: serverText(String(payload.message ?? "")) }), severity: "warning" });
    }
  });

  // Plain flags: a double click lands twice in one tick, before a signal read would see the first click.
  let startInFlight = false;
  async function doStart() {
    if (startInFlight) {
      return;
    }
    startInFlight = true;
    setError(null);
    setStarting(true);
    try {
      const sources = [wantMic() ? "mic" : "", wantSystem() && systemOk() ? "system" : ""].filter(Boolean);
      const s = settings();
      const r = await gw.call<{ meeting: Meeting; problems?: Array<{ message: string }> }>(START, {
        meetingId: props.meeting.id,
        sources,
        language: s?.language || undefined,
        summaryLanguage: lang(),
      });
      props.onChange(r.meeting);
      props.onListChange?.();
      // The sources picked here are the next recording's default.
      if (sources.length > 0 && JSON.stringify(sources) !== JSON.stringify(s?.sources ?? [])) {
        void saveSettings({ sources }, true);
      }
      showToast({ message: pmr("toast.started"), severity: "success" });
      await refreshStatus();
    } catch (e) {
      const code = serverCode(e);
      const message = errorMessage(e);
      if (code === "CONSENT_REQUIRED" || message.includes("recording notice")) {
        setConsentOpen(true);
      } else {
        setError(serverText(message));
        if (code === "PERMISSION" || /permission|blocked|System Settings/i.test(message)) {
          setPermOpen(true);
          void refreshPermission();
        }
      }
    } finally {
      startInFlight = false;
      setStarting(false);
    }
  }

  async function startClicked() {
    if (!wantMic() && !(wantSystem() && systemOk())) {
      setError(pmr("src.none"));
      return;
    }
    if (status()?.consent === false) {
      setConsentOpen(true);
      return;
    }
    await doStart();
  }

  let consentInFlight = false;
  async function confirmConsent() {
    // A double click on the confirm button must not send two notices and two starts.
    if (consentInFlight || startInFlight) {
      return;
    }
    consentInFlight = true;
    setStarting(true);
    try {
      await gw.call("polymind.meetings.record.consent", { confirm: true });
      setConsentOpen(false);
      await refreshStatus();
    } catch (e) {
      consentInFlight = false;
      setStarting(false);
      // The error shows in the panel, which the open dialog would hide.
      setConsentOpen(false);
      setError(serverError(e));
      return;
    }
    consentInFlight = false;
    setStarting(false);
    await doStart();
  }

  // One pause/resume/stop at a time: a second click on Stop while the first runs would only report "already finishing".
  const [controlling, setControlling] = createSignal(false);
  let controlInFlight = false;
  async function control(method: "pause" | "resume" | "stop") {
    if (controlInFlight) {
      return;
    }
    controlInFlight = true;
    setError(null);
    setControlling(true);
    try {
      await gw.call(`polymind.meetings.record.${method}`);
      await refreshStatus();
      if (method === "stop") {
        void reloadMeeting();
      }
    } catch (e) {
      // Stopped from the banner or another tab a moment earlier: the recording is ending, which is what was asked.
      if (method === "stop" && stopAlreadyDone(e)) {
        await refreshStatus();
      } else {
        setError(serverError(e));
      }
    } finally {
      controlInFlight = false;
      setControlling(false);
    }
  }

  async function ask(source: "mic" | "system") {
    try {
      setPerm(await gw.call<PermReport>("polymind.meetings.record.requestPermission", { source }));
    } catch (e) {
      setError(serverError(e));
    }
  }
  async function openSettings(target: "mic" | "system") {
    try {
      await gw.call("polymind.meetings.record.openSettings", { target });
    } catch (e) {
      setError(serverError(e));
    }
  }

  async function saveSettings(patch: Partial<RecSettings>, quiet = false) {
    try {
      const r = await gw.call<{ settings: RecSettings }>("polymind.meetings.record.setSettings", patch);
      setSettings(r.settings);
      void gw
        .call<{ browserNote?: string | null }>("polymind.meetings.record.detect")
        .then((d) => setBrowserNote(d.browserNote ?? null))
        .catch(() => undefined);
    } catch (e) {
      if (!quiet) {
        showToast({ message: pmr("toast.failed", { message: serverError(e) }), severity: "error" });
      }
    }
  }

  const modelLine = createMemo(() => {
    const st = status();
    const model = st?.model;
    if (st?.scripted) {
      return pmr("model.demo");
    }
    if (!model) {
      return null;
    }
    const info = devices()?.stt.models.find((m) => m.ref === model);
    return info?.local ? pmr("model.local", { model: info.name }) : pmr("model.cloud", { model: info?.name ?? model });
  });
  const noModel = createMemo(() => {
    const d = devices();
    return !!d && !d.fake && d.stt.models.length === 0;
  });
  const pendingLine = () => {
    const n = status()?.pending ?? 0;
    return n <= 0 ? null : n === 1 ? pmr("pending.one") : pmr("pending", { n });
  };
  const stageText = () => {
    const key = stageKey(status()?.stage);
    return pmr(`stage.${key}`, { n: status()?.pending ?? 0 });
  };

  let liveBox: HTMLDivElement | undefined;
  createEffect(
    () => props.meeting.segments.length,
    () => {
      if (liveBox) {
        liveBox.scrollTop = liveBox.scrollHeight;
      }
    },
  );

  return (
    <Show when={advertised()}>
      <div class="recpanel" data-state={state()}>
        <Show when={active()}>
          <div class="recbanner" data-kind={state()}>
            <span class="recbanner__dot" aria-hidden="true" />
            <span class="recbanner__text" role="status" aria-live="polite">
              {state() === "recording"
                ? pmr("banner.recording")
                : state() === "paused"
                  ? pmr("banner.paused")
                  : pmr("banner.finalizing", { stage: stageText() })}
            </span>
            <Show when={state() !== "finalizing"}>
              <span class="recbanner__time">{pmr("timer", { time: clock(status()?.elapsedMs ?? 0) })}</span>
            </Show>
          </div>
        </Show>

        <Show when={summarizing() && !active()}>
          <p class="studio-note" role="status">
            {pmr("summarizing")}
          </p>
        </Show>

        <div class="recpanel__head">
          <div>
            <strong class="recpanel__title">{pmr("title")}</strong>
            <p class="studio-note recpanel__hint">{pmr("hint")}</p>
          </div>
        </div>

        <Show when={devices()?.fake}>
          <p class="studio-note">{pmr("src.demo")}</p>
        </Show>

        <Show when={elsewhere()}>
          <p class="studio-note" role="status">
            {pmr("other", { title: status()?.title ?? "" })}
          </p>
        </Show>

        <Show when={!active()}>
          <div class="recsources">
            <label class="recsource">
              <input type="checkbox" checked={wantMic()} onChange={(e) => setWantMic(e.currentTarget.checked)} disabled={starting() || elsewhere()} />
              <span class="recsource__text">
                <span class="recsource__title">
                  <Icon name="mic" /> {pmr("src.mic")}
                </span>
                <Show when={devices()?.mics[0]}>
                  <span class="studio-note">{devices()?.mics.find((m) => m.isDefault)?.name ?? devices()?.mics[0]?.name}</span>
                </Show>
              </span>
            </label>
            <label class="recsource">
              <input type="checkbox" checked={wantSystem() && systemOk()} onChange={(e) => setWantSystem(e.currentTarget.checked)} disabled={!systemOk() || starting() || elsewhere()} />
              <span class="recsource__text">
                <span class="recsource__title">
                  <Icon name="monitor" /> {pmr("src.system")}
                </span>
                <span class="studio-note">{pmr("src.systemHint")}</span>
              </span>
            </label>
          </div>
          <Show when={devices() && !systemOk()}>
            <p class="studio-note" role="note">
              {pmr("src.unsupported", { reason: sentence(serverText(devices()?.system.reason)) || pmr("src.systemUnknown") })}
            </p>
          </Show>
        </Show>

        <div class="recmeters">
          <Show when={active() ? status()?.sources?.includes("mic") !== false : wantMic()}>
            <Meter label={pmr("meter.you")} level={active() ? status()?.levels?.mic : null} off={state() !== "recording"} />
          </Show>
          <Show when={active() ? status()?.sources?.includes("system") === true : wantSystem() && systemOk()}>
            <Meter label={pmr("meter.others")} level={active() ? status()?.levels?.system : null} off={state() !== "recording"} />
          </Show>
        </div>

        <div class="recbar">
          <Show
            when={active()}
            fallback={
              <button
                type="button"
                class="btn primary"
                disabled={starting() || elsewhere() || props.blocked}
                onClick={() => void startClicked()}
              >
                <Icon name="radio" />
                {starting() ? pmr("btn.starting") : pmr("btn.start")}
              </button>
            }
          >
            <Show when={state() === "recording"}>
              <button type="button" class="btn" disabled={controlling()} onClick={() => void control("pause")}>
                <Icon name="pause" />
                {pmr("btn.pause")}
              </button>
            </Show>
            <Show when={state() === "paused"}>
              <button type="button" class="btn" disabled={controlling()} onClick={() => void control("resume")}>
                <Icon name="play" />
                {pmr("btn.resume")}
              </button>
            </Show>
            <Show when={state() !== "finalizing"}>
              <button type="button" class="btn danger" disabled={controlling()} onClick={() => void control("stop")}>
                <Icon name="square" />
                {pmr("btn.stop")}
              </button>
            </Show>
          </Show>
          <Show when={active() && pendingLine()}>
            <span class="studio-note recbar__pending" role="status">
              {pendingLine()}
            </span>
          </Show>
          <button type="button" class="btn btn--sm btn--ghost recbar__perm" onClick={() => {
              setPermOpen(!permOpen());
            }} aria-expanded={permOpen() ? "true" : "false"}>
            <Icon name={problems().length > 0 ? "shieldAlert" : "shield"} />
            {pmr("perm.title")}
          </button>
        </div>

        <Show when={active() && modelLine()}>
          <p class="studio-note">{modelLine()}</p>
        </Show>
        <Show when={active() && (status()?.failed ?? 0) > 0}>
          <p class="studio-note recpanel__warn">{pmr("failed", { n: status()?.failed ?? 0, message: serverText(status()?.lastError) })}</p>
        </Show>
        <Show when={!active() && noModel()}>
          <p class="studio-note">{pmr("model.none")}</p>
        </Show>
        <Show when={active() ? (status()?.problems ?? []) : []}>
          {(list) => (
            <For each={list()}>
              {(p) => <p class="studio-note recpanel__warn">{serverText(p.message)}</p>}
            </For>
          )}
        </Show>
        <ErrorNote message={error() ? pmr("toast.failed", { message: error() ?? "" }) : null} />

        <Show when={permOpen() || problems().length > 0}>
          <div class="recperm" role="group" aria-label={pmr("perm.title")}>
            <div class="recperm__rows">
              <div class="recperm__row">
                <span>{pmr("perm.mic")}</span>
                <Badge kind={perm()?.mic.state === "granted" ? "ok" : perm()?.mic.state === "denied" ? "warn" : "muted"}>{pmr(`perm.${perm()?.mic.state ?? "undetermined"}`)}</Badge>
                <Show when={perm()?.mic.state === "denied" || perm()?.mic.state === "undetermined"}>
                  <button type="button" class="btn btn--sm" onClick={() => void ask("mic")}>
                    {pmr("perm.ask")}
                  </button>
                </Show>
                <Show when={isMac() || isWin()}>
                  <button type="button" class="btn btn--sm btn--ghost" onClick={() => void openSettings("mic")}>
                    {pmr("perm.openMic")}
                  </button>
                </Show>
              </div>
              <div class="recperm__row">
                <span>{pmr("perm.system")}</span>
                <Badge kind={perm()?.system.state === "granted" ? "ok" : perm()?.system.state === "denied" ? "warn" : "muted"}>{pmr(`perm.${perm()?.system.state ?? "undetermined"}`)}</Badge>
                <Show when={isMac() && (perm()?.system.state === "denied" || perm()?.system.state === "undetermined")}>
                  <button type="button" class="btn btn--sm" onClick={() => void ask("system")}>
                    {pmr("perm.ask")}
                  </button>
                </Show>
                <Show when={isMac()}>
                  <button type="button" class="btn btn--sm btn--ghost" onClick={() => void openSettings("system")}>
                    {pmr("perm.openSystem")}
                  </button>
                </Show>
              </div>
            </div>
            <Show when={isMac()}>
              <p class="studio-note">{pmr("perm.macSteps")}</p>
            </Show>
            <Show when={isWin()}>
              <p class="studio-note">{pmr("perm.winSteps")}</p>
            </Show>
            <For each={problems()}>{(p) => <Show when={p.hint}><p class="studio-note recpanel__warn">{serverText(p.hint)}</p></Show>}</For>
            <div class="recperm__actions">
              <button type="button" class="btn btn--sm" onClick={() => void refreshPermission(true)}>
                <Icon name="repeat" />
                {pmr("perm.check")}
              </button>
            </div>
          </div>
        </Show>

        <Show when={active()}>
          <div class="reclive" aria-label={pmr("live.title")}>
            <div class="reclive__head">{pmr("live.title")}</div>
            <div class="reclive__box" ref={liveBox} role="log" aria-live="polite">
              <Show when={props.meeting.segments.length > 0} fallback={<p class="studio-note">{pmr("live.empty")}</p>}>
                <For each={props.meeting.segments} keyed={(s) => s.seq}>
                  {(s) => (
                    <div class="reclive__line">
                      <span class="reclive__time">{s().startMs == null ? "" : clock(s().startMs ?? 0)}</span>
                      <span class="reclive__who" data-who={speakerKey(s().speaker) === "you" ? "you" : "others"}>
                        {speakerKey(s().speaker) === "you" ? pmr("live.you") : speakerKey(s().speaker) === "others" ? pmr("live.others") : (s().speaker ?? "")}
                      </span>
                      <span class="reclive__text">{s().text}</span>
                    </div>
                  )}
                </For>
              </Show>
            </div>
          </div>
        </Show>

        <details class="recsettings">
          <summary>{pmr("settings.title")}</summary>
          <Show when={settings()} fallback={<p class="studio-note">{pmr("loading")}</p>}>
            {(s) => (
              <div class="recsettings__body">
                <label class="recsource">
                  <input type="checkbox" checked={s().detectProcesses} onChange={(e) => void saveSettings({ detectProcesses: e.currentTarget.checked })} />
                  <span class="recsource__text">
                    <span class="recsource__title">{pmr("settings.detectProcesses")}</span>
                    <span class="studio-note">{pmr("settings.detectProcessesHint")}</span>
                  </span>
                </label>
                <label class="recsource">
                  <input
                    type="checkbox"
                    checked={s().detectBrowsers}
                    disabled={!isMac()}
                    onChange={(e) => void saveSettings({ detectBrowsers: e.currentTarget.checked })}
                  />
                  <span class="recsource__text">
                    <span class="recsource__title">{pmr("settings.detectBrowsers")}</span>
                    <span class="studio-note">{isMac() ? pmr("settings.detectBrowsersHint") : pmr("settings.detectBrowsersOff")}</span>
                    <Show when={s().detectBrowsers && browserNote()}>
                      <span class="studio-note recpanel__warn">{pmr("detect.browserNote", { note: serverText(browserNote()) })}</span>
                    </Show>
                  </span>
                </label>
                <label class="recsource">
                  <input type="checkbox" checked={s().autoSummarize} onChange={(e) => void saveSettings({ autoSummarize: e.currentTarget.checked })} />
                  <span class="recsource__text">
                    <span class="recsource__title">{pmr("settings.autoSummarize")}</span>
                  </span>
                </label>
                <div class="meetings-toolbar">
                  <label class="meetings-inline">
                    <span>{pmr("settings.model")}</span>
                    <select class="settings-select settings-input" value={s().sttModel} onChange={(e) => void saveSettings({ sttModel: e.currentTarget.value })}>
                      <option value="">{pmr("settings.modelAuto")}</option>
                      <For each={devices()?.stt.models ?? []}>{(m) => <option value={m.ref}>{m.name}</option>}</For>
                    </select>
                  </label>
                  <label class="meetings-inline">
                    <span>{pmr("settings.language")}</span>
                    <select class="settings-select settings-input" value={s().language} onChange={(e) => void saveSettings({ language: e.currentTarget.value })}>
                      <option value="">{pmr("settings.languageAuto")}</option>
                      <option value="en">English</option>
                      <option value="tr">Türkçe</option>
                      <option value="de">Deutsch</option>
                      <option value="fr">Français</option>
                      <option value="es">Español</option>
                    </select>
                  </label>
                  <label class="meetings-inline">
                    <span>{pmr("settings.finalModel")}</span>
                    <select class="settings-select settings-input" value={s().finalModel} onChange={(e) => void saveSettings({ finalModel: e.currentTarget.value })}>
                      <option value="">{pmr("settings.finalNone")}</option>
                      <For each={devices()?.stt.models ?? []}>{(m) => <option value={m.ref}>{m.name}</option>}</For>
                    </select>
                  </label>
                </div>
              </div>
            )}
          </Show>
        </details>

        <Show when={consentOpen()}>
          <StudioDialog
            label={pmr("consent.title")}
            onClose={() => setConsentOpen(false)}
            footer={
              <>
                <button type="button" class="btn" onClick={() => setConsentOpen(false)}>
                  {pmr("consent.cancel")}
                </button>
                <button type="button" class="btn primary" disabled={starting()} onClick={() => void confirmConsent()}>
                  {pmr("consent.confirm")}
                </button>
              </>
            }
          >
            <p>{pmr("consent.body")}</p>
          </StudioDialog>
        </Show>
      </div>
    </Show>
  );
}
