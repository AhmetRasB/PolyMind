// POLYMIND: Talk page state and the voice conversation loop. Module level on purpose: the transcript and the loaded
// settings survive leaving the page and come back when it is reopened. The conversation itself (microphone, speech)
// is stopped by the page when it closes.
//
//   listen (MediaRecorder) -> polymind.talk.transcribe -> chat.send (the chat session answers) -> talk.speak
//   (speech model) or the browser's SpeechSynthesis -> listen again (continuous) or stop (push to talk)
import { gatewayTransportErrorCode } from "@openclaw/gateway-client/browser";
import { createSignal } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { localizeErrorValue, localizeServerError, serverDetailCode } from "../common/server-errors.ts";
import { audioUploadLimit, helloMaxPayload } from "../common/frame-limit.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { gatewayRevision, trackGateway } from "../shell/gateway-revision.ts";
import { CaptureError, startCapture, type Capture } from "./capture.ts";
import {
  autoUsesBrowserVoice,
  base64ToBlob,
  blobToBase64,
  browserSpeechGuardMs,
  canInterrupt,
  effectiveLanguage,
  messageText,
  pickBrowserVoice,
  shortenedSpeech,
  speechLang,
  splitForSpeech,
  type BrowserVoice,
  type TalkMode,
  type TalkPhase,
  type Turn,
} from "./logic.ts";
import { tt, type TalkStringKey } from "./strings.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";

export const METHOD = {
  state: "polymind.talk.state",
  set: "polymind.talk.settings.set",
  transcribe: "polymind.talk.transcribe",
  speak: "talk.speak",
} as const;

export type TalkSettings = {
  language: string;
  voice: string;
  speed: number;
  sttModel: string;
  ttsModel: string;
  autoSpeak: boolean;
  mode: TalkMode;
  silenceMs: number;
  sessionKey: string;
  speechStyle: string;
};

export type ModelView = {
  id: string;
  provider: string;
  model: string;
  displayName: string;
  free: boolean;
  local: boolean;
  voices: string[];
  description?: string | null;
  languages?: string[] | null;
  turkish?: boolean;
  turkishReason?: string | null;
  unfitForLanguage?: boolean;
};

export type LockedView = { provider: string; label: string; signupUrl?: string | null; turkishRecommended?: boolean };

export type ModelGroup = { models: ModelView[]; auto: string | null; autoReason?: string | null; autoTier?: number | null; active: string | null; locked: LockedView[] };

export type GuideStep = { id: "install" | "download" | "start"; os?: string; title: string; command: string | null; note: string | null };

export type WhisperLocal = {
  running: boolean;
  url: string;
  os: string;
  ramMb: number;
  pick: { model: { id: string; file: string; url: string; sizeMb: number; note: string }; reason: string; alternatives: { id: string; sizeMb: number; note: string }[] };
  guide: GuideStep[];
  licence: string;
};

export type TalkState = {
  available: boolean;
  reason?: string;
  settings: TalkSettings;
  stt: ModelGroup;
  tts: ModelGroup;
  language?: string | null;
  local?: { whisper?: WhisperLocal; tts?: { note: string } };
  wake: { enabled: boolean; supported: boolean; reason: string };
};

type Notice = { tone: "success" | "danger" | "info"; text: string };

const [state, setState] = createSignal<TalkState | null>(null);
const [loadError, setLoadError] = createSignal<string | null>(null);
const [loading, setLoading] = createSignal(false);
const [phase, setPhase] = createSignal<TalkPhase>("idle");
const [turns, setTurns] = createSignal<Turn[]>([]);
const [level, setLevel] = createSignal(0);
const [notice, setNotice] = createSignal<Notice | null>(null);
const [holding, setHolding] = createSignal(false);
const [browserVoices, setBrowserVoices] = createSignal<BrowserVoice[]>([]);
const [testing, setTesting] = createSignal(false);

