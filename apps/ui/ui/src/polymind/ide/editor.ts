// POLYMIND: CodeMirror 6 editors of the Code view. This module is imported lazily (dynamic import), so CodeMirror's
// search + merge packages and the language packs stay out of the main bundle until the Code view is opened.
// All CodeMirror packages are MIT. Colours come from CSS variables, so the editors follow the app's light / dark theme.
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import {
  bracketMatching,
  foldGutter,
  foldKeymap,
  indentOnInput,
  indentUnit,
  syntaxHighlighting,
} from "@codemirror/language";
import { MergeView, acceptChunk, getChunks, goToNextChunk, goToPreviousChunk, rejectChunk, unifiedMergeView } from "@codemirror/merge";
import { gotoLine, highlightSelectionMatches, openSearchPanel, search, searchKeymap } from "@codemirror/search";
import { Compartment, EditorState, type Extension } from "@codemirror/state";
import {
  EditorView,
  drawSelection,
  dropCursor,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightSpecialChars,
  keymap,
  lineNumbers,
  rectangularSelection,
} from "@codemirror/view";
import { classHighlighter } from "@lezer/highlight";
import { loadCodeLanguage } from "../../components/code-language.ts";
import { createRejectUndos } from "./reject-undo.ts";

export type CursorInfo = { line: number; col: number; selectedChars: number; selectedLines: number };
export type SelectionInfo = { startLine: number; endLine: number; text: string };

export type EditorSettings = { fontSize: number; wrap: boolean };

export type EditorLabels = {
  accept: string;
  reject: string;
  revertChunk: string;
  /** Texts of the search panel (CodeMirror phrases). */
  phrases: Record<string, string>;
};

const theme = EditorView.theme({
  "&": {
    height: "100%",
    backgroundColor: "var(--bg)",
    color: "var(--text-strong)",
    fontSize: "var(--ide-font-size, 13px)",
  },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.55", overflow: "auto" },
  ".cm-content": { caretColor: "var(--accent)", padding: "6px 0" },
  ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--accent)" },
  ".cm-gutters": {
    backgroundColor: "var(--bg-accent)",
    color: "var(--muted)",
    border: "none",
    borderRight: "1px solid var(--border)",
  },
  ".cm-activeLine": { backgroundColor: "color-mix(in srgb, var(--accent) 6%, transparent)" },
  ".cm-activeLineGutter": { backgroundColor: "color-mix(in srgb, var(--accent) 10%, transparent)", color: "var(--text-strong)" },
  "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection": {
    backgroundColor: "color-mix(in srgb, var(--accent) 28%, transparent)",
  },
  ".cm-selectionMatch": { backgroundColor: "color-mix(in srgb, var(--warn) 22%, transparent)" },
  ".cm-searchMatch": { backgroundColor: "color-mix(in srgb, var(--warn) 35%, transparent)", outline: "1px solid var(--warn)" },
  ".cm-searchMatch.cm-searchMatch-selected": { backgroundColor: "color-mix(in srgb, var(--accent) 40%, transparent)" },
  ".cm-matchingBracket": { backgroundColor: "color-mix(in srgb, var(--accent) 25%, transparent)", outline: "none" },
  ".cm-foldPlaceholder": { backgroundColor: "var(--bg-hover)", border: "none", color: "var(--muted)" },
  ".cm-panels": { backgroundColor: "var(--bg-elevated)", color: "var(--text)", borderColor: "var(--border)" },
  ".cm-panels.cm-panels-top": { borderBottom: "1px solid var(--border)" },
  ".cm-panel.cm-search": { padding: "6px 8px", display: "flex", flexWrap: "wrap", alignItems: "center", gap: "4px" },
  ".cm-panel.cm-search input, .cm-panel.cm-search button": { fontSize: "12px", margin: 0 },
  ".cm-panel.cm-search input": {
    backgroundColor: "var(--bg)",
    color: "var(--text-strong)",
    border: "1px solid var(--border-strong)",
    borderRadius: "6px",
    padding: "3px 6px",
  },
  ".cm-panel.cm-search button": {
    backgroundColor: "var(--bg-hover)",
    color: "var(--text-strong)",
    border: "1px solid var(--border-strong)",
    borderRadius: "6px",
    padding: "3px 8px",
    backgroundImage: "none",
    cursor: "pointer",
  },
  ".cm-panel.cm-search label": { fontSize: "12px", color: "var(--muted-strong)" },
  ".cm-panel.cm-search [name=close]": { color: "var(--muted)" },
  ".cm-tooltip": { backgroundColor: "var(--bg-elevated)", border: "1px solid var(--border-strong)", color: "var(--text)" },
  // merge view
  ".cm-changedLine": { backgroundColor: "color-mix(in srgb, var(--ok) 11%, transparent)" },
  ".cm-deletedChunk": { backgroundColor: "color-mix(in srgb, var(--danger) 9%, transparent)", paddingLeft: "6px" },
  ".cm-deletedChunk .cm-chunkButtons": { position: "absolute", insetInlineEnd: "8px", insetBlockStart: "2px" },
  ".cm-chunkButtons button": {
    fontSize: "11px",
    padding: "1px 8px",
    marginInlineStart: "4px",
    borderRadius: "6px",
    border: "1px solid var(--border-strong)",
    cursor: "pointer",
    backgroundColor: "var(--bg-elevated)",
    color: "var(--text-strong)",
  },
  ".cm-chunkButtons button[name=accept]": { borderColor: "color-mix(in srgb, var(--ok) 55%, transparent)", color: "var(--ok)" },
  ".cm-chunkButtons button[name=reject]": { borderColor: "color-mix(in srgb, var(--danger) 55%, transparent)", color: "var(--danger)" },
  ".cm-insertedLine, .cm-insertedLine .cm-changedText": { backgroundColor: "color-mix(in srgb, var(--ok) 11%, transparent)" },
  ".cm-changedText": { backgroundColor: "color-mix(in srgb, var(--ok) 30%, transparent)" },
  ".cm-deletedLine .cm-changedText, .cm-deletedChunk .cm-changedText": {
    backgroundColor: "color-mix(in srgb, var(--danger) 30%, transparent)",
  },
  ".cm-changeGutter": { width: "3px", paddingLeft: "1px" },
  ".cm-collapsedLines": { backgroundColor: "var(--bg-hover)", color: "var(--muted)", fontSize: "11px", padding: "2px 8px" },
  ".cm-mergeSpacer": { backgroundColor: "var(--bg-accent)" },
  ".cm-merge-revert": { width: "1.6em", flexGrow: 0, flexShrink: 0, position: "relative" },
  ".cm-merge-revert button": {
    position: "absolute",
    inset: "0 auto auto 0",
    border: "1px solid var(--border-strong)",
    borderRadius: "6px",
    backgroundColor: "var(--bg-elevated)",
    color: "var(--danger)",
    cursor: "pointer",
    fontSize: "11px",
  },
});

