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