export { state, loadError, loading, phase, turns, level, notice, setNotice, holding, browserVoices, testing };

let appRef: ApplicationContext | undefined;
let voicesBound = false;

let eventsOf: ApplicationContext["gateway"] | undefined;

export function bindApp(app: ApplicationContext) {
  appRef = app;
  trackGateway(app);
  // The page binds on every visit: listen once per gateway.
  if (eventsOf !== app.gateway) {
    eventsOf = app.gateway;
    app.gateway.subscribeEvents((frame) => {
      // Voice settings saved in some window. Before the first read there is nothing on screen to refresh.
      if (frame.event === "talk.event" && (frame.payload as { type?: unknown } | null | undefined)?.type === "settings" && state()) {
        void loadState(false);
      }
    });
  }
}

/** Reads the system voices and follows later changes (the page calls it once it has settled: it writes a signal). */
export function bindVoices() {
  if (!voicesBound && typeof speechSynthesis !== "undefined") {
    voicesBound = true;
    const read = () => setBrowserVoices(speechSynthesis.getVoices().map((v) => ({ name: v.name, lang: v.lang, localService: v.localService, default: v.default })));
    read();
    speechSynthesis.addEventListener?.("voiceschanged", read);
  }
}

export function advertised(method: string): boolean {
  gatewayRevision();
  return appRef ? isGatewayMethodAdvertised(appRef.gateway.snapshot, method) === true : false;
}

/** Has the gateway said which methods it has? Before its `hello` a missing method means "not known yet", not
 *  "unavailable". */
export function methodsKnown(): boolean {
  gatewayRevision();
  return appRef ? isGatewayMethodAdvertised(appRef.gateway.snapshot, METHOD.state) !== null : false;
}

/** Reactive: is the gateway connected right now? */
export function connected(): boolean {
  gatewayRevision();
  return appRef?.gateway.snapshot.phase === "connected";
}

/** Reactive: is the gateway on its way to a connection (first start or a reconnect)? */
export function connecting(): boolean {
  gatewayRevision();
  const p = appRef?.gateway.snapshot.phase;
  return p === "connecting" || p === "starting" || p === "reconnecting";
}

function client() {
  const c = appRef?.gateway.snapshot.client;
  if (!c) {
    throw new Error(tt("notConnected"));
  }
  return c;
}

function call<T>(method: string, params: unknown = {}, signal?: AbortSignal): Promise<T> {
  return client().request<T>(method, params, signal ? { signal } : undefined);
}

/** Error text for the page: transport errors and known server texts in plain words, Turkish in a Turkish UI. */
export function errorText(e: unknown): string {
  if (gatewayTransportErrorCode(e)) {
    return localizeErrorValue(e);
  }
  const known = CODE_KEY[serverDetailCode(e) ?? ""];
  if (known) {
    return tt(known);
  }
  return localizeServerError(formatUiError(e) || String(e));
}

/** The server's voice refusals by their stable `details.code` (feat_talk.rs). */
const CODE_KEY: Record<string, TalkStringKey> = {
  MODEL_NOT_USABLE: "errModelNotUsable",
  NOTHING_TO_SAY: "errNothingToSay",
  NO_STT_MODEL: "noStt",
  NO_TTS_MODEL: "errNoTts",
  NO_TTS_MODEL_FOR_LANGUAGE: "errNoTtsLanguage",
  BROWSER_VOICE_SELECTED: "errBrowserVoice",
  MEDIA_UNAVAILABLE: "errMediaUnavailable",
  RECORDING_TOO_LONG: "errTooLong",
  NOT_AUDIO: "errNotAudio",
  BAD_AUDIO_DATA: "errBadAudio",
  REALTIME_NOT_SUPPORTED: "errRealtime",
  TOO_MANY_DICTATIONS: "errTooManyDictations",
  DICTATION_NOT_FOUND: "errDictationGone",
};

