// POLYMIND: Code view > review of what the agent wrote: side-by-side / unified diff of one file with hunk-level
// Accept / Reject (rejecting edits the file on disk, after a checkpoint), Revert file, Mark reviewed, ask the agent.
// The "merge" variant resolves a file the agent changed while the user had unsaved edits.
import { createEffect, createMemo, createSignal, Match, onSettled, Show, Switch } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { errorCode, errorText } from "./api.ts";
import type { DiffEditor } from "./editor.ts";
import { askAgent } from "./handoff.ts";
import { showErrorToast } from "./error-toast.ts";
import { pi } from "./i18n.ts";
import { editorLabels } from "./labels.ts";
import { basename, countDiffLines, lineDiffCounts } from "./logic.ts";
import type { IdeStore, IdeTab, Rejected } from "./store.ts";

type Loaded = {
  base: string;
  current: string | null;
  hash: string | null;
  note?: "truncated" | "binary" | "mismatch" | "large";
  /** The unified git diff (git source only), shown when the two texts cannot be. */
  diff?: string;
};

const MODE_KEY = "polymind.ide.diffMode";

export function DiffPane(props: { store: IdeStore; tab: IdeTab }) {
  const s = props.store;
  const tab = props.tab;
  const path = tab.path;
  const isMerge = tab.kind === "merge";
  const source = tab.kind === "diff" ? tab.source : "session";
  const [mode, setMode] = createSignal<"split" | "unified">(
    (typeof localStorage !== "undefined" && (localStorage.getItem(MODE_KEY) as "split" | "unified" | null)) ||
      // two columns of ~170 px cut the code off on a phone-width screen
      (typeof window !== "undefined" && window.innerWidth < 700 ? "unified" : "split"),
  );
  const [loaded, setLoaded] = createSignal<Loaded | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [pending, setPending] = createSignal(0);
  const [selection, setSelection] = createSignal<{ startLine: number; endLine: number; text: string } | null>(null);
  const [saving, setSaving] = createSignal(false);
  const [conflict, setConflict] = createSignal(false);
  const [buildTick, setBuildTick] = createSignal(0);
  const [savedAt, setSavedAt] = createSignal(false);
  let host: HTMLDivElement | undefined;
  let editor: DiffEditor | undefined;
  let hash: string | null = null;
  let checkpointed = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let building = false;
  /** A write is running (a plain flag: a signal read in the same tick would still show the old value). */
  let writing = false;
  /** An edit made while a write was running: written as soon as that write is done. */
  let flushAgain = false;

  const change = () => (source === "session" ? s.changes()?.files.find((f) => f.path === path) : undefined);
  const gitFile = () => s.git().files.find((f) => f.path === path);
  // the chat's change list carries its counts; a git change is counted from the two texts shown
  const counts = createMemo(() => {
    const c = change();
    if (c) {
      return { additions: c.additions, deletions: c.deletions };
    }
    const l = loaded();
    return l && !l.note && l.current !== null ? lineDiffCounts(l.base, l.current) : null;
  });
  /** The disk hash the store last saw for this file (session changes or an open git diff), if any. */
  const diskHash = () => (source === "git" ? s.gitHashes()[path] : s.hashes()[path]);
  const reviewed = () => s.isReviewed(path, diskHash() ?? hash ?? undefined);

  async function load() {
    setError(null);
    try {
      if (isMerge) {
        const disk = await s.diskText(path);
        const mine = s.editors.get(`file:${path}`)?.getText() ?? s.files()[path]?.saved ?? "";
        if (!disk) {
          setError(pi("merge.unreadable"));
          return;
        }
        hash = disk.hash;
        setLoaded({ base: disk.text, current: mine, hash: disk.hash });
        setBuildTick((n) => n + 1);
        return;
      }
      const r = await s.baseOf(path, source);
      hash = r.currentHash;
      setLoaded({ base: r.base, current: r.current, hash: r.currentHash, note: r.note, diff: r.diff });
      setBuildTick((n) => n + 1);
    } catch (e) {
      setError(errorText(e));
    }
  }

  async function build() {
    const l = loaded();
    if (!l || !host || building || l.note || l.current === null) {
      return;
    }
    building = true;
    try {
      const mod = await import("./editor.ts");
      const keep = editor?.getText();
      editor?.destroy();
      host.replaceChildren();
      editor = mod.createDiffEditor({
        parent: host,
        original: l.base,
        doc: keep ?? l.current,
        path,
        mode: mode(),
        readOnly: false,
        settings: s.settings(),
        labels: editorLabels(),
        onChange: () => schedule(),
        onSave: () => void flush(),
        onSelection: setSelection,
        onChunks: setPending,
        // the change left the file already (or is about to): the toast is the way back. A merge is only saved by its button.
        ...(isMerge ? {} : { onReject: (rejected: Rejected) => s.offerRejectUndo(path, rejected) }),
      });
      // the font size only reaches an editor through setSettings (wrap is already part of its extensions)
      editor.setSettings(s.settings());
    } finally {
      building = false;
    }
  }

  function schedule() {
    if (isMerge) {
      return;
    }
    setSavedAt(false);
    if (timer) {
      clearTimeout(timer);
    }
    timer = setTimeout(() => void flush(), 500);
  }

  async function flush() {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    if (!editor || hash === null) {
      return;
    }
    if (writing) {
      // never drop it: the running write ends with another one
      flushAgain = true;
      return;
    }
    const text = editor.getText();
    if (!isMerge && text === (loaded()?.current ?? null)) {
      return;
    }
    writing = true;
    let failed = false;
    setSaving(true);
    try {
      if (!isMerge && !checkpointed) {
        checkpointed = true;
        await s.checkpointBefore("ide: before review edit");
      }
      const r = await s.call<{ hash: string }>("polymind.ide.file.write", { path, content: text, expectedHash: hash });
      hash = r.hash;
      setConflict(false);
      setSavedAt(true);
      setLoaded((l) => (l ? { ...l, current: text, hash: r.hash } : l));
      if (isMerge) {
        const fileEditor = s.editors.get(`file:${path}`);
        fileEditor?.setText(text);
        const read = await s.call<import("./api.ts").FileRead>("polymind.ide.file.read", { path });
        s.patchFile(path, { read, saved: read.content ?? text, dirty: false, conflict: null });
        await s.closeTab(tab.id, true);
        s.activate(`file:${path}`);
      }
      void s.loadChanges();
      void s.refreshTree();
    } catch (e) {
      failed = true;
      if (errorCode(e).code === "CONFLICT") {
        setConflict(true);
      } else {
        showErrorToast("save.failed", e);
      }
    } finally {
      writing = false;
      setSaving(false);
      if (flushAgain) {
        flushAgain = false;
        // after a failure the banner / toast asks the user first (no write loop)
        if (editor && !failed) {
          void flush();
        }
      }
    }
  }

  async function reload() {
    setConflict(false);
    editor?.destroy();
    editor = undefined;
    await load();
    await build();
  }

  createEffect(
    () => [buildTick(), mode()] as const,
    () => {
      queueMicrotask(() => void build());
    },
  );
  // The file changed on disk again while this review is open (the agent, the terminal, another window): show the new
  // state (never while the user is typing).
  createEffect(
    () => diskHash(),
    (h) => {
      if (!isMerge && h && hash && h !== hash && !timer && !saving()) {
        void reload();
      }
    },
  );
  // Editor settings changed in the toolbar: the store only updates the text editors, so follow them here.
  createEffect(
    () => s.settings(),
    (next) => {
      editor?.setSettings(next);
    },
  );
  onSettled(() => {
    void load();
    return () => {
      // closing the tab right after an edit (or a Reject) must not drop it: write it now (the text is read at once)
      if (timer) {
        void flush();
      }
      editor?.destroy();
    };
  });

  const switchMode = (m: "split" | "unified") => {
    setMode(m);
    try {
      localStorage.setItem(MODE_KEY, m);
    } catch {
      // best effort
    }
  };

  const revert = () => {
    const l = loaded();
    // Cancel keeps the tab; only a real revert closes it
    void s.revertFile(path, source, source === "git" ? gitFile()?.status : change()?.status, l?.base).then((done) => {
      if (done) {
        void s.closeTab(tab.id, true);
      }
    });
  };
  const untracked = () => source === "git" && gitFile()?.status === "?";

  const toggleReviewed = async () => {
    const h = diskHash() ?? hash;
    if (reviewed()) {
      await s.setReviewed(path, null);
    } else if (h) {
      await s.setReviewed(path, h);
    }
  };

  const ask = () => {
    const sel = selection();
    if (sel) {
      void askAgent(s, { path, ...sel });
    }
  };

  return (
    <div class="ide-diffpane">
      <div class="ide-diffbar">
        <span class="ide-diffbar__name" title={path}>
          <Icon name={isMerge ? "fileDiff" : "diff"} /> {basename(path)}
        </span>
        <Show when={!isMerge && counts()}>
          <span class="ide-diffbar__counts">
            <span class="ide-add">+{counts()!.additions}</span> <span class="ide-del">-{counts()!.deletions}</span>
          </span>
        </Show>
        <span class="ide-diffbar__fill" />
        <Show when={!isMerge && gitFile() && source === "session"}>
          <span class="ide-tag">git {gitFile()?.status === "?" ? "U" : gitFile()?.status}</span>
        </Show>
        <span class="ide-diffbar__state">
          <Show when={saving()}>{pi("review.saving")}</Show>
          <Show when={!saving() && savedAt()}>{pi("review.saved")}</Show>
          <Show when={!saving() && !savedAt() && pending() > 0}>{pending() === 1 ? pi("review.pendingOne") : pi("review.pending", { n: pending() })}</Show>
          <Show when={!saving() && !savedAt() && pending() === 0 && loaded() && !loaded()?.note && loaded()?.current !== null}>{pi("review.noneLeft")}</Show>
        </span>
        <button type="button" class="ide-iconbtn" title={pi("review.prev")} onClick={() => editor?.prev()}>
          <Icon name="arrowUp" />
        </button>
        <button type="button" class="ide-iconbtn" title={pi("review.next")} onClick={() => editor?.next()}>
          <Icon name="arrowDown" />
        </button>
        <Show when={!loaded()?.note && loaded()?.current !== null}>
        <div class="ide-seg" role="group" aria-label={pi("review.view")}>
          <button type="button" class={[mode() === "split" && "is-on"]} aria-pressed={(mode() === "split") ? "true" : "false"} onClick={() => void switchMode("split")}>
            {pi("review.split")}
          </button>
          <button type="button" class={[mode() === "unified" && "is-on"]} aria-pressed={(mode() === "unified") ? "true" : "false"} onClick={() => void switchMode("unified")}>
            {pi("review.unified")}
          </button>
        </div>
        </Show>
        <Show when={mode() === "unified" && !isMerge}>
          <button type="button" class="btn btn--sm" onClick={() => editor?.acceptAll()} disabled={pending() === 0}>
            {pi("review.acceptAll")}
          </button>
        </Show>
        <Show when={!isMerge}>
          <button type="button" class="btn btn--sm" onClick={() => void toggleReviewed()}>
            <Icon name="badgeCheck" /> {reviewed() ? pi("review.unmark") : pi("review.markReviewed")}
          </button>
          <button type="button" class="btn btn--sm ide-danger" onClick={revert}>
            {untracked() ? pi("review.deleteUntracked") : pi("review.revertFile")}
          </button>
        </Show>
        <Show when={isMerge}>
          <button type="button" class="btn btn--sm primary" onClick={() => void flush()}>
            {pi("merge.save")}
          </button>
        </Show>
        <Show when={selection() && s.sessionKey()}>
          <button type="button" class="btn btn--sm" onMouseDown={(e: MouseEvent) => e.preventDefault()} onClick={ask}>
            <Icon name="messageSquarePlus" /> {pi("ask.button")}
          </button>
        </Show>
      </div>
      <Show when={isMerge}>
        <div class="ide-banner ide-banner--info">{pi("merge.help")}</div>
      </Show>
      <Show when={conflict()}>
        <div class="ide-banner ide-banner--warn" role="alert">
          <strong>{pi("conflict.title")}</strong>
          <span class="ide-banner__actions">
            <button type="button" class="btn btn--sm" onClick={() => void reload()}>
              {pi("review.reload")}
            </button>
          </span>
        </div>
      </Show>
      <Switch>
        <Match when={error()}>
          <div class="ide-center ide-center--error">
            <p>{error()}</p>
            <button type="button" class="btn btn--sm" onClick={() => void reload()}>
              {pi("common.retry")}
            </button>
          </div>
        </Match>
        <Match when={!loaded()}>
          <div class="ide-center">{pi("common.loading")}</div>
        </Match>
        <Match when={loaded()?.note || loaded()?.current === null}>
          <RawDiff
            store={s}
            path={path}
            source={source}
            note={loaded()?.note ?? null}
            gitDiff={loaded()?.diff ?? ""}
            deleted={source === "git" ? gitFile()?.status === "D" : change()?.status === "deleted"}
            onRestore={revert}
          />
        </Match>
        <Match when={true}>
          <div class="ide-cm ide-cm--diff" ref={(el) => (host = el)} />
        </Match>
      </Switch>
    </div>
  );
}

