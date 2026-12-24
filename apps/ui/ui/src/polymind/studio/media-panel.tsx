// POLYMIND: Studio > Media. Multi-type generation (image / video / speech / transcription / music) with a model
// picker, job queue with progress + cancel, and a gallery of results.
import { createEffect, createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { Icon, type IconName } from "../../components/solid/icon.tsx";
import { SettingsEmpty, SettingsSection, SettingsStatus } from "../../components/solid/settings-ui.tsx";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { showToast } from "../../lib/toast.ts";
import {
  errorMessage,
  fileName,
  loadFileBlobUrl,
  releaseFileBlobUrl,
  type StudioGateway,
} from "./api.ts";
import { ps, type StudioKey } from "./i18n.ts";
import { localizeServerText } from "../meetings/server-i18n.ts";
import {
  cancelCall,
  clampDuration,
  effectiveOption,
  fillDefaultPicks,
  generatePlan,
  isDeletedJobEvent,
  jobErrorReason,
  languageName,
  languageOptions,
  listsSummaryJobs,
  mediaRequestErrorCode,
  mergeJobLists,
  mergeJobSnapshot,
  newerJob,
  prependJobs,
  promptFor,
  queueJobs,
  retryParams,
  runnablePicks,
  sizeRequests,
  SUMMARY_WINDOW,
  summaryJobEvent,
  withPrompt,
  withSummaryProgress,
} from "./media-logic.ts";
import { Badge, ErrorNote, Field } from "./ui.tsx";

type Kind = "image" | "video" | "speech" | "transcription" | "music";
const KINDS: { kind: Kind; icon: IconName }[] = [
  { kind: "image", icon: "image" },
  { kind: "video", icon: "play" },
  { kind: "speech", icon: "volume2" },
  { kind: "transcription", icon: "mic" },
  { kind: "music", icon: "music" },
];

type KeySetup = {
  name: string;
  url: string;
  inAccounts: boolean;
  env: string[];
  extra: { label: string; env: string }[];
};
type MediaModel = {
  id: string;
  provider: string;
  providerLabel: string;
  kind: Kind;
  displayName: string;
  description: string | null;
  free: boolean;
  needsKey: boolean;
  keyless: boolean;
  local: boolean;
  voices: string[];
  sizes: string[];
  languages?: string[] | null;
  turkishReason?: string | null;
  signupUrl: string | null;
  keySetup?: KeySetup | null;
  rateLimit: { count: number; perSeconds: number } | null;
};
type Asset = {
  path: string;
  mime: string;
  width?: number | null;
  height?: number | null;
  durationSecs?: number | null;
  text?: string | null;
};
type JobKind = Kind | "summary";
/** A media job, or the summary of a meeting (`polymind.meetings.jobs` answers with the same fields). */
type Job = {
  id: string;
  batchId?: string;
  kind: JobKind;
  /** Only a summary has one. */
  meetingId?: string;
  /** Null for a summary while the automatic choice has not answered. */
  model: string | null;
  /** The title of the meeting for a summary. */
  prompt: string;
  status: "queued" | "running" | "succeeded" | "failed" | "cancelled";
  progress?: number | null;
  assets: Asset[];
  error?: string | null;
  createdAt: number;
  finishedAt?: number | null;
};

const kindLabel = (k: JobKind) => ps(`media.${k}` as StudioKey);

/** Most jobs loaded and kept: failed or cancelled runs must not push finished pictures out of the gallery. */
const JOB_WINDOW = 200;
/** Longest prompt the server accepts (characters). */
const MAX_PROMPT = 20000;

/** A refused generate call in the user's language (known refusal codes are translated). */
function requestErrorText(e: unknown): string {
  const code = mediaRequestErrorCode(e);
  if (code) {
    return ps(`media.err.${code}` as StudioKey, { max: MAX_PROMPT });
  }
  return ps("media.err.other", { message: errorMessage(e) });
}

/** A failed job's error in the user's language; unknown texts are shown as they are. */
function jobErrorText(job: Job, error: string): string {
  const reason = jobErrorReason(error);
  if (reason) {
    return ps(`media.jobErr.${reason}` as StudioKey);
  }
  return job.kind === "summary" ? localizeServerText(error, getLocale() === "tr" ? "tr" : "en") : error;
}

/** "Sana (no key)" already has a "No key needed" badge next to it: keep the name itself clean. */
const cleanName = (name: string) => name.replace(/\s*\((?:no key|keyless)\)\s*$/iu, "");

export function MediaPanel(props: { gateway: StudioGateway }) {
  const gw = props.gateway;
  const [models, setModels] = createSignal<MediaModel[] | null>(null);
  const [jobs, setJobs] = createSignal<Job[]>([]);
  // summaries of meetings are not media jobs: they have a list, events and a cancel of their own
  const [summaries, setSummaries] = createSignal<Job[]>([]);
  const [summaryProgress, setSummaryProgress] = createSignal<Record<string, number | null>>({});
  const [summariesError, setSummariesError] = createSignal<string | null>(null);
  // the model list and the job list load separately: one succeeding must not hide the other's failure
  const [modelsError, setModelsError] = createSignal<string | null>(null);
  const [jobsError, setJobsError] = createSignal<string | null>(null);
  const [types, setTypes] = createSignal<Kind[]>(["image"]);
  const [picked, setPicked] = createSignal<Record<Kind, string[]>>({
    image: [],
    video: [],
    speech: [],
    transcription: [],
    music: [],
  });
  // each type keeps its own prompt: switching Image -> Speech does not reuse the picture description
  const [prompts, setPrompts] = createSignal<Partial<Record<Kind, string>>>({});
  const prompt = () => promptFor(prompts(), types());
  const setPrompt = (value: string) => setPrompts((prev) => withPrompt(prev, types(), value));
  const [inputPath, setInputPath] = createSignal("");
  const [size, setSize] = createSignal<Record<string, string>>({});
  const [count, setCount] = createSignal(1);
  const [duration, setDuration] = createSignal(5);
  const [voice, setVoice] = createSignal("");
  const [language, setLanguage] = createSignal("");
  const [starting, setStarting] = createSignal(false);
  const [formError, setFormError] = createSignal<string | null>(null);

  let defaultImageModel: string | undefined;
  async function loadModels() {
    try {
      const res = await gw.call<{ models: MediaModel[]; defaultImageModel: string }>("polymind.media.models");
      defaultImageModel = res.defaultImageModel;
      setModels(res.models);
      // default: the keyless image model; a type turned on before the list arrived gets its first usable model
      setPicked((prev) => fillDefaultPicks(prev, types(), res.models, res.defaultImageModel));
      setModelsError(null);
    } catch (e) {
      setModelsError(errorMessage(e));
      setModels((prev) => prev ?? []);
    }
  }
  async function loadJobs() {
    try {
      const res = await gw.call<{ jobs: Job[] }>("polymind.media.jobs", { limit: JOB_WINDOW });
      // an event that arrived while this list was on its way may already be newer than the list
      setJobs((prev) => mergeJobSnapshot(prev, res.jobs));
      setJobsError(null);
    } catch (e) {
      setJobsError(errorMessage(e));
    }
  }
  let summaryRead = 0;
  async function loadSummaries() {
    if (!listsSummaryJobs(gw.app.gateway.snapshot.hello?.features?.methods)) {
      return;
    }
    // events follow each other quickly: only the newest answer counts
    const read = ++summaryRead;
    try {
      const res = await gw.call<{ jobs: Job[] }>("polymind.meetings.jobs", { limit: SUMMARY_WINDOW });
      if (read === summaryRead) {
        setSummaries(res.jobs);
        setSummariesError(null);
      }
    } catch (e) {
      if (read === summaryRead) {
        setSummariesError(errorMessage(e));
      }
    }
  }
  createEffect(
    () => gw.revision(),
    () => {
      if (gw.connected()) {
        void loadModels();
        void loadJobs();
        void loadSummaries();
      }
    },
  );
  gw.onEvent((event, payload) => {
    const summary = event === "polymind.meetings.event" ? summaryJobEvent(payload) : null;
    if (summary) {
      setSummaryProgress((prev) => ({ ...prev, [summary.meetingId]: summary.progress }));
      void loadSummaries();
      return;
    }
    if (event !== "polymind.media.job" || typeof payload.id !== "string") {
      return;
    }
    if (isDeletedJobEvent(payload)) {
      setJobs((prev) => prev.filter((j) => j.id !== payload.id));
      return;
    }
    const job = payload as unknown as Job;
    setJobs((prev) => {
      const i = prev.findIndex((j) => j.id === job.id);
      if (i < 0) {
        return [job, ...prev].slice(0, JOB_WINDOW);
      }
      const next = prev.slice();
      next[i] = newerJob(prev[i], job);
      return next;
    });
  });

  const byKind = (k: Kind) => (models() ?? []).filter((m) => m.kind === k);
  const modelById = (id: string) => (models() ?? []).find((m) => m.id === id);
  const selectedModels = (k: Kind) => picked()[k].map(modelById).filter((m): m is MediaModel => Boolean(m));
  const usable = (k: Kind) => byKind(k).filter((m) => !m.needsKey);
  /** One entry per provider whose key would unlock a model of this kind, for the "nothing ready" note. */
  const keySetups = (k: Kind) => {
    const seen = new Map<string, KeySetup>();
    for (const m of byKind(k)) {
      if (m.needsKey && m.keySetup && !seen.has(m.provider)) {
        seen.set(m.provider, m.keySetup);
      }
    }
    // providers the Accounts page lists first: that is the easier way
    return [...seen.values()].sort((a, b) => Number(b.inAccounts) - Number(a.inAccounts));
  };
  const toggleType = (k: Kind) => {
    const turningOn = !types().includes(k);
    setTypes((prev) => (prev.includes(k) ? prev.filter((x) => x !== k) : [...prev, k]));
    // a model that can run right now is picked for you (nothing to pick when only key-only models exist)
    if (turningOn) {
      setPicked((prev) => fillDefaultPicks(prev, [k], models() ?? [], defaultImageModel));
    }
  };
  /** Selected types that have no model which can run: they wait for a key, the other types still start. */
  const blockedKinds = () => (models() ? types().filter((k) => usable(k).length === 0) : []);
  /** Every selected type waits for a key: nothing can start. */
  const allBlocked = () => types().length > 0 && blockedKinds().length === types().length;
  const toggleModel = (k: Kind, id: string) =>
    setPicked((prev) => ({
      ...prev,
      [k]: prev[k].includes(id) ? prev[k].filter((x) => x !== id) : [...prev[k], id],
    }));

  const sizesFor = (k: Kind) => {
    const sel = selectedModels(k);
    const all = sel.flatMap((m) => m.sizes);
    return [...new Set(all)];
  };
  const voicesFor = () => [...new Set(selectedModels("speech").flatMap((m) => m.voices))];
  const usesSana = () => selectedModels("image").some((m) => m.rateLimit);
  const onlySpeech = () => types().length === 1 && types()[0] === "speech";
  const needsPrompt = () => types().some((k) => k !== "transcription");
  const needsFile = () => types().includes("transcription");
  const transcriptionLanguages = () => languageOptions(selectedModels("transcription"));

  // A plain flag, not the `starting` signal: a second click in the same tick still reads the old signal value.
  let inFlight = false;
  async function generate() {
    if (inFlight) {
      return;
    }
    setFormError(null);
    const ks = types();
    if (ks.length === 0) {
      setFormError(ps("media.pickTypeFirst"));
      return;
    }
    if (needsPrompt() && !prompt().trim()) {
      setFormError(ps("media.needPrompt"));
      return;
    }
    if (needsFile() && !inputPath().trim()) {
      setFormError(ps("media.needFile"));
      return;
    }
    // a type that waits for a key, or has no model ticked, is named but does not stop the other types
    const plan = generatePlan(ks, picked(), models() ?? []);
    if (plan.run.length === 0) {
      setFormError(
        plan.unpicked.length > 0
          ? ps("media.pickModel", { type: plan.unpicked.map(kindLabel).join(", ") })
          : ps("media.generateBlocked", { type: plan.blocked.map(kindLabel).join(", ") }),
      );
      return;
    }
    // each type keeps its own prompt: one that was never written for this type is named, not sent empty
    const noPrompt = plan.run.filter((k) => k !== "transcription" && !(prompts()[k] ?? "").trim());
    if (noPrompt.length > 0) {
      setFormError(ps("media.needPromptFor", { type: noPrompt.map(kindLabel).join(", ") }));
      return;
    }
    inFlight = true;
    setStarting(true);
    let started = 0;
    const failures: string[] = [];
    try {
      for (const k of plan.run) {
        const picks = runnablePicks(picked()[k], models() ?? [], k);
        const params: Record<string, unknown> = {
          kind: k,
          models: picks,
          prompt: prompts()[k] ?? "",
        };
        // Each model gets a size it lists (S1-44): models that do not list the chosen size go in their own call.
        let sized: { models: string[]; size?: string }[] = [{ models: picks }];
        if (k === "image" || k === "video" || k === "music") {
          if (k === "image") {
            params.count = count();
          } else {
            params.durationSecs = clampDuration(duration());
          }
          sized = sizeRequests(picks, selectedModels(k), effectiveOption(size()[k], sizesFor(k)));
        }
        if (k === "speech" && voice() && voicesFor().includes(voice())) {
          params.voice = voice();
        }
        if (k === "transcription") {
          params.inputPath = inputPath().trim();
          if (language() && transcriptionLanguages().includes(language())) {
            params.language = language();
          }
          params.prompt = "";
        }
        for (const group of sized) {
          const call: Record<string, unknown> = { ...params, models: group.models };
          if (group.size !== undefined) {
            call.size = group.size;
          }
          try {
            const res = await gw.call<{ jobs: Job[] }>("polymind.media.generate", call);
            started += res.jobs.length;
            // a job that already failed or finished (its event came first) must not fall back to "queued"
            setJobs((prev) => prependJobs(prev, res.jobs));
          } catch (e) {
            // one type's refusal does not stop the next type
            failures.push(`${kindLabel(k)}: ${requestErrorText(e)}`);
          }
        }
      }
      const skipped = [...plan.blocked, ...plan.unpicked];
      const notes = [
        ...failures,
        ...(skipped.length > 0 ? [ps("media.skipped", { type: skipped.map(kindLabel).join(", ") })] : []),
      ];
      if (notes.length > 0) {
        setFormError(notes.join(" "));
      }
      if (started > 0) {
        showToast({
          message: started === 1 ? ps("media.startedOne") : ps("media.started", { n: started }),
          severity: notes.length > 0 ? "info" : "success",
        });
      }
    } finally {
      inFlight = false;
      setStarting(false);
    }
  }

  const allJobs = createMemo(() => mergeJobLists(jobs(), withSummaryProgress(summaries(), summaryProgress())));
  const queue = createMemo(() => queueJobs(allJobs(), 12));
  const results = createMemo(() => allJobs().filter((j) => j.status === "succeeded"));
  const cancel = async (job: Job) => {
    try {
      await gw.call(...cancelCall(job));
    } catch (e) {
      showToast({ message: ps("common.failed", { message: errorMessage(e) }), severity: "error" });
    }
    if (job.kind === "summary") {
      // it may have ended before the cancel arrived: then no event follows
      void loadSummaries();
    }
  };
  const openMeeting = (job: Job) =>
    gw.app.navigate("meetings", { search: job.meetingId ? `?id=${encodeURIComponent(job.meetingId)}` : "" });
  // plain sets, not signals: a second click in the same tick must see the first one
  const retrying = new Set<string>();
  const retry = async (job: Job) => {
    const { kind, model, prompt: text } = job;
    // a summary is written again on the page of its meeting
    if (kind === "summary" || model === null || retrying.has(job.id)) {
      return;
    }
    retrying.add(job.id);
    try {
      const res = await gw.call<{ jobs: Job[] }>("polymind.media.generate", retryParams({ kind, model, prompt: text }));
      setJobs((prev) => prependJobs(prev, res.jobs));
      showToast({ message: ps("media.startedOne"), severity: "success" });
    } catch (e) {
      showToast({ message: requestErrorText(e), severity: "error" });
    } finally {
      retrying.delete(job.id);
    }
  };
  const deleting = new Set<string>();
  const remove = async (job: Job) => {
    if (deleting.has(job.id)) {
      return;
    }
    deleting.add(job.id);
    try {
      const hasFiles = job.assets.some((a) => a.path);
      if (hasFiles) {
        const ok = await showConfirmDialog({
          title: ps("media.deleteTitle"),
          message: ps("media.deleteMessage"),
          confirmLabel: ps("common.delete"),
          danger: true,
        });
        if (!ok) {
          return;
        }
      }
      await gw.call("polymind.media.delete", { jobId: job.id });
      setJobs((prev) => prev.filter((j) => j.id !== job.id));
    } catch (e) {
      const running = (e as { details?: { code?: unknown } } | null)?.details?.code === "job_running";
      showToast({
        message: running ? ps("media.deleteRunning") : ps("media.deleteFailed", { message: errorMessage(e) }),
        severity: "error",
      });
    } finally {
      deleting.delete(job.id);
    }
  };

  const promptLabel = () => (onlySpeech() ? ps("media.promptSpeech") : ps("media.prompt"));
  const promptPlaceholder = () =>
    types().includes("speech") && onlySpeech()
      ? ps("media.promptSpeechPlaceholder")
      : types().length === 1 && types()[0] === "music"
        ? ps("media.promptMusicPlaceholder")
        : types().length === 1 && types()[0] === "video"
          ? ps("media.promptVideoPlaceholder")
          : ps("media.promptPlaceholder");

  return (
    <div class="studio-stack">
      <ErrorNote
        message={modelsError() ?? jobsError() ?? summariesError()}
        onRetry={() => {
          void loadModels();
          void loadJobs();
          void loadSummaries();
        }}
      />
      <div class="studio-media">
        <form
          class="studio-form"
          onSubmit={(event) => {
            event.preventDefault();
            void generate();
          }}
        >
          <Field label={ps("media.types")} hint={ps("media.typesHint")}>
            <div class="studio-types" role="group" aria-label={ps("media.types")}>
              <For each={KINDS}>
                {(entry) => (
                  <button
                    type="button"
                    class="studio-type"
                    aria-pressed={types().includes(entry.kind) ? "true" : "false"}
                    onClick={() => toggleType(entry.kind)}
                  >
                    <Icon name={types().includes(entry.kind) ? "check" : entry.icon} />
                    {kindLabel(entry.kind)}
                  </button>
                )}
              </For>
            </div>
          </Field>

          <Show when={needsPrompt()}>
            <Field label={promptLabel()}>
              <textarea
                class="settings-input studio-textarea"
                rows={4}
                placeholder={promptPlaceholder()}
                maxlength={MAX_PROMPT}
                value={prompt()}
                onInput={(event) => setPrompt(event.currentTarget.value)}
                onKeyDown={(event) => {
                  // Ctrl/Cmd+Enter starts the jobs from the prompt box
                  if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                    event.preventDefault();
                    void generate();
                  }
                }}
              />
            </Field>
          </Show>
          <Show when={needsFile()}>
            <Field label={ps("media.inputFile")} hint={ps("media.fileHelp")}>
              <input
                class="settings-input"
                type="text"
                spellcheck={false}
                placeholder={ps("media.inputFilePlaceholder")}
                value={inputPath()}
                onInput={(event) => setInputPath(event.currentTarget.value)}
              />
            </Field>
          </Show>

          <For each={KINDS.filter((k) => types().includes(k.kind))} keyed={(k) => k.kind}>
            {(entry) => {
              const k = entry().kind;
              return (
                <div class="studio-typeblock">
                  <div class="studio-typeblock__head">
                    <span>{kindLabel(k)}</span>
                    <Show when={models()}>
                      <span class="studio-note">{ps("media.modelsFrom", { n: byKind(k).length })}</span>
                    </Show>
                  </div>
                  <Show when={models() && byKind(k).length > 0 && usable(k).length === 0}>
                    <div class="studio-nokey" role="note">
                      <Show
                        when={keySetups(k).length > 0}
                        fallback={<span>{ps("media.noUsableGeneric", { type: kindLabel(k) })}</span>}
                      >
                        <span>{ps("media.noUsable", { type: kindLabel(k) })}</span>
                        <ul class="studio-nokey__list">
                          <For each={keySetups(k)} keyed={(s) => s.name}>
                            {(setup) => <KeyStep setup={setup()} />}
                          </For>
                        </ul>
                      </Show>
                      <Show when={keySetups(k).length === 0 || keySetups(k).some((s) => s.inAccounts)}>
                        <button type="button" class="btn btn--sm" onClick={() => gw.app.navigate("accounts")}>
                          {ps("media.openAccounts")}
                        </button>
                      </Show>
                    </div>
                  </Show>
                  <Show
                    when={byKind(k).length > 0}
                    fallback={
                      <p class="studio-note">
                        {models() ? ps("media.noModels") : ps("common.loading")}
                      </p>
                    }
                  >
                    <div class="studio-models" role="group" aria-label={`${ps("media.model")}: ${kindLabel(k)}`}>
                      <For each={byKind(k)} keyed={(m) => m.id}>
                        {(m) => <ModelOption model={m()} checked={picked()[k].includes(m().id)} onToggle={() => toggleModel(k, m().id)} />}
                      </For>
                    </div>
                  </Show>
                  <Show when={k === "image" && picked().image.length > 0}>
                    <div class="studio-grid2">
                      <Field label={ps("media.size")}>
                        <select
                          class="settings-select settings-input"
                          value={effectiveOption(size().image, sizesFor("image")) ?? ""}
                          onChange={(event) => setSize((prev) => ({ ...prev, image: event.currentTarget.value }))}
                        >
                          <For each={sizesFor("image")}>{(s) => <option value={s}>{s}</option>}</For>
                        </select>
                      </Field>
                      <Field label={ps("media.count")}>
                        <select
                          class="settings-select settings-input"
                          value={String(count())}
                          onChange={(event) => setCount(Number(event.currentTarget.value))}
                        >
                          <For each={[1, 2, 3, 4]}>{(n) => <option value={String(n)}>{n}</option>}</For>
                        </select>
                      </Field>
                    </div>
                    <Show when={usesSana()}>
                      <p class="studio-note" role="note">
                        {ps("media.rate.sana")}
                        <Show when={count() > 1}> {ps("media.rate.eta", { n: count(), secs: (count() - 1) * 45 + 15 })}</Show>
                      </p>
                    </Show>
                  </Show>
                  <Show when={k === "video" || k === "music"}>
                    <div class="studio-grid2">
                      <Field label={ps("media.duration")}>
                        <input
                          class="settings-input"
                          type="number"
                          min="1"
                          max="600"
                          value={duration()}
                          onInput={(event) => setDuration(Number(event.currentTarget.value))}
                          onBlur={() => setDuration(clampDuration(duration()))}
                        />
                      </Field>
                      <Show when={k === "video" && sizesFor("video").length > 0}>
                        <Field label={ps("media.size")}>
                          <select
                            class="settings-select settings-input"
                            value={effectiveOption(size().video, sizesFor("video")) ?? ""}
                            onChange={(event) => setSize((prev) => ({ ...prev, video: event.currentTarget.value }))}
                          >
                            <For each={sizesFor("video")}>{(s) => <option value={s}>{s}</option>}</For>
                          </select>
                        </Field>
                      </Show>
                    </div>
                  </Show>
                  <Show when={k === "speech" && voicesFor().length > 0}>
                    <Field label={ps("media.voice")}>
                      <select
                        class="settings-select settings-input"
                        value={voicesFor().includes(voice()) ? voice() : ""}
                        onChange={(event) => setVoice(event.currentTarget.value)}
                      >
                        <option value="">{ps("media.voiceDefault")}</option>
                        <For each={voicesFor()}>{(v) => <option value={v}>{v}</option>}</For>
                      </select>
                    </Field>
                  </Show>
                  <Show when={k === "transcription"}>
                    <Field label={ps("media.language")} hint={ps("media.languageHint")}>
                      <select
                        class="settings-select settings-input"
                        value={transcriptionLanguages().includes(language()) ? language() : ""}
                        onChange={(event) => setLanguage(event.currentTarget.value)}
                      >
                        <option value="">{ps("media.languageAuto")}</option>
                        <For each={transcriptionLanguages()}>
                          {(code) => <option value={code}>{languageName(code, getLocale())}</option>}
                        </For>
                      </select>
                    </Field>
                  </Show>
                </div>
              );
            }}
          </For>

          <ErrorNote message={formError()} />
          <div>
            <button type="submit" class="btn primary" disabled={starting() || !gw.connected() || allBlocked()}>
              {starting() ? ps("media.generating") : ps("media.generate")}
            </button>
            <Show when={blockedKinds().length > 0}>
              <p class="studio-note">
                {allBlocked()
                  ? ps("media.generateBlocked", { type: blockedKinds().map(kindLabel).join(", ") })
                  : ps("media.skipped", { type: blockedKinds().map(kindLabel).join(", ") })}
              </p>
            </Show>
          </div>
        </form>

        <div class="studio-results">
          <SettingsSection title={ps("media.queue")} count={queue().length || undefined}>
            <Show
              when={queue().length > 0}
              fallback={<SettingsEmpty message={ps("media.queueEmpty")} />}
            >
              <div class="studio-jobs">
                <For each={queue()} keyed={(j) => j.id}>
                  {(job) => (
                    <JobRow
                      job={job()}
                      models={models() ?? []}
                      onCancel={() => void cancel(job())}
                      onOpenMeeting={() => openMeeting(job())}
                      onRetry={() => void retry(job())}
                      onDelete={() => void remove(job())}
                    />
                  )}
                </For>
              </div>
            </Show>
          </SettingsSection>
          <SettingsSection title={ps("media.gallery")} count={results().length || undefined}>
            <Show
              when={results().length > 0}
              fallback={<SettingsEmpty message={ps("media.galleryEmpty")} />}
            >
              <div class="studio-gallery">
                <For each={results()} keyed={(j) => j.id}>
                  {(job) => (
                    <Show
                      when={job().kind !== "summary"}
                      fallback={<SummaryTile job={job()} models={models() ?? []} onOpenMeeting={() => openMeeting(job())} />}
                    >
                      <For each={job().assets} keyed={(a) => a.path || job().id}>
                        {(asset) => (
                          <Tile
                            gateway={gw}
                            job={job()}
                            asset={asset()}
                            models={models() ?? []}
                            onRetry={() => void retry(job())}
                            onDelete={() => void remove(job())}
                          />
                        )}
                      </For>
                    </Show>
                  )}
                </For>
              </div>
            </Show>
          </SettingsSection>
        </div>
      </div>
    </div>
  );
}