/** The transcription ran and heard no words: silence, not a failure. */
function heardNothing(e: unknown): boolean {
  const code = serverDetailCode(e) ?? "";
  const message = e instanceof Error ? e.message : "";
  return /^no_speech$/i.test(code) || /\bno speech was (?:found|heard)\b/i.test(message);
}

function say(tone: Notice["tone"], text: string) {
  setNotice({ tone, text });
}

function fail(e: unknown, key: "actionFailed" | "heardFailed" | "replyFailed" | "speechFailed" = "actionFailed") {
  say("danger", tt(key, { e: errorText(e) }));
}

// ------------------------------------------------------------------ state and settings

let inFlight: Promise<void> | null = null;
let again: { refresh: boolean } | null = null;

/** Reads the state. A request made while one is running is not dropped: one more read follows the running one
 *  (otherwise the answer of a read that started before a settings change would overwrite that change). */
export function loadState(refresh = false): Promise<void> {
  if (inFlight) {
    again = { refresh: refresh || (again?.refresh ?? false) };
    return inFlight;
  }
  setLoading(true);
  const once = async (r: boolean): Promise<void> => {
    try {
      setState(withPending(await call<TalkState>(METHOD.state, { refresh: r, uiLanguage: getLocale() })));
      setLoadError(null);
    } catch (e) {
      setLoadError(errorText(e));
    }
  };
  inFlight = (async () => {
    try {
      await once(refresh);
      while (again) {
        const next = again;
        again = null;
        await once(next.refresh);
      }
    } finally {
      inFlight = null;
      setLoading(false);
    }
  })();
  return inFlight;
}

/** Changes sent but not yet confirmed. A state read that lands meanwhile keeps showing them. */
const pendingPatches: Partial<TalkSettings>[] = [];
let saveChain: Promise<void> = Promise.resolve();

function withPending(st: TalkState): TalkState {
  return pendingPatches.length === 0 ? st : { ...st, settings: Object.assign({}, st.settings, ...pendingPatches) };
}

/** Saves one change. Changes go to the server one after the other: the server reads, patches and writes the whole
 *  settings object, so two changes sent at once (language, then voice) could lose the first. */
export function saveSettings(patch: Partial<TalkSettings>): Promise<void> {
  pendingPatches.push(patch);
  // The updater form reads the newest value: two changes made in the same tick must not overwrite each other.
  setState((before) => (before ? { ...before, settings: { ...before.settings, ...patch } } : before));
  const job = saveChain.then(async () => {
    try {
      await call<{ settings: TalkSettings }>(METHOD.set, { settings: patch });
    } catch (e) {
      fail(e);
    } finally {
      pendingPatches.splice(pendingPatches.indexOf(patch), 1);
    }
    await loadState(false);
  });
  saveChain = job.catch(() => undefined);
  return job;
}

export function settings(): TalkSettings | null {
  return state()?.settings ?? null;
}

// ------------------------------------------------------------------ conversation

type Run = {
  id: number;
  mode: TalkMode;
  capture?: Capture;
  turn?: AbortController;
  audio?: HTMLAudioElement;
  stopAudio?: () => void;
};

let run: Run | null = null;
let runCounter = 0;
let turnCounter = 0;

function addTurn(role: Turn["role"], text: string, pending = false): string {
  const id = `t${(turnCounter += 1)}`;
  setTurns((prev) => [...prev, { id, role, text, pending }]);
  return id;
}

function patchTurn(id: string, patch: Partial<Turn>) {
  setTurns((prev) => prev.map((t) => (t.id === id ? { ...t, ...patch } : t)));
}

function removeTurn(id: string) {
  setTurns((prev) => prev.filter((t) => t.id !== id));
}

export function clearTranscript() {
  setTurns([]);
}

export function isActive(): boolean {
  return run !== null;
}

function captureMessage(e: unknown): string {
  if (e instanceof CaptureError) {
    return e.code === "denied" ? tt("micDenied") : e.code === "missing" ? tt("micMissing") : e.code === "unsupported" ? tt("micUnsupported") : tt("micFailed", { e: e.message });
  }
  return errorText(e);
}

