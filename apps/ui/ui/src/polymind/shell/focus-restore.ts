// POLYMIND: shell
// Closing the 375 px navigation drawer with Esc tried to focus the hamburger in the same frame in which <main> (which
// holds the hamburger) was still `inert`. `focus()` on an inert element does nothing, so focus fell to <body>.
// `focusWhenInteractive` waits (a few frames at most) until the target is no longer inside an inert subtree.

type Schedule = (fn: () => void) => unknown;

/** True when `el` or one of its ancestors is inert (focus() on it would be ignored). */
export function insideInert(el: Element): boolean {
  return el.closest("[inert]") !== null;
}

/**
 * Focuses `pick()` once it is outside every inert subtree, trying again on each of the next `maxFrames` frames.
 * After the last frame it focuses anyway (the caller's fallback decides what happens then).
 */
export function focusWhenInteractive(
  pick: () => HTMLElement | null | undefined,
  focus: (el: HTMLElement) => void,
  schedule: Schedule = (fn) => requestAnimationFrame(fn),
  maxFrames = 8,
): void {
  let frames = 0;
  const attempt = () => {
    const el = pick();
    if (!el) {
      return;
    }
    if (insideInert(el) && frames < maxFrames) {
      frames += 1;
      schedule(attempt);
      return;
    }
    focus(el);
  };
  schedule(attempt);
}