function isDarkNow(): boolean {
  return document.documentElement.dataset.themeMode === "dark" || document.documentElement.dataset.theme === "dark";
}

/** Keeps `EditorView.darkTheme` in step with the app theme (the CSS variables do the colours). */
function themeTracker() {
  const comp = new Compartment();
  const attach = (view: EditorView) => {
    const apply = () => view.dispatch({ effects: comp.reconfigure(EditorView.darkTheme.of(isDarkNow())) });
    const obs = new MutationObserver(apply);
    obs.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "data-theme-mode"] });
    return () => obs.disconnect();
  };
  return { extension: comp.of(EditorView.darkTheme.of(isDarkNow())), attach };
}

function baseExtensions(settings: EditorSettings, labels: EditorLabels): { exts: Extension[]; wrap: Compartment; ro: Compartment; lang: Compartment } {
  const wrap = new Compartment();
  const ro = new Compartment();
  const lang = new Compartment();
  const exts: Extension[] = [
    lineNumbers(),
    highlightActiveLineGutter(),
    highlightSpecialChars(),
    history(),
    foldGutter(),
    drawSelection(),
    dropCursor(),
    indentOnInput(),
    indentUnit.of("  "),
    bracketMatching(),
    rectangularSelection(),
    highlightActiveLine(),
    highlightSelectionMatches(),
    syntaxHighlighting(classHighlighter),
    search({ top: true }),
    EditorState.phrases.of(labels.phrases),
    theme,
    wrap.of(settings.wrap ? EditorView.lineWrapping : []),
    ro.of([]),
    lang.of([]),
  ];
  return { exts, wrap, ro, lang };
}

function readOnlyExt(readOnly: boolean): Extension {
  return [EditorState.readOnly.of(readOnly), EditorView.editable.of(!readOnly)];
}

async function applyLanguage(view: EditorView, lang: Compartment, path: string, isAlive: () => boolean) {
  const support = await loadCodeLanguage(path);
  if (support && isAlive()) {
    view.dispatch({ effects: lang.reconfigure(support) });
  }
}

