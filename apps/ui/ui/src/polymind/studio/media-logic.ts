// POLYMIND: Studio > Media pure helpers: which picked models can run, which option of a list is in effect, and the
// clip length that is sent.

type RunnableModel = { id: string; kind: string; needsKey: boolean };

/** Picked model ids that still exist, are of this kind and can run now (a key removed later blocks a model). */
export function runnablePicks(picked: readonly string[], models: readonly RunnableModel[], kind: string): string[] {
  const ok = new Set(models.filter((m) => m.kind === kind && !m.needsKey).map((m) => m.id));
  return [...new Set(picked)].filter((id) => ok.has(id));
}

/** The option in effect: the stored choice while the list still offers it, else the first option (if any). */
export function effectiveOption(choice: string | undefined, options: readonly string[]): string | undefined {
  return choice !== undefined && options.includes(choice) ? choice : options[0];
}

const DURATION_DEFAULT = 5;
const DURATION_MAX = 600;

/** Whole seconds between 1 and 600; an empty or broken field means the default. */
export function clampDuration(value: number): number {
  if (!Number.isFinite(value) || value <= 0) {
    return DURATION_DEFAULT;
  }
  return Math.min(DURATION_MAX, Math.max(1, Math.round(value)));
}

// ------------------------------------------------------------------ job list

type JobLike = { id: string; status: string };

/** queued < running < finished: a job never moves back down this order. */
const STATUS_RANK: Record<string, number> = { queued: 0, running: 1, succeeded: 2, failed: 2, cancelled: 2 };

/**
 * The copy of a job to keep. Job events can arrive before the answer that started the job (a quick failure, for
 * example) or before an older list snapshot; such a stale "queued" copy must not overwrite the newer state.
 */
export function newerJob<T extends JobLike>(known: T | undefined, incoming: T): T {
  if (!known) {
    return incoming;
  }
  return (STATUS_RANK[known.status] ?? 0) > (STATUS_RANK[incoming.status] ?? 0) ? known : incoming;
}

/** Puts freshly started jobs first, keeping any copy an event already moved further along. */
export function prependJobs<T extends JobLike>(prev: readonly T[], fresh: readonly T[]): T[] {
  const known = new Map(prev.map((j) => [j.id, j]));
  const ids = new Set(fresh.map((j) => j.id));
  return [...fresh.map((j) => newerJob(known.get(j.id), j)), ...prev.filter((j) => !ids.has(j.id))];
}

/** A list snapshot from the server replaces the list, but never rolls a job back to an earlier state. */
export function mergeJobSnapshot<T extends JobLike>(prev: readonly T[], snapshot: readonly T[]): T[] {
  const known = new Map(prev.map((j) => [j.id, j]));
  return snapshot.map((j) => newerJob(known.get(j.id), j));
}

// ------------------------------------------------------------------ meeting summaries

/** Most summary jobs the server lists. */
export const SUMMARY_WINDOW = 100;

type DatedJob = JobLike & { kind: string; createdAt: number; meetingId?: string; progress?: number | null };

/** Media jobs and summary jobs as one list, newest first. */
export function mergeJobLists<T extends DatedJob>(media: readonly T[], summaries: readonly T[]): T[] {
  return summaries.length === 0 ? [...media] : [...media, ...summaries].sort((a, b) => b.createdAt - a.createdAt);
}

/**
 * The jobs of the Queue section: what waits or runs first, so that older failures (a summary cannot be removed from
 * the list) never hide it, then what failed or was cancelled.
 */
export function queueJobs<T extends JobLike>(jobs: readonly T[], max: number): T[] {
  const active = jobs.filter((j) => (STATUS_RANK[j.status] ?? 0) < 2);
  const ended = jobs.filter((j) => j.status === "failed" || j.status === "cancelled");
  return [...active, ...ended].slice(0, max);
}

/** True when the server lists summary jobs (an older one does not know the method). */
export function listsSummaryJobs(methods: unknown): boolean {
  return Array.isArray(methods) && methods.includes("polymind.meetings.jobs");
}

/**
 * A `polymind.meetings.event` after which the summary jobs are read again: a summary went on or ended (`progress` is
 * the part that is done, null when that is not known), or a meeting was deleted with its jobs. Null for any other.
 */
export function summaryJobEvent(payload: Record<string, unknown>): { meetingId: string; progress: number | null } | null {
  const { kind, meetingId, reason, state, part, parts } = payload;
  if (typeof meetingId !== "string" || (kind !== "summary" && !(kind === "changed" && reason === "deleted"))) {
    return null;
  }
  // "part 3 of 9" means that two of nine are done
  const known = kind === "summary" && state === "running" && typeof part === "number" && typeof parts === "number" && parts > 1 && part >= 1;
  return { meetingId, progress: known ? Math.min(1, (part - 1) / parts) : null };
}