/** An interrupted request: the browser's AbortError, or the gateway client's own "request aborted" error. */
export const isAbort = (e: unknown) =>
  (e instanceof DOMException && e.name === "AbortError") || (e instanceof Error && (e.name === "AbortError" || /^gateway request aborted/i.test(e.message)));

/** Starts a conversation. Continuous: listens, answers and listens again. Push to talk: one turn, then idle. */
export function startConversation(mode?: TalkMode): void {
  const s = settings();
  if (!s || run) {
    return;
  }
  if (state()?.stt.models.length === 0) {
    say("danger", tt("noStt"));
    return;
  }
  setNotice(null);
  // The test sentence would be heard by the microphone and answered.
  stopVoiceTest();
  const me: Run = { id: (runCounter += 1), mode: mode ?? s.mode };
  run = me;
  void loop(me).finally(() => {
    if (run === me) {
      run = null;
      setPhase((p) => (p === "error" ? p : "idle"));
      setLevel(0);
      setHolding(false);
    }
  });
}

export function stopConversation(): void {
  const me = run;
  if (!me) {
    return;
  }
  run = null;
  me.capture?.cancel();
  me.turn?.abort();
  me.stopAudio?.();
  cancelBrowserSpeech();
  setPhase("idle");
  setLevel(0);
  setHolding(false);
}

/** The connection went away: nothing of a running conversation can reach the gateway any more. */
export function stopForLostConnection(): void {
  if (!run) {
    return;
  }
  stopConversation();
  say("danger", tt("connectionLost"));
}

/** Cuts the current answer (thinking or speaking) or transcription; a continuous conversation listens again. */
export function interrupt(): void {
  const me = run;
  if (!me || !canInterrupt(phase())) {
    return;
  }
  me.turn?.abort();
  me.stopAudio?.();
  cancelBrowserSpeech();
}

export function pushStart(): void {
  if (run) {
    return;
  }
  setHolding(true);
  startConversation("push");
}

export function pushEnd(): void {
  setHolding(false);
  const me = run;
  if (me && me.mode === "push" && phase() === "listening") {
    me.capture?.stop();
  }
}

async function loop(me: Run): Promise<void> {
  const alive = () => run === me;
  while (alive()) {
    const s = settings();
    if (!s) {
      return;
    }
    setPhase("listening");
    let heard: Awaited<Capture["result"]>;
    try {
      const capture = await startCapture({
        autoEnd: me.mode === "continuous",
        silenceMs: s.silenceMs,
        onLevel: setLevel,
      });
      if (!alive()) {
        capture.cancel();
        return;
      }
      me.capture = capture;
      if (me.mode === "push" && !holding()) {
        capture.stop(); // released before the microphone was ready
      }
      heard = await capture.result;
    } catch (e) {
      if (alive()) {
        say("danger", captureMessage(e));
        setPhase("error");
      }
      return;
    }
    me.capture = undefined;
    if (!alive() || heard.end === "cancelled") {
      return;
    }
    if (heard.end === "noSpeech") {
      say("info", tt("silenceStop"));
      return;
    }
    if (!heard.blob || !heard.heardSpeech || heard.blob.size < 300) {
      if (me.mode === "push") {
        say("info", tt("nothingHeard"));
        return;
      }
      continue;
    }
    const turn = new AbortController();
    me.turn = turn;
    try {
      const outcome = await answerTurn(me, heard.blob, heard.mime, turn.signal);
      if (outcome === "stop") {
        return;
      }
    } catch (e) {
      if (!(turn.signal.aborted || isAbort(e)) || !alive()) {
        if (alive()) {
          fail(e, "replyFailed");
          setPhase("error");
        }
        return;
      }
    }
    me.turn = undefined;
    if (!alive() || me.mode === "push") {
      return;
    }
  }
}

