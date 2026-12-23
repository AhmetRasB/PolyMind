// POLYMIND: Settings > Talk. A real voice conversation: speak, the transcription model writes it down, the chat
// answers, the answer is read aloud by a speech model (or the browser's voice). Settings: models, language, voice,
// speed. The wake word is shown as unsupported with the reason (no toggle).
import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { MarkdownHtml } from "../../components/solid/markdown-html.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { SettingsSelect } from "../../components/solid/settings-select.tsx";
import {
  RetryAction,
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsPageHeader,
  SettingsRow,
  SettingsSection,
  SettingsToggleRow,
  SettingsUnavailable,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { registerRouteSubtitlesEnglish } from "../../i18n/locales/en-route-subtitles.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { getLocale, registerEnglishCatalog, t } from "../../lib/reactive/i18n.ts";
import { canInterrupt, isBusy, LANGUAGES, speechLang, turkishBadge, voiceQuality, wantsBetterVoice, type TalkMode, type TalkPhase } from "./logic.ts";
import {
  advertised,
  bestBrowserVoice,
  bindApp,
  bindVoices,
  browserVoices,
  clearTranscript,
  connected,
  connecting,
  holding,
  isActive,
  interrupt,
  level,
  loadError,
  loading,
  loadState,
  METHOD,
  methodsKnown,
  notice,
  phase,
  pushEnd,
  pushStart,
  saveSettings,
  setNotice,
  startConversation,
  state,
  stopConversation,
  stopForLostConnection,
  stopVoiceTest,
  testing,
  testVoice,
  turns,
  usesBrowserVoice,
  workingLanguage,
  type GuideStep,
  type ModelGroup,
  type ModelView,
  type WhisperLocal,
} from "./store.ts";
import { tt, type TalkStringKey } from "./strings.ts";
import "./talk.css";

const PHASE_LABEL: Record<TalkPhase, TalkStringKey> = {
  idle: "phaseIdle",
  listening: "phaseListening",
  transcribing: "phaseTranscribing",
  thinking: "phaseThinking",
  speaking: "phaseSpeaking",
  error: "phaseError",
};

const SILENCE_CHOICES = [600, 800, 1000, 1500, 2000, 3000];

function modelLabel(m: ModelView): string {
  const lang = workingLanguage();
  const tags = [m.local ? tt("local") : m.provider, m.free ? tt("free") : "", turkishBadge(m, lang) ? tt("recommendedTr") : "", m.unfitForLanguage ? tt("noLanguage") : ""].filter(Boolean).join(" · ");
  return `${m.displayName} (${tags})`;
}

/** One line under a model picker: why the active model is recommended for Turkish (only when the language is Turkish),
 *  or that it does not support the language spoken. */
function reasonFor(group: ModelGroup, chosen: string): string {
  const id = chosen || group.auto || "";
  const m = group.models.find((x) => x.id === id);
  const badge = m ? turkishBadge(m, workingLanguage()) : null;
  if (badge) {
    return `${tt("recommendedTr")}: ${trReason(badge.reason)}`;
  }
  return m?.unfitForLanguage ? tt("noLanguageDesc") : "";
}

const TR_REASONS: Record<string, string> = {
  "whisper-large-v3 / turbo runs on this computer and knows Turkish well": "whisper-large-v3 / turbo bu bilgisayarda çalışır ve Türkçeyi iyi bilir",
  "Works with a Google AI Studio key, very good Turkish": "Google AI Studio anahtarıyla çalışır, çok iyi Türkçe",
  "Whisper large v3 handles Turkish well": "Whisper large v3 Türkçeyi iyi çözer",
  "Works with a Google AI Studio key, natural Turkish voices (language is detected from the text)": "Google AI Studio anahtarıyla çalışır, doğal Türkçe sesler (dil metinden anlaşılır)",
};

function trReason(en: string): string {
  return getLocale() === "tr" ? (TR_REASONS[en] ?? en) : en;
}

export function TalkPage() {
  registerEnglishCatalog(registerRouteSubtitlesEnglish);
  const app = useApplication();
  bindApp(app);
  // The microphone only runs while this page is open: leaving it ends the conversation.
  onCleanup(() => {
    stopConversation();
    stopVoiceTest();
  });
  onSettled(() => {
    bindVoices();
    // A held push-to-talk key never sends its keyup once the window loses focus: release it then.
    const release = () => {
      if (holding()) {
        pushEnd();
      }
    };
    window.addEventListener("blur", release);
    // Settings changed in another window arrive as an event (store.ts). Models and keys have none here: read again when
    // this window is back in front.
    const onVisible = () => {
      if (document.visibilityState === "visible" && advertised(METHOD.state) && connected()) {
        void loadState(false);
      }
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      window.removeEventListener("blur", release);
      document.removeEventListener("visibilitychange", onVisible);
    };
  });
  createEffect(
    () => advertised(METHOD.state) && connected(),
    (ok) => {
      if (ok) {
        void loadState(false);
      }
    },
  );
  createEffect(
    () => connected(),
    (ok) => {
      if (!ok) {
        stopForLostConnection();
      }
    },
  );
  // Esc ends the conversation (or a voice test) from anywhere on the page; otherwise it is left to the shell.
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || e.defaultPrevented) {
      return;
    }
    if (isActive()) {
      e.preventDefault();
      e.stopPropagation();
      stopConversation();
    } else if (testing()) {
      e.preventDefault();
      e.stopPropagation();
      stopVoiceTest();
    }
  };
  return (
    <div class="pm-talk-page" onKeyDown={onKeyDown}>
      <SettingsPageHeader title={t("tabs.talk")} subtitle={t("subtitles.talk")} />
      <SettingsWorkspace>
        <Show when={advertised(METHOD.state) || !methodsKnown()} fallback={<SettingsUnavailable message={connected() ? tt("unavailable") : tt("reconnecting")} />}>
          <div class="pm-talk-stack">
            <p class="pm-talk-hint">{tt("intro")}</p>
            <Show when={notice()}>
              {(n) => (
                <InlineAlert tone={n().tone} onDismiss={() => setNotice(null)} dismissLabel={tt("close")}>
                  {n().text}
                </InlineAlert>
              )}
            </Show>
            <Show when={loadError()}>
              {(e) => (
                <InlineAlert tone="danger" action={<RetryAction onRetry={() => void loadState(true)} label={tt("retry")} />}>
                  {e()}
                </InlineAlert>
              )}
            </Show>
            <Show
              when={state()}
              fallback={
                <Show when={connected() || connecting()} fallback={<SettingsEmpty message={tt("notConnected")} />}>
                  {/* A failed first load shows only its error with Retry above, not a skeleton that never fills. */}
                  <Show when={!loadError()}>
                    <SettingsLoadingSkeleton rows={4} />
                  </Show>
                </Show>
              }
            >
              <Show when={state()?.available !== false} fallback={<SettingsUnavailable message={state()?.reason ?? tt("unavailable")} />}>
                <ConversationSection />
                <ModelsSection />
                <LocalWhisperCard />
                <VoiceSection />
                <WakeSection />
              </Show>
            </Show>
          </div>
        </Show>
      </SettingsWorkspace>
    </div>
  );
}