/** The list does not say how far a running summary is; its events do (`progress`, by meeting). */
export function withSummaryProgress<T extends DatedJob>(jobs: readonly T[], progress: Readonly<Record<string, number | null>>): T[] {
  return jobs.map((j) =>
    j.kind === "summary" && j.status === "running" && j.meetingId !== undefined
      ? { ...j, progress: progress[j.meetingId] ?? null }
      : j,
  );
}

/** The call that stops a job: a summary is stopped by its meeting. */
export function cancelCall(job: { id: string; kind: string; meetingId?: string }): [method: string, params: Record<string, unknown>] {
  return job.kind === "summary"
    ? ["polymind.meetings.cancelSummary", { id: job.meetingId }]
    : ["polymind.media.cancel", { jobId: job.id }];
}

/** The error the server stores for a job that was running when the app closed (shown translated). */
export function isInterruptedJobError(error: string | null | undefined): boolean {
  return typeof error === "string" && error.startsWith("interrupted (the app was closed");
}

// ------------------------------------------------------------------ default picks

type PickModel = { id: string; kind: string; needsKey: boolean };

/**
 * Selected types that still have no model picked get one that can run now: the server's default image model for
 * images, else the first usable model of that type. A type turned on before the model list arrived is filled in
 * once it does. Returns the same object when nothing changes.
 */
export function fillDefaultPicks<K extends string>(
  picked: Record<K, string[]>,
  kinds: readonly K[],
  models: readonly PickModel[],
  defaultImageModel?: string,
): Record<K, string[]> {
  let next = picked;
  for (const k of kinds) {
    if ((picked[k] ?? []).length > 0) {
      continue;
    }
    const usable = models.filter((m) => m.kind === k && !m.needsKey);
    const preferred = k === "image" && defaultImageModel ? usable.find((m) => m.id === defaultImageModel) : undefined;
    const choice = preferred ?? usable[0];
    if (choice) {
      next = { ...next, [k]: [choice.id] };
    }
  }
  return next;
}

// ------------------------------------------------------------------ error texts

/** Refusal codes `polymind.media.generate` sends in `error.details.code` (each has a translated text). */
const REQUEST_ERROR_CODES = [
  "input_required",
  "input_not_found",
  "input_is_folder",
  "input_not_audio",
  "input_not_image",
  "no_speech",
  "prompt_empty",
  "prompt_too_long",
  "unknown_model",
  "wrong_kind",
  "bad_count",
  "bad_size",
] as const;
export type MediaRequestErrorCode = (typeof REQUEST_ERROR_CODES)[number];

/** The translated-text code of a refused generate call, or null for anything else. */
export function mediaRequestErrorCode(error: unknown): MediaRequestErrorCode | null {
  const code = (error as { details?: { code?: unknown } } | null)?.details?.code;
  return typeof code === "string" && (REQUEST_ERROR_CODES as readonly string[]).includes(code)
    ? (code as MediaRequestErrorCode)
    : null;
}

export type JobErrorReason =
  | "interrupted"
  | "timeout"
  | "noOutput"
  | "auth"
  | "limit"
  | "network"
  | "server"
  | "model"
  | "refused"
  | "demo"
  | "crashed";

/**
 * Why a job failed, read from the English text the server stores (`ProviderError` display forms and the hub's own
 * messages). Null when the text is not one of them: then the raw text is shown.
 */
export function jobErrorReason(error: string | null | undefined): JobErrorReason | null {
  if (typeof error !== "string" || !error) {
    return null;
  }
  if (isInterruptedJobError(error)) {
    return "interrupted";
  }
  if (/^unsupported: demo\b/.test(error)) {
    return "demo";
  }
  if (/^timed out after\b/.test(error)) {
    return "timeout";
  }
  if (/^provider returned (no output|no images|an empty file)/.test(error)) {
    return "noOutput";
  }
  if (error.startsWith("the media provider stopped unexpectedly")) {
    return "crashed";
  }
  const prefixes: [string, JobErrorReason][] = [
    ["authentication failed:", "auth"],
    ["rate limited:", "limit"],
    ["quota exhausted:", "limit"],
    ["network error:", "network"],
    ["server error (", "server"],
    ["model not found:", "model"],
    ["bad request:", "refused"],
    ["context too long:", "refused"],
  ];
  for (const [prefix, reason] of prefixes) {
    if (error.startsWith(prefix)) {
      return reason;
    }
  }
  return null;
}

// ------------------------------------------------------------------ per-type prompts

/** Types that take a written prompt (a transcription takes a file instead). */
const promptKinds = <K extends string>(kinds: readonly K[]) => kinds.filter((k) => k !== "transcription");

