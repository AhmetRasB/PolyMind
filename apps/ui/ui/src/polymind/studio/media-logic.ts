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
  "prompt_empty",
  "prompt_too_long",
  "unknown_model",
  "wrong_kind",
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
