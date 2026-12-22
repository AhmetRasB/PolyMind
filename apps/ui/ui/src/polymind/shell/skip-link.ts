// POLYMIND: shell
// "Skip to main content" was a plain `<a href="#control-ui-main">`. Following it changed the URL hash (a history entry,
// and the `#token=` fragment was replaced) and left focus on <body>, so the next Tab started from the top again.
// This handler keeps the URL as it is and moves focus to the target itself (`<main tabindex="-1">`).

/** Click handler of a skip link: focuses `target` without touching the URL. Returns true when focus moved. */
export function skipToTarget(event: Pick<Event, "preventDefault">, target: HTMLElement | null | undefined): boolean {
  if (!target) {
    return false;
  }
  event.preventDefault();
  if (!target.hasAttribute("tabindex")) {
    target.setAttribute("tabindex", "-1");
  }
  target.focus();
  return target.ownerDocument.activeElement === target;
}
