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