async function answerTurn(me: Run, blob: Blob, mime: string, signal: AbortSignal): Promise<"ok" | "stop"> {
  const s = settings();
  if (!s) {
    return "stop";
  }
  setPhase("transcribing");
  setLevel(0);
  // A frame above the gateway's limit closes the connection of the whole window: refuse the recording here.
  if (blob.size > audioUploadLimit(helloMaxPayload(appRef?.gateway.snapshot.hello))) {
    say("danger", tt("errTooLong"));
    setPhase("error");
    return "stop";
  }
  let heard: { text: string } | null = null;
  try {
    heard = await call<{ text: string }>(METHOD.transcribe, { audioBase64: await blobToBase64(blob), mimeType: mime, language: s.language === "auto" ? undefined : s.language, uiLanguage: getLocale() }, signal);
  } catch (e) {
    if (!(signal.aborted || isAbort(e)) && !heardNothing(e)) {
      fail(e, "heardFailed");
      setPhase("error");
      return "stop";
    }
    if (signal.aborted || isAbort(e)) {
      throw e;
    }
  }
  if (signal.aborted) {
    throw new DOMException("interrupted", "AbortError");
  }
  const text = (typeof heard?.text === "string" ? heard.text : "").trim();
  if (!text) {
    say("info", tt("nothingHeard"));
    return me.mode === "push" ? "stop" : "ok";
  }
  addTurn("user", text);
  setPhase("thinking");
  const answerId = addTurn("assistant", "", true);
  let reply = "";
  try {
    reply = await askChat(text, signal, (partial) => patchTurn(answerId, { text: partial }));
  } catch (e) {
    // Keep what streamed in before the failure; an answer that never started leaves no empty bubble.
    const partial = turns().find((t) => t.id === answerId)?.text ?? "";
    if (partial.trim()) {
      patchTurn(answerId, { pending: false });
    } else {
      removeTurn(answerId);
    }
    throw e;
  }
  patchTurn(answerId, { text: reply, pending: false });
  if (s.autoSpeak && reply.trim() && run === me) {
    setPhase("speaking");
    try {
      await speakText(me, reply, signal);
    } catch (e) {
      if (!isAbort(e)) {
        fail(e, "speechFailed");
      }
    }
  }
  return "ok";
}

async function askChat(text: string, signal: AbortSignal, onPartial: (text: string) => void): Promise<string> {
  const c = client();
  const sessionKey = settings()?.sessionKey || "main";
  const runId = crypto.randomUUID();
  let unsubscribe: () => void = () => undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let onAbort: () => void = () => undefined;
  const abortRun = () => void c.request("chat.abort", { sessionKey, runId }).catch(() => undefined);
  const done = new Promise<string>((resolve, reject) => {
    let latest = "";
    timer = setTimeout(() => {
      // Do not leave the answer running on the server when the page gave up on it.
      abortRun();
      reject(new Error(tt("replyTimeout")));
    }, 180_000);
    onAbort = () => {
      abortRun();
      reject(new DOMException("interrupted", "AbortError"));
    };
    if (signal.aborted) {
      onAbort();
      return;
    }
    signal.addEventListener("abort", onAbort, { once: true });
    unsubscribe = c.addEventListener((frame) => {
      if (frame.event !== "chat") {
        return;
      }
      const p = frame.payload as { runId?: string; state?: string; message?: unknown; errorMessage?: string } | undefined;
      if (!p || p.runId !== runId) {
        return;
      }
      if (p.state === "delta") {
        latest = messageText(p.message) || latest;
        onPartial(latest);
      } else if (p.state === "final") {
        resolve(messageText(p.message) || latest);
      } else if (p.state === "aborted") {
        reject(new DOMException(p.errorMessage ?? "aborted", "AbortError"));
      } else if (p.state === "error") {
        reject(new Error(p.errorMessage || tt("replyError")));
      }
    });
  });
  // When chat.send itself fails `done` is never awaited: keep its later rejection from going unhandled.
  done.catch(() => undefined);
  try {
    await c.request("chat.send", { sessionKey, message: text, idempotencyKey: runId });
    return await done;
  } finally {
    clearTimeout(timer);
    // An interrupt after the answer arrived (while it is spoken) must not abort the finished run again.
    signal.removeEventListener("abort", onAbort);
    unsubscribe();
  }
}