function cursorInfo(state: EditorState): CursorInfo {
  const head = state.selection.main;
  const line = state.doc.lineAt(head.head);
  const from = Math.min(head.from, head.to);
  const to = Math.max(head.from, head.to);
  return {
    line: line.number,
    col: head.head - line.from + 1,
    selectedChars: to - from,
    selectedLines: to === from ? 0 : state.doc.lineAt(to).number - state.doc.lineAt(from).number + 1,
  };
}

export function selectionOf(view: EditorView): SelectionInfo | null {
  const sel = view.state.selection.main;
  if (sel.empty) {
    return null;
  }
  const startLine = view.state.doc.lineAt(sel.from).number;
  const endLine = view.state.doc.lineAt(sel.to).number;
  return { startLine, endLine, text: view.state.sliceDoc(sel.from, sel.to) };
}

// ------------------------------------------------------------------------------------------ text editor

export type TextEditorOptions = {
  parent: HTMLElement;
  doc: string;
  path: string;
  readOnly: boolean;
  settings: EditorSettings;
  labels: EditorLabels;
  onChange: (doc: { length: number; toString(): string }) => void;
  onSave: () => void;
  onCursor: (info: CursorInfo) => void;
  onSelection: (sel: SelectionInfo | null) => void;
  onQuickOpen?: () => void;
};

export type TextEditor = {
  view: EditorView;
  getText(): string;
  setText(text: string): void;
  focus(): void;
  goto(line: number, col?: number): void;
  setSettings(s: EditorSettings): void;
  setReadOnly(b: boolean): void;
  openSearch(): void;
  openGoto(): void;
  selection(): SelectionInfo | null;
  destroy(): void;
};

export function createTextEditor(o: TextEditorOptions): TextEditor {
  const { exts, wrap, ro, lang } = baseExtensions(o.settings, o.labels);
  const tracker = themeTracker();
  let alive = true;
  const view = new EditorView({
    parent: o.parent,
    state: EditorState.create({
      doc: o.doc,
      extensions: [
        exts,
        tracker.extension,
        keymap.of([
          {
            key: "Mod-s",
            preventDefault: true,
            run: () => {
              o.onSave();
              return true;
            },
          },
          {
            key: "Mod-p",
            preventDefault: true,
            run: () => {
              o.onQuickOpen?.();
              return Boolean(o.onQuickOpen);
            },
          },
          { key: "Ctrl-g", preventDefault: true, run: gotoLine },
          indentWithTab,
          ...searchKeymap,
          ...foldKeymap,
          ...historyKeymap,
          ...defaultKeymap,
        ]),
        EditorView.updateListener.of((u) => {
          if (u.docChanged) {
            o.onChange(u.state.doc);
          }
          if (u.selectionSet || u.docChanged) {
            o.onCursor(cursorInfo(u.state));
            o.onSelection(selectionOf(u.view));
          }
        }),
      ],
    }),
  });
  view.dispatch({ effects: ro.reconfigure(readOnlyExt(o.readOnly)) });
  const stopTheme = tracker.attach(view);
  void applyLanguage(view, lang, o.path, () => alive);
  o.onCursor(cursorInfo(view.state));
  return {
    view,
    getText: () => view.state.doc.toString(),
    setText(text) {
      // A reload from disk (the agent changed the file) replaces the whole text: keep the caret on its line and
      // column and the scroll position, instead of jumping to the top on every change.
      const state = view.state;
      if (text === state.doc.toString()) {
        return;
      }
      const head = state.selection.main.head;
      const at = state.doc.lineAt(head);
      const top = view.scrollDOM.scrollTop;
      view.dispatch({ changes: { from: 0, to: state.doc.length, insert: text } });
      const doc = view.state.doc;
      const line = doc.line(Math.min(at.number, doc.lines));
      view.dispatch({ selection: { anchor: Math.min(line.from + (head - at.from), line.to) } });
      view.scrollDOM.scrollTop = top;
    },
    focus: () => view.focus(),
    goto(line, col = 1) {
      const doc = view.state.doc;
      const ln = doc.line(Math.min(Math.max(line, 1), doc.lines));
      const pos = Math.min(ln.from + Math.max(col - 1, 0), ln.to);
      view.dispatch({ selection: { anchor: pos }, effects: EditorView.scrollIntoView(pos, { y: "center" }) });
      view.focus();
    },
    setSettings(s) {
      view.dispatch({ effects: wrap.reconfigure(s.wrap ? EditorView.lineWrapping : []) });
      view.dom.style.setProperty("--ide-font-size", `${s.fontSize}px`);
    },
    setReadOnly(b) {
      view.dispatch({ effects: ro.reconfigure(readOnlyExt(b)) });
    },
    openSearch: () => void openSearchPanel(view),
    openGoto: () => void gotoLine(view),
    selection: () => selectionOf(view),
    destroy() {
      alive = false;
      stopTheme();
      view.destroy();
    },
  };
}

