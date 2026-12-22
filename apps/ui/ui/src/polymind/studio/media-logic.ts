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
