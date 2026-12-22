// POLYMIND: xterm.js (MIT) of the Code view's terminal. Imported lazily, so xterm and its CSS only load when the first
// terminal is opened. The shell itself runs on the server (portable-pty); this is only the screen and the keyboard.
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";

export type TermHandle = {
  write(bytes: Uint8Array): void;
  fit(): { cols: number; rows: number };
  focus(): void;
  dispose(): void;
  size(): { cols: number; rows: number };
  /** Follows the editor font size setting (and refits, which tells the shell its new size). */
  setFontSize(size: number): void;
};

function cssVar(el: HTMLElement, name: string, fallback: string): string {
  return getComputedStyle(el).getPropertyValue(name).trim() || fallback;
}

function themeFor(el: HTMLElement) {
  return {
    background: cssVar(el, "--bg", "#0e1015"),
    foreground: cssVar(el, "--text-strong", "#f4f4f5"),
    cursor: cssVar(el, "--accent", "#2dd4bf"),
    cursorAccent: cssVar(el, "--bg", "#0e1015"),
    selectionBackground: "rgba(45, 212, 191, 0.3)",
  };
}

export function createTerm(
  parent: HTMLElement,
  opts: { fontSize: number; inputLabel?: string; onData: (text: string) => void; onResize: (cols: number, rows: number) => void },
): TermHandle {
  const term = new Terminal({
    fontFamily: cssVar(parent, "--mono", "ui-monospace, Menlo, monospace"),
    fontSize: opts.fontSize,
    cursorBlink: true,
    allowProposedApi: false,
    scrollback: 5000,
    theme: themeFor(parent),
    convertEol: false,
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  term.open(parent);
  // xterm names its hidden input "Terminal input" in English: use the UI language
  if (opts.inputLabel) {
    term.textarea?.setAttribute("aria-label", opts.inputLabel);
  }
  const doFit = () => {
    try {
      fit.fit();
    } catch {
      // hidden or zero-size container: the next resize fits it
    }
    return { cols: term.cols, rows: term.rows };
  };
  doFit();
  term.onData(opts.onData);
  term.onResize(({ cols, rows }) => opts.onResize(cols, rows));
  const obs = new MutationObserver(() => {
    term.options.theme = themeFor(parent);
  });
  obs.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "data-theme-mode"] });
  return {
    write: (bytes) => term.write(bytes),
    fit: doFit,
    focus: () => term.focus(),
    size: () => ({ cols: term.cols, rows: term.rows }),
    setFontSize(size) {
      if (term.options.fontSize !== size) {
        term.options.fontSize = size;
        doFit();
      }
    },
    dispose() {
      obs.disconnect();
      term.dispose();
    },
  };
}