// ------------------------------------------------------------------ speaking

function cancelBrowserSpeech() {
  if (typeof speechSynthesis !== "undefined") {
    speechSynthesis.cancel();
  }
}

export function usesBrowserVoice(): boolean {
  const s = settings();
  const st = state();
  if (!s || !st) {
    return true;
  }
  if (s.ttsModel === "browser") {
    return true;
  }
  if (s.ttsModel !== "") {
    return false;
  }
  const lang = workingLanguage();
  return autoUsesBrowserVoice({ modelCount: st.tts.models.length, auto: st.tts.auto, autoTier: st.tts.autoTier, lang, hasLanguageVoice: bestBrowserVoice(lang) !== undefined });
}

/** Two letter language the conversation is in (the chosen one, else the page language). */
export function workingLanguage(): string {
  return effectiveLanguage(settings()?.language ?? "auto", getLocale());
}

/** The system voice speech uses in the browser path: the user's pick, else the best voice of the language. */
export function bestBrowserVoice(lang: string = workingLanguage()): BrowserVoice | undefined {
  return pickBrowserVoice(browserVoices(), lang, settings()?.voice ?? "", speechLang(lang, getLocale()));
}

async function speakText(me: Run | null, text: string, signal: AbortSignal): Promise<void> {
  const pieces = splitForSpeech(text);
  if (pieces.length === 0) {
    return;
  }
  if (!usesBrowserVoice()) {
    const progress = { spoken: 0 };
    try {
      await speakWithModel(me, pieces, signal, progress);
      return;
    } catch (e) {
      if (isAbort(e) || signal.aborted) {
        throw e;
      }
      if (typeof speechSynthesis === "undefined") {
        throw e;
      }
      say("info", tt("fellBack"));
      // Only what was not heard yet: a model that fails half way must not make the browser repeat the start.
      await speakInBrowser(me, pieces.slice(progress.spoken), signal);
      return;
    }
  }
  await speakInBrowser(me, pieces, signal);
}

type SpeakReply = { audioBase64: string; mimeType?: string; fileExtension?: string; truncated?: boolean; spokenChars?: number; totalChars?: number };

async function speakWithModel(me: Run | null, pieces: string[], signal: AbortSignal, progress: { spoken: number }): Promise<void> {
  const synth = (piece: string) => call<SpeakReply>(METHOD.speak, { text: piece, uiLanguage: getLocale() }, signal);
  let next = pieces.length > 0 ? synth(pieces[0]!) : null;
  let toldShortened = false;
  for (let i = 0; i < pieces.length; i += 1) {
    const clip = await next!;
    const cut = shortenedSpeech(clip);
    if (cut && !toldShortened) {
      toldShortened = true;
      say("info", tt("speechShortened", cut));
    }
    next = i + 1 < pieces.length ? synth(pieces[i + 1]!) : null;
    next?.catch(() => undefined);
    if (signal.aborted) {
      throw new DOMException("interrupted", "AbortError");
    }
    await playClip(me, base64ToBlob(clip.audioBase64, clip.mimeType || "audio/mpeg"), signal);
    progress.spoken = i + 1;
  }
}

