// POLYMIND: pure helpers for the Local models page (kept free of Solid and i18n so they are easy to test).

export type TierRow<M> = { key: string; labels: string[]; descs: string[]; id: string; model: M };

/** Merge tiers that point at the same model into one row, so "Fast" and "Balanced" never recommend the identical model twice. */
export function mergeTiers<M>(rows: { key: string; label: string; desc: string; id: string | null | undefined; model: M | undefined }[]): TierRow<M>[] {
  const out: TierRow<M>[] = [];
  for (const r of rows) {
    if (!r.id || r.model === undefined) {
      continue;
    }
    const same = out.find((x) => x.id === r.id);
    if (same) {
      same.labels.push(r.label);
      same.descs.push(r.desc);
    } else {
      out.push({ key: r.key, labels: [r.label], descs: [r.desc], id: r.id, model: r.model });
    }
  }
  return out;
}

export type DownloadBlock = "no_runtime" | "too_big" | "no_disk" | "installed" | "pulling" | null;

/** Why the Download button is disabled (null = it is enabled). */
export function downloadBlock(m: { fit: string; diskOk: boolean; installed: boolean }, hasRuntime: boolean, pulling: boolean): DownloadBlock {
  if (pulling) return "pulling";
  if (m.installed) return "installed";
  if (!hasRuntime) return "no_runtime";
  if (m.fit === "too_big") return "too_big";
  if (!m.diskOk) return "no_disk";
  return null;
}

const FINISHED: readonly string[] = ["done", "error", "cancelled", "denied"];

/** Ids of jobs that were still active when a reload started. */
export function activeJobIds(list: readonly { id: string; status: string }[]): string[] {
  return list.filter((j) => !FINISHED.includes(j.status)).map((j) => j.id);
}

/**
 * Drop jobs the gateway no longer runs. The gateway forgets a job as soon as it finishes, so a job that was active when
 * the reload started, is still active here and is missing from the gateway's list finished while its final progress
 * event was lost (reconnect, sleep). Jobs that appeared after the reload started are kept: they may be newer than the list.
 */
export function dropVanishedJobs<J extends { id: string; status: string }>(list: J[], activeBefore: readonly string[], serverIds: readonly string[]): J[] {
  const vanished = (j: J) => activeBefore.includes(j.id) && !FINISHED.includes(j.status) && !serverIds.includes(j.id);
  return list.some(vanished) ? list.filter((j) => !vanished(j)) : list;
}

export type InstallReasonKey = "rtNoWinget" | "rtNoBrew" | "rtLinuxScript" | "rtManual";

/** The gateway explains a manual install in English; map the known reasons to translated strings (null = show as is). */
export function installReasonKey(reason: string | null | undefined): InstallReasonKey | null {
  if (!reason) return "rtManual";
  const r = reason.toLowerCase();
  if (r.startsWith("winget is not available")) return "rtNoWinget";
  if (r.startsWith("homebrew is not installed")) return "rtNoBrew";
  if (r.startsWith("on linux use the official install script")) return "rtLinuxScript";
  if (r.startsWith("download the installer from the official page")) return "rtManual";
  return null;
}

/**
 * Merge the gateway's job list into ours in one step: drop jobs that vanished (see `dropVanishedJobs`) and add the
 * gateway's jobs we do not know yet (started before this page opened). Jobs that already finished here are never
 * re-added from an older list, so a reply that was in flight while a job ended cannot bring it back as running.
 */
export function mergeServerJobs<J extends { id: string; status: string }>(
  list: J[],
  activeBefore: readonly string[],
  serverJobs: readonly J[],
  finished: ReadonlySet<string>,
): J[] {
  const kept = dropVanishedJobs(
    list,
    activeBefore,
    serverJobs.map((j) => j.id),
  );
  const fresh = serverJobs.filter((j) => !finished.has(j.id) && !kept.some((x) => x.id === j.id));
  return fresh.length ? [...kept, ...fresh] : kept;
}

export type PhaseKey = "phManifest" | "phVerify" | "phFinalize";

/** Pull phases the gateway reports (Ollama / LM Studio), as a translated label (null = no label needed). */
export function phaseKey(phase: string | null | undefined): PhaseKey | null {
  switch (phase) {
    case "manifest":
      return "phManifest";
    case "verify":
      return "phVerify";
    case "finalize":
      return "phFinalize";
    default:
      return null;
  }
}

/** "1h 5m", "3m 20s", "42s" with the given unit suffixes. Rounds to whole seconds and never shows "60m" or "60s". */
export function formatEtaUnits(secs: number, units: { h: string; m: string; s: string }): string {
  const total = Math.max(0, Math.round(Number.isFinite(secs) ? secs : 0));
  if (total >= 3600) {
    const mins = Math.round(total / 60);
    return `${Math.floor(mins / 60)}${units.h} ${mins % 60}${units.m}`;
  }
  if (total >= 60) {
    return `${Math.floor(total / 60)}${units.m} ${total % 60}${units.s}`;
  }
  return `${total}${units.s}`;
}