function ConversationSection() {
  const mode = (): TalkMode => state()?.settings.mode ?? "continuous";
  const noStt = () => (state()?.stt.models.length ?? 0) === 0;
  const active = () => isBusy(phase());
  let log: HTMLDivElement | undefined;
  // Follow new turns and the streaming answer, unless the user scrolled up to read an earlier one.
  let stick = true;
  createEffect(
    () => turns(),
    () => {
      if (log && stick) {
        log.scrollTop = log.scrollHeight;
      }
    },
  );
  const onSpace = (e: KeyboardEvent, down: boolean) => {
    if (e.code !== "Space" || mode() !== "push" || (e.target instanceof HTMLElement && /^(INPUT|SELECT|TEXTAREA|BUTTON)$/.test(e.target.tagName) && e.target.dataset.talkOrb !== "true")) {
      return;
    }
    e.preventDefault();
    if (e.repeat) {
      return;
    }
    if (down) {
      pushStart();
    } else {
      pushEnd();
    }
  };
  return (
    <SettingsSection title={tt("convTitle")} description={tt("convDesc")}>
      <div class="pm-talk-stage" style={{ "--pm-talk-level": String(level()) }}>
        <Show
          when={mode() === "push"}
          fallback={
            <button
              type="button"
              class="pm-talk-orb"
              data-active={active() ? "true" : "false"}
              data-talk-orb="true"
              disabled={noStt() || (!active() && !connected())}
              aria-pressed={active() ? "true" : "false"}
              aria-label={active() ? tt("stop") : tt("start")}
              title={active() ? tt("stop") : tt("start")}
              onClick={() => (active() ? stopConversation() : startConversation())}
            >
              <Icon name={active() ? "square" : "mic"} />
            </button>
          }
        >
          <button
            type="button"
            class="pm-talk-orb"
            data-active={holding() ? "true" : "false"}
            data-talk-orb="true"
            disabled={noStt() || !connected() || (active() && !holding())}
            aria-label={holding() ? tt("holdActive") : tt("hold")}
            title={tt("holdHint")}
            onPointerDown={(e) => {
              if (e.button !== 0) {
                return; // a right click opens the menu; it does not record
              }
              e.currentTarget.setPointerCapture(e.pointerId);
              pushStart();
            }}
            onContextMenu={(e) => e.preventDefault()}
            onPointerUp={() => pushEnd()}
            onPointerCancel={() => pushEnd()}
            onKeyDown={(e) => onSpace(e, true)}
            onKeyUp={(e) => onSpace(e, false)}
          >
            <Icon name="mic" />
          </button>
        </Show>
        <span class="pm-talk-phase" role="status" aria-live="polite">
          <span class="pm-talk-dot" data-phase={phase()} />
          {mode() === "push" && phase() === "idle" ? tt("hold") : tt(PHASE_LABEL[phase()])}
        </span>
        <Show when={phase() === "listening"}>
          <div class="pm-talk-meter" role="meter" aria-label={tt("micLevel")} aria-valuemin={0} aria-valuemax={1} aria-valuenow={Math.round(level() * 100) / 100}>
            <span />
          </div>
        </Show>
        <div class="pm-talk-controls">
          <button type="button" class="btn btn--sm" disabled={!canInterrupt(phase())} onClick={() => interrupt()}>
            <Icon name="x" /> {tt("interrupt")}
          </button>
          <Show when={turns().length > 0}>
            <button type="button" class="btn btn--sm" onClick={() => clearTranscript()}>
              {tt("clear")}
            </button>
          </Show>
          <Show when={active() && mode() === "push"}>
            <button type="button" class="btn btn--sm" onClick={() => stopConversation()}>
              {tt("stop")}
            </button>
          </Show>
        </div>
        <Show when={mode() === "push" && phase() === "idle"}>
          <p class="pm-talk-hint">{tt("holdHint")}</p>
        </Show>
        <Show when={active()}>
          <p class="pm-talk-hint">{tt("escHint")}</p>
        </Show>
        <Show when={noStt()}>
          <p class="pm-talk-hint">{tt("noStt")}</p>
        </Show>
      </div>
      <div
        class="pm-talk-log"
        aria-label={tt("transcript")}
        role="log"
        aria-live="polite"
        ref={(el) => (log = el)}
        onScroll={(e) => {
          const el = e.currentTarget;
          stick = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
        }}
      >
        <Show when={turns().length > 0} fallback={<SettingsEmpty message={tt("transcriptEmpty")} />}>
          <For each={turns()} keyed={(turn) => turn.id}>
            {(turn) => (
              <div class="pm-talk-turn" data-role={turn().role} data-pending={turn().pending ? "true" : "false"}>
                <span class="pm-talk-who">{turn().role === "user" ? tt("you") : tt("assistant")}</span>
                {turn().role === "user" ? (
                  <p class="pm-talk-text">{turn().text}</p>
                ) : (
                  <MarkdownHtml class="chat-text pm-talk-text pm-talk-md" markdown={turn().text} />
                )}
              </div>
            )}
          </For>
        </Show>
      </div>
    </SettingsSection>
  );
}

