// POLYMIND: shell. Arrow keys in the rail's Pages menu. The menu is a list of links, each with a Pin button next to
// it; Tab stopped on every Pin button and ArrowDown did nothing. Arrow keys now move between the page links only
// (Home / End jump to the first / last), and ArrowDown / ArrowUp on the Pages button open the menu at the first / last
// link.

/** Index to focus after `key`, or null when the key does not move. -1 means "nothing focused yet". */
export function nextMenuIndex(key: string, index: number, count: number): number | null {
  if (count <= 0) {
    return null;
  }
  switch (key) {
    case "ArrowDown":
      return index < 0 ? 0 : (index + 1) % count;
    case "ArrowUp":
      return index < 0 ? count - 1 : (index - 1 + count) % count;
    case "Home":
      return 0;
    case "End":
      return count - 1;
    default:
      return null;
  }
}

/** The page links of the menu, in order. */
export const PAGES_MENU_ITEMS = "a[href]";

type ItemLike = { focus(options?: FocusOptions): void };
type ContainerLike = { querySelectorAll(selector: string): ArrayLike<ItemLike> };

/** Moves focus inside `container` for an arrow / Home / End key. Returns true when the key was used. */
export function moveMenuFocus(container: ContainerLike, key: string, active: unknown): boolean {
  const items = Array.from(container.querySelectorAll(PAGES_MENU_ITEMS));
  const next = nextMenuIndex(key, items.indexOf(active as ItemLike), items.length);
  if (next === null) {
    return false;
  }
  items[next]?.focus();
  return true;
}

/**
 * Focuses the first (ArrowDown) or last (ArrowUp) link once the menu has rendered. The menu is lazy, so its links
 * may appear a few frames after it opens.
 */
export function focusMenuEdge(
  findContainer: () => ContainerLike | null | undefined,
  key: "ArrowDown" | "ArrowUp",
  schedule: (fn: () => void) => unknown = (fn) => requestAnimationFrame(fn),
  maxFrames = 20,
): void {
  let frames = 0;
  const attempt = () => {
    const container = findContainer();
    if (container && Array.from(container.querySelectorAll(PAGES_MENU_ITEMS)).length > 0) {
      moveMenuFocus(container, key, null);
      return;
    }
    if (frames < maxFrames) {
      frames += 1;
      schedule(attempt);
    }
  };
  schedule(attempt);
}