/** The diff cannot be shown as two editors (cut by the server, binary, or the file is gone): show the text. */
function RawDiff(props: {
  store: IdeStore;
  path: string;
  source: "session" | "git";
  note: "truncated" | "binary" | "mismatch" | "large" | null;
  gitDiff: string;
  deleted: boolean;
  onRestore: () => void;
}) {
  const s = props.store;
  // the chat's change list carries the session diff; a git change brings the unified git diff (capped by the server)
  const diff = () => (props.source === "session" ? (s.changes()?.files.find((f) => f.path === props.path)?.diff ?? "") : props.note === "large" ? props.gitDiff : "");
  const lines = () => diff().split("\n");
  return (
    <div class="ide-rawdiff">
      <div class="ide-banner ide-banner--info">
        {props.deleted
          ? props.source === "git"
            ? pi("review.deletedGit")
            : pi("review.deleted")
          : props.note === "truncated"
            ? pi("review.truncated")
            : props.note === "large"
              ? pi("review.tooLargeGit")
              : props.source === "git"
              ? pi("review.binaryGit")
              : props.note === "binary"
                ? pi("review.binary")
                : pi("review.mismatch")}
        <Show when={props.deleted}>
          <button type="button" class="btn btn--sm" onClick={() => props.onRestore()}>
            {pi("review.restoreFile")}
          </button>
        </Show>
      </div>
      <Show when={diff()}>
        <pre class="ide-rawdiff__pre">
          {lines().map((l) => (
            <div class={l.startsWith("+") && !l.startsWith("+++") ? "ide-add" : l.startsWith("-") && !l.startsWith("---") ? "ide-del" : l.startsWith("@@") ? "ide-hunk" : ""}>{l || " "}</div>
          ))}
        </pre>
        <p class="ide-hint">{pi("review.rawCounts", { a: countDiffLines(diff()).additions, d: countDiffLines(diff()).deletions })}</p>
      </Show>
    </div>
  );
}