function LockedHint(props: { providers: { label: string; turkishRecommended?: boolean }[] }) {
  const app = useApplication();
  const turkish = () => {
    const hits = workingLanguage() === "tr" ? props.providers.filter((p) => p.turkishRecommended) : [];
    return hits.find((p) => /gemini/i.test(p.label)) ?? hits[0];
  };
  return (
    <Show when={props.providers.length > 0}>
      <SettingsRow
        title={tt("lockedHint", { providers: props.providers.map((p) => p.label).join(", ") })}
        description={turkish() ? tt("lockedTurkish", { provider: turkish()!.label }) : undefined}
        control={
          <button type="button" class="btn btn--sm" onClick={() => app.navigate("accounts")}>
            {tt("openAccounts")}
          </button>
        }
      />
    </Show>
  );
}

/** Automatic Turkish speech that ends up on the system voice says so. */
function browserNote(): string {
  const st = state();
  if (!st || st.settings.ttsModel !== "" || workingLanguage() !== "tr" || !usesBrowserVoice() || st.tts.models.length === 0) {
    return "";
  }
  return tt("autoBrowserTr");
}

function copyText(text: string) {
  if (!navigator.clipboard) {
    setNotice({ tone: "danger", text: tt("copyFailed") });
    return;
  }
  void navigator.clipboard.writeText(text).then(() => setNotice({ tone: "success", text: tt("copied") })).catch(() => setNotice({ tone: "danger", text: tt("copyFailed") }));
}