function playClip(me: Run | null, blob: Blob, signal: AbortSignal): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    const url = URL.createObjectURL(blob);
    const audio = new Audio(url);
    audio.playbackRate = settings()?.speed ?? 1;
    let settled = false;
    const finish = (error?: unknown) => {
      if (settled) {
        return; // play() rejects after an interrupting pause(): already handled
      }
      settled = true;
      signal.removeEventListener("abort", stop);
      audio.pause();
      URL.revokeObjectURL(url);
      if (me) {
        if (me.stopAudio === stop) {
          me.stopAudio = undefined;
        }
      } else if (testStop === stop) {
        testStop = undefined;
      }
      if (error) {
        reject(error);
      } else {
        resolve();
      }
    };
    const stop = () => finish();
    if (me) {
      me.stopAudio = stop;
    } else {
      testStop = stop;
    }
    signal.addEventListener("abort", stop, { once: true });
    audio.addEventListener("ended", stop, { once: true });
    audio.addEventListener("error", () => finish(new Error(tt("playFailed"))), { once: true });
    void audio.play().catch((e: unknown) => finish(e));
  });
}

function speakInBrowser(me: Run | null, pieces: readonly string[], signal: AbortSignal): Promise<void> {
  if (typeof speechSynthesis === "undefined") {
    return Promise.reject(new Error(tt("noSynthesis")));
  }
  const s = settings();
  return new Promise<void>((resolve) => {
    let i = 0;
    let finished = false;
    const done = () => {
      if (finished) {
        return;
      }
      finished = true;
      signal.removeEventListener("abort", stop);
      if (me) {
        if (me.stopAudio === stop) {
          me.stopAudio = undefined;
        }
      } else if (testStop === stop) {
        testStop = undefined;
      }
      resolve();
    };
    const stop = () => {
      cancelBrowserSpeech();
      done();
    };
    if (me) {
      me.stopAudio = stop;
    } else {
      testStop = stop;
    }
    signal.addEventListener("abort", stop, { once: true });
    const lang = speechLang(s?.language ?? "auto", getLocale());
    const best = pickBrowserVoice(
      speechSynthesis.getVoices().map((v) => ({ name: v.name, lang: v.lang, localService: v.localService, default: v.default })),
      lang.slice(0, 2),
      s?.voice ?? "",
      lang,
    );
    const voice = best ? speechSynthesis.getVoices().find((v) => v.name === best.name) : undefined;
    const next = () => {
      if (finished || signal.aborted) {
        return done();
      }
      const piece = pieces[i];
      if (piece === undefined) {
        return done();
      }
      i += 1;
      const u = new SpeechSynthesisUtterance(piece);
      u.lang = lang;
      u.rate = s?.speed ?? 1;
      if (voice) {
        u.voice = voice;
      }
      // Some browsers never fire `end` when no voice is installed: do not hang the conversation. Each utterance
      // advances once only (guard or end/error), or a late `end` would skip the next piece.
      let advanced = false;
      const advance = () => {
        if (advanced) {
          return;
        }
        advanced = true;
        clearTimeout(guard);
        next();
      };
      const guard = setTimeout(advance, browserSpeechGuardMs(piece.length, u.rate));
      u.onend = advance;
      u.onerror = advance;
      speechSynthesis.speak(u);
    };
    next();
  });
}

let testStop: (() => void) | undefined;
let testAbort: AbortController | undefined;

/** Stops a running voice test (the page calls it when it closes). */
export function stopVoiceTest(): void {
  testAbort?.abort();
  testStop?.();
}

/** Speaks the sample sentence with the selected voice (also checks that the speech model works). */
// Plain flag, not the signal: a second click in the same tick must stop the test, not start a second one.
let testRunning = false;

export async function testVoice(): Promise<void> {
  if (testRunning) {
    stopVoiceTest();
    return;
  }
  if (run) {
    return; // the microphone would hear the sample and answer it
  }
  testRunning = true;
  setTesting(true);
  setNotice(null);
  testAbort = new AbortController();
  try {
    await speakText(null, tt("testSentence"), testAbort.signal);
  } catch (e) {
    if (!isAbort(e)) {
      fail(e, "speechFailed");
    }
  } finally {
    testRunning = false;
    setTesting(false);
    testAbort = undefined;
  }
}