function KeyStep(props: { setup: KeySetup }) {
  const s = () => props.setup;
  return (
    <li>
      <strong>{s().name}</strong>
      {" · "}
      <a href={s().url} target="_blank" rel="noopener noreferrer">
        {ps("media.getKey")}
      </a>
      <span class="studio-nokey__step">
        {s().inAccounts
          ? ps("media.keyStepAccounts", { name: s().name })
          : ps("media.keyStepEnv", { name: s().name, env: s().env[0] ?? "" })}
        <Show when={s().extra.length > 0}>
          {" "}
          {ps("media.keyStepExtra", { env: s().extra.map((x) => x.env).join(", ") })}
        </Show>
      </span>
    </li>
  );
}

function ModelOption(props: { model: MediaModel; checked: boolean; onToggle: () => void }) {
  const m = () => props.model;
  return (
    <label class="studio-model">
      <input
        type="checkbox"
        checked={props.checked}
        disabled={m().needsKey}
        onChange={() => props.onToggle()}
      />
      <span>
        <span class="studio-model__name">
          {cleanName(m().displayName)}
          <Show when={m().keyless && !m().local}>
            <Badge kind="ok">{ps("media.keyless")}</Badge>
          </Show>
          <Show when={m().local}>
            <Badge>{ps("media.local")}</Badge>
          </Show>
          <Show when={m().needsKey}>
            <Badge kind="key">{ps("media.needsKey")}</Badge>
          </Show>
          <Show when={getLocale() === "tr" && m().turkishReason}>
            <Badge kind="ok">{ps("media.recommendedTr")}</Badge>
          </Show>
        </span>
        <span class="studio-model__sub">
          {m().providerLabel}
          <Show when={getLocale() === "tr" && m().turkishReason}> · {ps("media.reasonTr")}</Show>
          <Show when={m().rateLimit}> · {ps("media.rate.sana")}</Show>
          <Show when={m().needsKey && m().signupUrl}>
            {(url) => (
              <>
                {" · "}
                <a href={url()} target="_blank" rel="noopener noreferrer" title={ps("media.keyHelp")}>
                  {ps("media.getKey")}
                </a>
              </>
            )}
          </Show>
        </span>
      </span>
    </label>
  );
}