function stepTitle(step: GuideStep): string {
  return tt(step.id === "install" ? "stepTitleInstall" : step.id === "download" ? "stepTitleDownload" : "stepTitleStart");
}

function stepNote(step: GuideStep, w: WhisperLocal): string {
  if (step.id === "download") {
    return tt("stepDownload", { mb: w.pick.model.sizeMb });
  }
  if (step.id === "start") {
    return tt("stepStart");
  }
  return tt(w.os === "macos" ? "stepInstallMac" : w.os === "windows" ? "stepInstallWin" : "stepInstallLinux");
}

function whisperReason(w: WhisperLocal): string {
  const id = w.pick.model.id;
  const gb = Math.round(w.ramMb / 1024);
  return tt(id.startsWith("large") ? "whisperReasonLarge" : id.startsWith("medium") ? "whisperReasonMedium" : "whisperReasonSmall", { gb });
}

function whisperNote(w: WhisperLocal): string {
  const id = w.pick.model.id;
  return tt(id.startsWith("large") ? "whisperNoteLarge" : id.startsWith("medium") ? "whisperNoteMedium" : "whisperNoteSmall");
}

function GuideList(props: { steps: GuideStep[]; whisper: WhisperLocal }) {
  return (
    <ol class="pm-talk-guide">
      <For each={props.steps}>
        {(step) => (
          <li>
            <strong>{stepTitle(step)}</strong>
            <span class="pm-talk-hint">{stepNote(step, props.whisper)}</span>
            <Show when={step.command}>
              <span class="pm-talk-cmd">
                <code>{step.command}</code>
                <button type="button" class="btn btn--sm" onClick={() => copyText(step.command!)}>
                  {tt("copy")}
                </button>
              </span>
            </Show>
          </li>
        )}
      </For>
    </ol>
  );
}

/** Local speech recognition that really knows Turkish: a guided, copy-and-run install (nothing is run for the user). */
function LocalWhisperCard() {
  const w = () => state()?.local?.whisper;
  return (
    <Show when={w()}>
      {(whisper) => (
        <SettingsSection
          title={tt("whisperTitle")}
          description={whisper().running ? tt("whisperRunning", { url: whisper().url }) : tt("whisperDesc")}
          actions={
            <button type="button" class="btn btn--sm" disabled={loading()} onClick={() => void loadState(true)}>
              {tt("checkAgain")}
            </button>
          }
        >
          <Show when={!whisper().running}>
            <SettingsRow
              title={tt("whisperPick", { model: whisper().pick.model.id, mb: whisper().pick.model.sizeMb })}
              description={`${whisperReason(whisper())} ${whisperNote(whisper())}`}
              control={<span class="pm-talk-hint">{tt("whisperNoRun")}</span>}
            />
            <div class="pm-talk-guide-wrap">
              <GuideList steps={whisper().guide} whisper={whisper()} />
              <p class="pm-talk-hint">{tt("whisperLicence")}</p>
            </div>
          </Show>
        </SettingsSection>
      )}
    </Show>
  );
}

