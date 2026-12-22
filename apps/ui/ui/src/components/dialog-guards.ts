// POLYMIND: shared dialog helpers.
// - A length limit on the input dialog counts characters (code points). The native `maxlength` counts UTF-16 units,
//   so a name made of emoji was cut at half its allowed length.
// - Browser Back closes an open confirm or input dialog. It stayed on top of the next page and still acted on the
//   old one.

/** `value` cut to at most `max` characters (code points), never splitting a surrogate pair. */
export function clipToCharacters(value: string, max: number | undefined): string {
  if (max === undefined || max < 0) {
    return value;
  }
  const chars = Array.from(value);
  return chars.length > max ? chars.slice(0, max).join("") : value;
}

/** Native `maxlength` for a limit of `max` characters: each character is at most two UTF-16 units. */
export function nativeMaxLength(max: number | undefined): number | undefined {
  return max === undefined ? undefined : max * 2;
}

type Target = Pick<EventTarget, "addEventListener" | "removeEventListener">;

/**
 * An AbortSignal that fires when `signal` fires or when the page navigates back or forward (`popstate`).
 * Call `dispose` when the dialog is done.
 */
export function abortOnHistoryNavigation(
  signal: AbortSignal | undefined,
  target: Target | undefined = typeof window === "undefined" ? undefined : window,
): { signal: AbortSignal; dispose: () => void } {
  const controller = new AbortController();
  const abort = () => controller.abort();
  if (signal?.aborted) {
    controller.abort();
  }
  signal?.addEventListener("abort", abort, { once: true });
  target?.addEventListener("popstate", abort);
  return {
    signal: controller.signal,
    dispose: () => {
      signal?.removeEventListener("abort", abort);
      target?.removeEventListener("popstate", abort);
    },
  };
}