function modelName(models: MediaModel[], id: string | null) {
  if (id === null) {
    return ps("media.modelAuto");
  }
  const hit = models.find((m) => m.id === id);
  return hit ? cleanName(hit.displayName) : id;
}

function JobRow(props: {
  job: Job;
  models: MediaModel[];
  onCancel: () => void;
  onOpenMeeting: () => void;
  onRetry: () => void;
  onDelete: () => void;
}) {
  const j = () => props.job;
  const active = () => j().status === "queued" || j().status === "running";
  const kind = () =>
    j().status === "failed" ? "danger" : j().status === "running" ? "running" : j().status === "queued" ? "muted" : "muted";
  return (
    <div class="studio-job">
      <div class="studio-job__head">
        <span class="studio-job__text">
          <span class="studio-job__title">
            {kindLabel(j().kind)} · {modelName(props.models, j().model)}
          </span>
          <span class="studio-job__prompt" title={j().prompt}>
            {j().kind === "transcription" ? fileName(j().prompt) : j().prompt}
          </span>
        </span>
        <SettingsStatus kind={kind()} label={ps(`media.status.${j().status}` as StudioKey)} />
        <Show
          when={active()}
          fallback={
            // a summary is written again on the page of its meeting, and its job goes with the meeting
            <Show
              when={j().kind !== "summary"}
              fallback={
                <button type="button" class="btn btn--sm" onClick={() => props.onOpenMeeting()}>
                  {ps("media.openMeeting")}
                </button>
              }
            >
              <button type="button" class="btn btn--sm" onClick={() => props.onRetry()}>
                {ps("media.retry")}
              </button>
              <button
                type="button"
                class="btn btn--sm btn--ghost"
                aria-label={ps("media.removeJob")}
                title={ps("media.removeJob")}
                onClick={() => props.onDelete()}
              >
                <Icon name="x" />
              </button>
            </Show>
          }
        >
          <button type="button" class="btn btn--sm" onClick={() => props.onCancel()}>
            {ps("media.cancel")}
          </button>
        </Show>
      </div>
      <Show when={j().status === "running"}>
        <div
          class="studio-progress"
          role="progressbar"
          aria-valuemin="0"
          aria-valuemax="100"
          // left out while it is not known how far the job is
          aria-valuenow={j().progress == null ? undefined : Math.round((j().progress ?? 0) * 100)}
        >
          <span style={{ "inline-size": `${Math.max(3, Math.round((j().progress ?? 0) * 100))}%` }} />
        </div>
      </Show>
      <Show when={j().error}>
        {(message) => (
          <span class="studio-job__error" title={jobErrorReason(message()) ? `${ps("media.jobErr.details")}: ${message()}` : undefined}>
            {jobErrorText(j(), message())}
          </span>
        )}
      </Show>
    </div>
  );
}