// ------------------------------------------------------------------------------------------- diff editors

export type DiffEditorOptions = {
  parent: HTMLElement;
  /** The file before the agent's change. */
  original: string;
  /** The file now (editable; rejecting a chunk edits it). */
  doc: string;
  path: string;
  mode: "unified" | "split";
  readOnly: boolean;
  settings: EditorSettings;
  labels: EditorLabels;
  onChange: (doc: { length: number; toString(): string }) => void;
  onSave: () => void;
  onSelection: (sel: SelectionInfo | null) => void;
  /** Number of changed chunks that are still pending (changes after Accept / Reject). */
  onChunks: (pending: number) => void;
  /** One change was rejected: the text before and after it. `undo` puts it back while this editor is open. */
  onReject?: (rejected: { before: string; after: string; undo: () => boolean }) => void;
};

export type DiffEditor = {
  getText(): string;
  setText(text: string): void;
  next(): void;
  prev(): void;
  /** Accept every chunk (unified view only; the split view has nothing to accept). */
  acceptAll(): void;
  rejectAll(): void;
  setSettings(s: EditorSettings): void;
  selection(): SelectionInfo | null;
  pending(): number;
  destroy(): void;
};

function pendingChunks(state: EditorState): number {
  return getChunks(state)?.chunks.length ?? 0;
}

function button(name: string, label: string, onClick: (e: MouseEvent) => void): HTMLElement {
  const b = document.createElement("button");
  b.type = "button";
  b.name = name;
  b.textContent = label;
  b.addEventListener("mousedown", onClick);
  return b;
}