export type LocalErrorKey =
  | "errNotConnected"
  | "errCancelled"
  | "errOllamaTimeout"
  | "errLmsNoAnswer"
  | "errNotInstalled"
  | "errAlreadyInstalled"
  | "errStalled"
  | "errLmsCli"
  | "errEndedEarly"
  | "errRemoteOllama"
  | "errCannotReachAt"
  | "errCannotReach"
  | "errServeExited"
  | "errCannotStart"
  | "errLmsStart"
  | "errModelNotFound"
  | "errLmsGetExit"
  | "errInstallerExit"
  | "errAlreadyDownloading"
  | "errInstallBusy"
  | "errLmsDeleteInApp"
  | "errInvalidModel"
  | "errNumCtx"
  | "errOllamaAnswered"
  | "errApprovalExpired"
  | "errBuiltinId"
  | "errBadId"
  | "errBadUrl"
  | "errBadKey"
  | "rtManual";

// Ordered: the first match wins. Groups become the named params, in order. Messages may carry a "invalid: " or
// "unsupported: " prefix (job errors) or be wrapped by the RPC layer, so nothing is anchored at the start.
const ERROR_PATTERNS: readonly (readonly [RegExp, LocalErrorKey, readonly string[]])[] = [
  [/\bnot connected\b/i, "errNotConnected", []],
  [/^cancelled$/i, "errCancelled", []],
  [/Ollama did not answer within (\d+) ?s/i, "errOllamaTimeout", ["n"]],
  [/LM Studio's server did not answer/i, "errLmsNoAnswer", []],
  [/\b(Ollama|LM Studio) is already installed/i, "errAlreadyInstalled", ["name"]],
  [/\b(Ollama|LM Studio) is not installed/i, "errNotInstalled", ["name"]],
  [/download stalled \(no data for (\d+) ?s\)/i, "errStalled", ["n"]],
  [/the `lms` CLI is not available/i, "errLmsCli", []],
  [/the download ended before Ollama reported success/i, "errEndedEarly", []],
  [/Ollama at (\S+) runs on another machine/i, "errRemoteOllama", ["host"]],
  [/cannot reach Ollama at (\S+):\s+(.*)$/i, "errCannotReachAt", ["url", "detail"]],
  [/cannot reach Ollama:\s*(.*)$/i, "errCannotReach", ["detail"]],
  [/ollama serve exited early \((.*)\)/i, "errServeExited", ["detail"]],
  [/lms server start failed:\s*(.*)$/i, "errLmsStart", ["detail"]],
  [/cannot start (.+?):\s+(.*)$/i, "errCannotStart", ["program", "detail"]],
  [/model not found:\s*(.*)$/i, "errModelNotFound", ["model"]],
  [/lms get exited with code (-?\d+)/i, "errLmsGetExit", ["code"]],
  [/the installer exited with code (-?\d+)/i, "errInstallerExit", ["code"]],
  [/(\S+) is already downloading/i, "errAlreadyDownloading", ["model"]],
  [/an install is already in progress/i, "errInstallBusy", []],
  [/LM Studio models are deleted in the LM Studio app/i, "errLmsDeleteInApp", []],
  [/invalid model name/i, "errInvalidModel", []],
  [/numCtx must be between (\d+) and (\d+)/i, "errNumCtx", ["min", "max"]],
  [/Ollama answered (.*)$/i, "errOllamaAnswered", ["detail"]],
  [/this runtime has to be installed manually|install it manually/i, "rtManual", []],
  [/the approval request expired/i, "errApprovalExpired", []],
  // polymind.providers.saveCustom (the custom server form)
  [/'([^']+)' is a built-in provider id/i, "errBuiltinId", ["id"]],
  [/id may only contain letters/i, "errBadId", []],
  [/baseUrl must start with http/i, "errBadUrl", []],
  [/does not look like an API key/i, "errBadKey", []],
];

/** Known English gateway / pm-local error messages as a translation key plus params (null = show the text as is). */
export function localErrorKey(message: string | null | undefined): { key: LocalErrorKey; params: Record<string, string> } | null {
  const text = (message ?? "").trim();
  if (!text) return null;
  for (const [re, key, names] of ERROR_PATTERNS) {
    const m = re.exec(text);
    if (m) {
      const params: Record<string, string> = {};
      names.forEach((n, i) => {
        params[n] = (m[i + 1] ?? "").trim();
      });
      return { key, params };
    }
  }
  return null;
}

/** `v` with at most `digits` decimals in `locale` ("18,7" in Turkish, "18.7" in English). */
export function formatNumber(v: number, locale: string, digits = 1): string {
  return new Intl.NumberFormat(locale, { maximumFractionDigits: digits, minimumFractionDigits: 0 }).format(Number.isFinite(v) ? v : 0);
}

/** Download size in GB as the catalog lists it; small models read in MB instead of "0 GB". */
export function sizeParts(sizeGb: number): { value: number; unit: "GB" | "MB"; digits: number } {
  if (sizeGb < 0.1) {
    return { value: Math.max(1, Math.round(sizeGb * 1000)), unit: "MB", digits: 0 };
  }
  return { value: Math.round(sizeGb * 10) / 10, unit: "GB", digits: 1 };
}

/** Is `id` (as the gateway stores it: lower case) already a custom server? Built-in ids are refused by the gateway. */
export function customIdTaken(id: string, providers: readonly { id: string; builtin?: boolean }[]): boolean {
  const want = id.trim().toLowerCase();
  return want !== "" && providers.some((p) => p.id === want && p.builtin !== true);
}