/** A finished summary: its text is on the page of the meeting, so there is nothing to preview, run again or delete. */
function SummaryTile(props: { job: Job; models: MediaModel[]; onOpenMeeting: () => void }) {
  return (
    <figure class="studio-tile" style={{ margin: 0 }}>
      <figcaption class="studio-tile__meta">
        <span class="studio-tile__prompt" title={props.job.prompt}>
          {props.job.prompt || kindLabel(props.job.kind)}
        </span>
        <span class="studio-tile__sub">
          {kindLabel(props.job.kind)} · {modelName(props.models, props.job.model)}
        </span>
      </figcaption>
      <div class="studio-tile__actions">
        <button type="button" class="btn btn--sm btn--ghost" onClick={() => props.onOpenMeeting()}>
          {ps("media.openMeeting")}
        </button>
      </div>
    </figure>
  );
}

function Tile(props: {
  gateway: StudioGateway;
  job: Job;
  asset: Asset;
  models: MediaModel[];
  onRetry: () => void;
  onDelete: () => void;
}) {
  const gw = props.gateway;
  const a = () => props.asset;
  const isImage = () => a().mime.startsWith("image/");
  const isVideo = () => a().mime.startsWith("video/");
  const isAudio = () => a().mime.startsWith("audio/");
  const [url, setUrl] = createSignal<string | null>(null);
  const [failure, setFailure] = createSignal<string | null>(null);
  onSettled(() => {
    const path = a().path;
    if (!path || !(isImage() || isVideo() || isAudio())) {
      return;
    }
    let gone = false;
    let held = false;
    loadFileBlobUrl(gw, path)
      .then((u) => {
        if (gone) {
          releaseFileBlobUrl(path);
          return;
        }
        held = true;
        setUrl(u);
      })
      .catch((e) => {
        if (!gone) {
          setFailure(ps("media.previewFailed", { message: errorMessage(e) }));
        }
      });
    return () => {
      gone = true;
      if (held) {
        releaseFileBlobUrl(path);
      }
    };
  });
  const reveal = () =>
    void gw.call("polymind.files.reveal", { path: a().path }).catch((e) =>
      showToast({ message: ps("docs.openFailed", { message: errorMessage(e) }), severity: "error" }),
    );
  const copy = () => {
    const write = navigator.clipboard?.writeText(a().text ?? "");
    if (!write) {
      showToast({ message: ps("media.copyUnavailable"), severity: "error" });
      return;
    }
    void write.then(
      () => showToast({ message: ps("media.copied"), severity: "success" }),
      (e: unknown) => showToast({ message: ps("common.failed", { message: errorMessage(e) }), severity: "error" }),
    );
  };
  return (
    <figure class={["studio-tile", { "studio-tile--wide": isVideo() || Boolean(a().text) }]} style={{ margin: 0 }}>
      <div class="studio-tile__media">
        <Show when={isImage()}>
          <Show when={url()} fallback={<span class="studio-note">{failure() ?? ps("common.loading")}</span>}>
            {(src) => <img src={src()} alt={props.job.prompt} loading="lazy" />}
          </Show>
        </Show>
        <Show when={isVideo()}>
          <Show when={url()} fallback={<span class="studio-note">{failure() ?? ps("common.loading")}</span>}>
            {(src) => <video src={src()} controls preload="metadata" />}
          </Show>
        </Show>
        <Show when={isAudio()}>
          <Show when={url()} fallback={<span class="studio-note">{failure() ?? ps("common.loading")}</span>}>
            {(src) => <audio src={src()} controls preload="metadata" />}
          </Show>
        </Show>
        <Show when={a().text}>
          <div class="studio-transcript" aria-label={ps("media.transcript")}>
            {a().text}
          </div>
        </Show>
      </div>
      <figcaption class="studio-tile__meta">
        <span class="studio-tile__prompt" title={props.job.prompt}>
          {(props.job.kind === "transcription" ? fileName(props.job.prompt) : props.job.prompt) || kindLabel(props.job.kind)}
        </span>
        <span class="studio-tile__sub">
          {modelName(props.models, props.job.model)}
          <Show when={a().width && a().height}> · {a().width}×{a().height}</Show>
        </span>
      </figcaption>
      <div class="studio-tile__actions">
        <Show when={a().path}>
          <button type="button" class="btn btn--sm btn--ghost" onClick={reveal}>
            <Icon name="folder" />
            {ps("common.openFolder")}
          </button>
        </Show>
        <Show when={a().text}>
          <button type="button" class="btn btn--sm btn--ghost" onClick={copy}>
            <Icon name="copy" />
            {ps("media.copyText")}
          </button>
        </Show>
        <button type="button" class="btn btn--sm btn--ghost" onClick={() => props.onRetry()}>
          <Icon name="refresh" />
          {ps("media.again")}
        </button>
        <button type="button" class="btn btn--sm btn--ghost" onClick={() => props.onDelete()}>
          <Icon name="trash" />
          {ps("common.delete")}
        </button>
      </div>
    </figure>
  );
}