export function createDiffEditor(o: DiffEditorOptions): DiffEditor {
  let alive = true;
  const tracker = themeTracker();
  let live: EditorView | undefined;
  let texts = { before: "", after: "" };
  const undos = createRejectUndos(
    (changes) => live?.dispatch({ changes }),
    (undo) => o.onReject?.({ ...texts, undo }),
  );
  const trackRejects = EditorView.updateListener.of((u) => {
    live = u.view;
    texts = { before: "", after: "" };
    if (u.transactions.some((t) => t.docChanged && t.isUserEvent("revert"))) {
      texts = { before: u.startState.doc.toString(), after: u.state.doc.toString() };
    }
    undos.track(u);
  });
  const saveKeys = keymap.of([
    {
      key: "Mod-s",
      preventDefault: true,
      run: () => {
        o.onSave();
        return true;
      },
    },
    { key: "Alt-ArrowDown", run: goToNextChunk },
    { key: "Alt-ArrowUp", run: goToPreviousChunk },
    ...searchKeymap,
    ...historyKeymap,
    ...defaultKeymap,
  ]);

  if (o.mode === "unified") {
    const { exts, wrap, ro, lang } = baseExtensions(o.settings, o.labels);
    const view = new EditorView({
      parent: o.parent,
      state: EditorState.create({
        doc: o.doc,
        extensions: [
          exts,
          tracker.extension,
          saveKeys,
          trackRejects,
          unifiedMergeView({
            original: o.original,
            gutter: true,
            highlightChanges: true,
            syntaxHighlightDeletions: true,
            collapseUnchanged: { margin: 3, minSize: 6 },
            mergeControls: o.readOnly
              ? false
              : (type, action) => button(type, type === "accept" ? o.labels.accept : o.labels.reject, action),
          }),
          EditorView.updateListener.of((u) => {
            if (u.docChanged) {
              o.onChange(u.state.doc);
            }
            if (u.selectionSet) {
              o.onSelection(selectionOf(u.view));
            }
            if (u.docChanged || u.transactions.length) {
              o.onChunks(pendingChunks(u.state));
            }
          }),
        ],
      }),
    });
    view.dispatch({ effects: [ro.reconfigure(readOnlyExt(o.readOnly))] });
    const stopTheme = tracker.attach(view);
    void applyLanguage(view, lang, o.path, () => alive);
    o.onChunks(pendingChunks(view.state));
    return {
      getText: () => view.state.doc.toString(),
      setText: (text) => view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } }),
      next: () => void goToNextChunk(view),
      prev: () => void goToPreviousChunk(view),
      acceptAll() {
        for (let guard = 0; guard < 2000; guard++) {
          const chunks = getChunks(view.state);
          if (!chunks || chunks.chunks.length === 0) {
            break;
          }
          if (!acceptChunk(view, chunks.chunks[0]?.fromB)) {
            break;
          }
        }
      },
      rejectAll() {
        for (let guard = 0; guard < 2000; guard++) {
          const chunks = getChunks(view.state);
          if (!chunks || chunks.chunks.length === 0) {
            break;
          }
          if (!rejectChunk(view, chunks.chunks[0]?.fromB)) {
            break;
          }
        }
      },
      setSettings(s) {
        view.dispatch({ effects: wrap.reconfigure(s.wrap ? EditorView.lineWrapping : []) });
        view.dom.style.setProperty("--ide-font-size", `${s.fontSize}px`);
      },
      selection: () => selectionOf(view),
      pending: () => pendingChunks(view.state),
      destroy() {
        alive = false;
        undos.close();
        stopTheme();
        view.destroy();
      },
    };
  }

  // side by side: left = before (read only), right = now (editable); the button between them reverts a chunk
  const aLang = new Compartment();
  const bLang = new Compartment();
  const aRo = new Compartment();
  const bRo = new Compartment();
  const aWrap = new Compartment();
  const bWrap = new Compartment();
  const mk = (doc: string, lang: Compartment, ro: Compartment, wrapC: Compartment, readOnly: boolean, listen: boolean) => {
    const { exts } = baseExtensions(o.settings, o.labels);
    return {
      doc,
      extensions: [
        exts,
        tracker.extension,
        saveKeys,
        lang.of([]),
        ro.of(readOnlyExt(readOnly)),
        wrapC.of(o.settings.wrap ? EditorView.lineWrapping : []),
        listen ? trackRejects : [],
        listen
          ? EditorView.updateListener.of((u) => {
              if (u.docChanged) {
                o.onChange(u.state.doc);
              }
              if (u.selectionSet) {
                o.onSelection(selectionOf(u.view));
              }
              if (u.docChanged || u.transactions.length) {
                o.onChunks(mergeView.chunks?.length ?? 0);
              }
            })
          : [],
      ],
    };
  };
  const mergeView: MergeView = new MergeView({
    parent: o.parent,
    a: mk(o.original, aLang, aRo, aWrap, true, false),
    b: mk(o.doc, bLang, bRo, bWrap, o.readOnly, true),
    revertControls: o.readOnly ? undefined : "a-to-b",
    renderRevertControl: () => {
      const b = document.createElement("button");
      b.type = "button";
      b.title = o.labels.revertChunk;
      b.textContent = "\u21A9";
      return b;
    },
    highlightChanges: true,
    gutter: true,
    collapseUnchanged: { margin: 3, minSize: 6 },
  });
  const stopTheme = tracker.attach(mergeView.b);
  void applyLanguage(mergeView.a, aLang, o.path, () => alive);
  void applyLanguage(mergeView.b, bLang, o.path, () => alive);
  o.onChunks(mergeView.chunks?.length ?? 0);
  return {
    getText: () => mergeView.b.state.doc.toString(),
    setText: (text) => mergeView.b.dispatch({ changes: { from: 0, to: mergeView.b.state.doc.length, insert: text } }),
    next: () => void goToNextChunk(mergeView.b),
    prev: () => void goToPreviousChunk(mergeView.b),
    acceptAll() {},
    rejectAll() {
      mergeView.b.dispatch({ changes: { from: 0, to: mergeView.b.state.doc.length, insert: o.original } });
    },
    setSettings(s) {
      const effects = (c: Compartment) => c.reconfigure(s.wrap ? EditorView.lineWrapping : []);
      mergeView.a.dispatch({ effects: effects(aWrap) });
      mergeView.b.dispatch({ effects: effects(bWrap) });
      o.parent.style.setProperty("--ide-font-size", `${s.fontSize}px`);
    },
    selection: () => selectionOf(mergeView.b),
    pending: () => mergeView.chunks?.length ?? 0,
    destroy() {
      alive = false;
      undos.close();
      stopTheme();
      mergeView.destroy();
    },
  };
}