function ModelsSection() {
  const st = () => state()!;
  const sttOptions = createMemo(() => {
    const g = st().stt;
    const auto = g.models.find((m) => m.id === g.auto);
    return g.models.length === 0
      ? [{ value: "", label: tt("noModels"), disabled: true }]
      : [{ value: "", label: auto ? tt("automaticNow", { name: auto.displayName }) : tt("automatic") }, ...g.models.map((m) => ({ value: m.id, label: modelLabel(m) }))];
  });
  const ttsOptions = createMemo(() => {
    const g = st().tts;
    const auto = g.models.find((m) => m.id === g.auto);
    const browserAuto = st().settings.ttsModel === "" && usesBrowserVoice();
    return [
      { value: "", label: browserAuto ? tt("automaticNow", { name: tt("browserVoice") }) : auto ? tt("automaticNow", { name: auto.displayName }) : tt("automatic") },
      ...g.models.map((m) => ({ value: m.id, label: modelLabel(m) })),
      { value: "browser", label: tt("browserVoice") },
    ];
  });
  return (
    <SettingsSection
      title={tt("modelsTitle")}
      description={tt("modelsDesc")}
      actions={
        <button type="button" class="btn btn--sm" disabled={loading()} onClick={() => void loadState(true)}>
          {tt("refresh")}
        </button>
      }
    >
      <SettingsRow
        title={tt("sttLabel")}
        description={[tt("sttDesc"), reasonFor(st().stt, st().settings.sttModel)].filter(Boolean).join(" ")}
        control={
          <SettingsSelect
            aria-label={tt("sttLabel")}
            value={st().settings.sttModel}
            options={sttOptions()}
            onChange={(e) => void saveSettings({ sttModel: e.currentTarget.value })}
          />
        }
      />
      <LockedHint providers={st().stt.locked} />
      <SettingsRow
        title={tt("ttsLabel")}
        description={[tt("ttsDesc"), reasonFor(st().tts, st().settings.ttsModel), browserNote()].filter(Boolean).join(" ")}
        control={
          <SettingsSelect
            aria-label={tt("ttsLabel")}
            value={st().settings.ttsModel}
            options={ttsOptions()}
            onChange={(e) => void saveSettings({ ttsModel: e.currentTarget.value, voice: "" })}
          />
        }
      />
      <LockedHint providers={st().tts.locked} />
    </SettingsSection>
  );
}