/** The prompt shown in the box: the one of the first selected type that takes a prompt. */
export function promptFor<K extends string>(prompts: Partial<Record<K, string>>, kinds: readonly K[]): string {
  const lead = promptKinds(kinds)[0];
  return lead === undefined ? "" : (prompts[lead] ?? "");
}

/**
 * Typing in the box sets the prompt of every selected type that takes one; the other types keep their own, so
 * switching from Image to Speech does not carry the picture description over as the text to read.
 */
export function withPrompt<K extends string>(
  prompts: Partial<Record<K, string>>,
  kinds: readonly K[],
  value: string,
): Partial<Record<K, string>> {
  const next = { ...prompts };
  for (const k of promptKinds(kinds)) {
    next[k] = value;
  }
  return next;
}

// ------------------------------------------------------------------ generate plan

/**
 * Which selected types start now. A type with no model that can run (it needs a key) or with nothing picked is
 * left out and named, but it does not stop the others.
 */
export function generatePlan<K extends string>(
  kinds: readonly K[],
  picked: Partial<Record<K, readonly string[]>>,
  models: readonly RunnableModel[],
): { run: K[]; blocked: K[]; unpicked: K[] } {
  const run: K[] = [];
  const blocked: K[] = [];
  const unpicked: K[] = [];
  for (const k of kinds) {
    if (!models.some((m) => m.kind === k && !m.needsKey)) {
      blocked.push(k);
    } else if (runnablePicks(picked[k] ?? [], models, k).length === 0) {
      unpicked.push(k);
    } else {
      run.push(k);
    }
  }
  return { run, blocked, unpicked };
}

// ------------------------------------------------------------------ languages

/** Languages offered for "any language" models, in this order (Turkish first). */
const COMMON_LANGUAGES = ["tr", "en", "de", "fr", "es", "it", "pt", "nl", "ru", "ar", "fa", "ja", "zh", "ko", "hi"];

/**
 * Language codes the picked models can be told to use. A model with `"*"` or no list (unknown) adds the common
 * languages; a model with a list adds its own codes. Turkish and English come first.
 */
export function languageOptions(models: readonly { languages?: readonly string[] | null }[]): string[] {
  const out = new Set<string>();
  for (const m of models) {
    const list = m.languages;
    if (!list || list.includes("*")) {
      COMMON_LANGUAGES.forEach((c) => out.add(c));
    } else {
      list.forEach((c) => out.add(c.toLowerCase()));
    }
  }
  const order = (c: string) => {
    const i = COMMON_LANGUAGES.indexOf(c);
    return i < 0 ? COMMON_LANGUAGES.length : i;
  };
  return [...out].sort((a, b) => order(a) - order(b) || a.localeCompare(b));
}

/** "tr" -> "Türkçe" in a Turkish UI, "Turkish" in an English one; the code itself when the name is not known. */
export function languageName(code: string, locale: string): string {
  try {
    const name = new Intl.DisplayNames([locale], { type: "language" }).of(code);
    return name && name !== code ? name.charAt(0).toLocaleUpperCase(locale) + name.slice(1) : code;
  } catch {
    return code;
  }
}

// ------------------------------------------------------------------ retry

type RetryJob = { kind: string; model: string; prompt: string };

/** The generate call that runs a finished or failed job again with the same type, model and prompt (or file). */
export function retryParams(job: RetryJob): Record<string, unknown> {
  return job.kind === "transcription"
    ? { kind: job.kind, models: [job.model], prompt: "", inputPath: job.prompt }
    : { kind: job.kind, models: [job.model], prompt: job.prompt };
}

/** A `polymind.media.job` event that says the job was deleted (in this window or another one). */
export function isDeletedJobEvent(payload: Record<string, unknown>): boolean {
  return payload.deleted === true && typeof payload.id === "string";
}

/**
 * Splits one Generate of a type into calls whose size every model in it supports (S1-44). The chosen size goes to the
 * models that list it; every other model gets its own first size; a model with no size list gets none. Picks keep
 * their order, and models that share a size share one call.
 */
export function sizeRequests(
  picks: readonly string[],
  models: readonly { id: string; sizes: readonly string[] }[],
  choice: string | undefined,
): { models: string[]; size?: string }[] {
  const byId = new Map(models.map((m) => [m.id, m]));
  const groups: { models: string[]; size?: string }[] = [];
  for (const id of picks) {
    const sizes = byId.get(id)?.sizes ?? [];
    const size = sizes.length === 0 ? undefined : choice !== undefined && sizes.includes(choice) ? choice : sizes[0];
    const group = groups.find((g) => g.size === size);
    if (group) {
      group.models.push(id);
    } else {
      groups.push(size === undefined ? { models: [id] } : { models: [id], size });
    }
  }
  return groups;
}
