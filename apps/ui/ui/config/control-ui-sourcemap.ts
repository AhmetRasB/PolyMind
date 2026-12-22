// POLYMIND: the shipped bundle carries no source maps (S2-82).

/** Source maps are left out of the bundle unless POLYMIND_UI_SOURCEMAP=1 asks for them (local debug builds). */
export function controlUiSourcemapEnabled(env: Record<string, string | undefined> = process.env): boolean {
  return env.POLYMIND_UI_SOURCEMAP?.trim() === "1";
}