function VoiceSection() {
  const st = () => state()!;
  const usingBrowser = () => usesBrowserVoice();
  const activeModel = () => st().tts.models.find((m) => m.id === (st().settings.ttsModel || st().tts.active));
  const bestVoice = () => bestBrowserVoice();
  const voiceOptions = createMemo(() => {
    if (usingBrowser()) {
      const lang = workingLanguage();
      const best = bestBrowserVoice(lang);
      const first = { value: "", label: best ? tt("voiceBest", { name: best.name }) : tt("voiceDefault") };
      const all = browserVoices();
      const matching = all.filter((v) => v.lang.toLowerCase().startsWith(lang));
      return [first, ...(matching.length > 0 ? matching : all).sort((a, b) => voiceQuality(b) - voiceQuality(a) || a.name.localeCompare(b.name)).map((v) => ({ value: v.name, label: `${v.name} (${v.lang})` }))];
    }
    const first = { value: "", label: tt("voiceDefault") };
    return [first, ...(activeModel()?.voices ?? []).map((v) => ({ value: v, label: v }))];
  });
  // The value shown next to the slider follows the drag; the setting is saved when it is released.
  const [dragSpeed, setDragSpeed] = createSignal<number | null>(null);
  const shownSpeed = () => dragSpeed() ?? st().settings.speed;
  const languageOptions = () => LANGUAGES.map((l) => ({ value: l.code, label: getLocale() === "tr" ? l.tr : l.en }));
  return (
    <SettingsSection title={tt("voiceTitle")}>
      <SettingsRow
        title={tt("modeLabel")}
        description={tt("modeDesc")}
        control={
          <SettingsSelect
            aria-label={tt("modeLabel")}
            value={st().settings.mode}
            options={[
              { value: "continuous", label: tt("modeContinuous") },
              { value: "push", label: tt("modePush") },
            ]}
            disabled={isBusy(phase())}
            onChange={(e) => void saveSettings({ mode: e.currentTarget.value as TalkMode })}
          />
        }
      />
      <SettingsRow
        title={tt("language")}
        description={tt("languageDesc")}
        control={
          <SettingsSelect aria-label={tt("language")} value={st().settings.language} options={languageOptions()} onChange={(e) => void saveSettings({ language: e.currentTarget.value })} />
        }
      />
      <SettingsToggleRow title={tt("autoSpeak")} description={tt("autoSpeakDesc")} checked={st().settings.autoSpeak} onChange={(v) => void saveSettings({ autoSpeak: v })} />
      <SettingsRow
        title={tt("voice")}
        description={tt("voiceDesc")}
        control={
          <span class="pm-talk-range">
            <SettingsSelect aria-label={tt("voice")} value={st().settings.voice} options={voiceOptions()} onChange={(e) => void saveSettings({ voice: e.currentTarget.value })} />
            <button
              type="button"
              class="btn btn--sm"
              aria-pressed={testing() ? "true" : "false"}
              disabled={!testing() && isBusy(phase())}
              onClick={() => void testVoice()}
            >
              <Icon name={testing() ? "square" : "volume2"} /> {testing() ? tt("stopTest") : tt("testVoice")}
            </button>
          </span>
        }
      />
      <Show when={usingBrowser()}>
        <SettingsRow
          title={tt("voiceInUse")}
          description={workingLanguage() === "tr" && wantsBetterVoice(bestVoice()) ? tt("betterVoiceHint") : undefined}
          control={<span class="pm-talk-hint">{bestVoice() ? `${bestVoice()!.name} (${bestVoice()!.lang})` : tt("voiceNone")}</span>}
        />
      </Show>
      <Show when={!usingBrowser() && activeModel()?.provider === "gemini"}>
        <SettingsRow
          title={tt("style")}
          description={tt("styleDesc")}
          control={
            <input
              type="text"
              class="pm-talk-style"
              maxlength={200}
              aria-label={tt("style")}
              placeholder={tt("stylePlaceholder")}
              value={st().settings.speechStyle ?? ""}
              onChange={(e) => void saveSettings({ speechStyle: e.currentTarget.value })}
            />
          }
        />
      </Show>
      <SettingsRow
        title={tt("speed")}
        description={tt("speedDesc")}
        control={
          <span class="pm-talk-range">
            <input
              type="range"
              min="0.5"
              max="2"
              step="0.05"
              aria-label={tt("speed")}
              value={String(st().settings.speed)}
              onInput={(e) => setDragSpeed(Number(e.currentTarget.value))}
              onChange={(e) => {
                const speed = Number(e.currentTarget.value);
                setDragSpeed(null);
                void saveSettings({ speed });
              }}
            />
            <span class="pm-talk-value">{`${new Intl.NumberFormat(getLocale() === "tr" ? "tr-TR" : "en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 }).format(shownSpeed())}x`}</span>
          </span>
        }
      />
      <SettingsRow
        title={tt("silence")}
        description={tt("silenceDesc")}
        control={
          <SettingsSelect
            aria-label={tt("silence")}
            value={String(st().settings.silenceMs)}
            options={SILENCE_CHOICES.map((ms) => ({ value: String(ms), label: tt("seconds", { n: (ms / 1000).toString() }) }))}
            onChange={(e) => void saveSettings({ silenceMs: Number(e.currentTarget.value) })}
          />
        }
      />
    </SettingsSection>
  );
}

function WakeSection() {
  return (
    <SettingsSection title={tt("wakeTitle")}>
      <SettingsRow title={tt("wakeLabel")} description={tt("wakeReason")} control={<span class="pm-talk-hint">{tt("wakeUnsupported")}</span>} />
    </SettingsSection>
  );
}
