// POLYMIND: state and actions of the Code view. One store per opened project (created inside the page component).
import { createSignal, flush, onSettled } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { copyToClipboard } from "../../lib/clipboard.ts";
import { showToast } from "../../lib/toast.ts";
import {
  errorCode,
  errorText,
  isGoneError,
  type ChangesResult,
  type CheckpointRow,
  type FileRead,
  type GitStatus,
  type IdeGateway,
  type OpenInApp,
  type RootInfo,
  type Target,
  type TreeEntry,
} from "./api.ts";
import { pi } from "./i18n.ts";
import { showErrorToast } from "./error-toast.ts";
import { ancestors, basename, dirname, diskAction, ideTabId, joinPath, movedPath, parseSideTab, parseTrashList, reverseApplyDiff, diffIsTruncated, type TrashItem } from "./logic.ts";
import type { TextEditor } from "./editor.ts";

/** One change rejected in the review: the text of the file before and after it, and the undo of the open editor. */
export type Rejected = { before: string; after: string; undo: () => boolean };

export type SideTab = "files" | "search" | "changes";
export type ChangeSource = "session" | "git";

export type IdeTab =
  | { id: string; kind: "file"; path: string }
  | { id: string; kind: "diff"; path: string; source: ChangeSource }
  | { id: string; kind: "merge"; path: string };

export type FileState = {
  path: string;
  loading: boolean;
  error: string | null;
  read: FileRead | null;
  /** Text as last read from / written to disk (LF line endings, no BOM). */
  saved: string;
  dirty: boolean;
  saving: boolean;
  /** The file on disk is not the one this tab was read from. */
  conflict: { currentHash: string; origin: "disk" | "save" } | null;
  /** Line to scroll to once the editor shows it. */
  goto: { line: number; nonce: number } | null;
  /** Unsaved editor text carried over when the tab is remounted (a rename moves the tab); the editor starts from it. */
  draft?: string;
};

export type IdeSettings = { fontSize: number; wrap: boolean };
const SETTINGS_KEY = "polymind.ide.settings";
export const DEFAULT_SETTINGS: IdeSettings = { fontSize: 13, wrap: false };

function loadSettings(): IdeSettings {
  try {
    const raw = JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "null") as Partial<IdeSettings> | null;
    return {
      fontSize: Math.min(24, Math.max(10, Number(raw?.fontSize) || DEFAULT_SETTINGS.fontSize)),
      wrap: raw?.wrap === true,
    };
  } catch {
    return { ...DEFAULT_SETTINGS };
  }
}

type DirState = { entries: TreeEntry[]; loading: boolean; error: string | null; truncated: boolean };

// Solid 2 batches writes by itself; `batch` only keeps the intent of the grouped updates visible.
const batch = (fn: () => void) => fn();

const sig = <T>(v: T) =>
  createSignal(v as never, { ownedWrite: true }) as unknown as [() => T, (next: T | ((prev: T) => T)) => void];

export type IdeStore = ReturnType<typeof createIdeStore>;

export function createIdeStore(gw: IdeGateway, initial: Target) {
  const [target] = sig<Target>(initial);
  const [root, setRoot] = sig<RootInfo | null>(null);
  const [rootError, setRootError] = sig<string | null>(null);
  const [settings, setSettingsSig] = sig<IdeSettings>(loadSettings());
  const [dirs, setDirs] = sig<Record<string, DirState>>({});
  const [expanded, setExpanded] = sig<ReadonlySet<string>>(new Set<string>());
  const [selectedPath, setSelectedPath] = sig<string | null>(null);
  const [git, setGit] = sig<GitStatus>({ isGit: false, branch: null, files: [] });
  const [tabs, setTabs] = sig<IdeTab[]>([]);
  const [activeId, setActiveId] = sig<string | null>(null);
  const [files, setFiles] = sig<Record<string, FileState>>({});
  const [sideTab, setSideTabSig] = sig<SideTab>("files");
  const [changes, setChanges] = sig<ChangesResult | null>(null);
  const [changesError, setChangesError] = sig<string | null>(null);
  const [changeSource, setChangeSource] = sig<ChangeSource>("session");
  const [sinceId, setSinceId] = sig<string | null>(null);
  const [hashes, setHashes] = sig<Record<string, string>>({});
  /** Disk hashes of the files open in git diff tabs (refreshed each tick), so an open git diff follows the disk. */
  const [gitHashes, setGitHashes] = sig<Record<string, string>>({});
  /** "Reviewed" marks (path -> file hash): per chat, or per project folder when the view has no chat. */
  const [reviewedMap, setReviewedMap] = sig<Record<string, string>>({});
  const [openIn, setOpenIn] = sig<OpenInApp[]>([]);
  const [allFiles, setAllFiles] = sig<string[]>([]);
  const [quickOpen, setQuickOpen] = sig(false);
  const [terminalOpen, setTerminalOpenSig] = sig(false);
  const [revealNonce, setRevealNonce] = sig(0);
  const [cursor, setCursor] = sig<{ line: number; col: number; selectedChars: number; selectedLines: number } | null>(null);

  /** Live editor instances by tab id (filled by the editor components, not reactive). */
  const editors = new Map<string, TextEditor>();
  let nonce = 1;

  const base = () => {
    const t = target();
    return t.sessionKey ? { sessionKey: t.sessionKey } : { projectId: t.projectId };
  };
  const call = <T,>(method: string, params: Record<string, unknown> = {}) => gw.call<T>(method, { ...base(), ...params });
  const sessionKey = () => root()?.sessionKey ?? target().sessionKey ?? null;

  const toast = (severity: "success" | "info" | "warning" | "error", message: string) =>
    void showToast({ severity, message });

  // ------------------------------------------------------------------------------------------ settings
  function setSettings(next: Partial<IdeSettings>) {
    const merged = { ...settings(), ...next };
    merged.fontSize = Math.min(24, Math.max(10, Math.round(merged.fontSize)));
    setSettingsSig(merged);
    try {
      localStorage.setItem(SETTINGS_KEY, JSON.stringify(merged));
    } catch {
      // best effort
    }
    for (const ed of editors.values()) {
      ed.setSettings(merged);
    }
  }

  // The terminal panel stays open across a reload or a reconnect (its shells live on in the server).
  const terminalKey = (r: string) => `polymind.ide.terminal.${r}`;
  // The side tab (Files, Search, Changes) of each project survives a reload too (S2-58).
  const sideKey = (r: string) => `polymind.ide.side.${r}`;
  function setSideTab(tab: SideTab) {
    setSideTabSig(tab);
    const r = root();
    if (r) {
      try {
        localStorage.setItem(sideKey(r.root), tab);
      } catch {
        // best effort
      }
    }
  }
  function setTerminalOpen(open: boolean) {
    setTerminalOpenSig(open);
    const r = root();
    if (r) {
      try {
        localStorage.setItem(terminalKey(r.root), open ? "1" : "0");
      } catch {
        // best effort
      }
    }
  }

  // ---------------------------------------------------------------------------------------------- root
  async function loadRoot() {
    try {
      const info = await call<RootInfo>("polymind.ide.root");
      setRoot(info);
      setRootError(null);
      // reads see a write only after a flush: the helpers below read root()
      flush();
      try {
        if (localStorage.getItem(terminalKey(info.root)) === "1") {
          setTerminalOpenSig(true);
        }
        const side = parseSideTab(localStorage.getItem(sideKey(info.root)));
        if (side) {
          setSideTabSig(side);
        }
      } catch {
        // best effort
      }
      void loadDir("");
      void loadGit();
      void loadChanges();
      void call<{ apps: OpenInApp[] }>("polymind.ide.openIn.list").then((r) => setOpenIn(r.apps)).catch(() => undefined);
      await restoreTabs(info.root);
    } catch (e) {
      setRoot(null);
      setRootError(errorText(e));
    }
  }

  // ------------------------------------------------------------------------------------------- tree
  /** Latest listing request per folder: an older answer that arrives late (a slow refresh) must not replace a newer one. */
  const dirTicket = new Map<string, number>();
  /** Lists one folder: "gone" when it does not exist (any more), "error" for any other failure. */
  async function loadDir(path: string): Promise<"ok" | "gone" | "error"> {
    const mine = (dirTicket.get(path) ?? 0) + 1;
    dirTicket.set(path, mine);
    setDirs((d) => ({ ...d, [path]: { entries: d[path]?.entries ?? [], loading: true, error: null, truncated: d[path]?.truncated ?? false } }));
    try {
      const r = await call<{ entries: TreeEntry[]; truncated: boolean }>("polymind.ide.tree", { path });
      if (dirTicket.get(path) === mine) {
        setDirs((d) => ({ ...d, [path]: { entries: r.entries, loading: false, error: null, truncated: r.truncated } }));
      }
      return "ok";
    } catch (e) {
      if (dirTicket.get(path) === mine) {
        setDirs((d) => ({ ...d, [path]: { entries: d[path]?.entries ?? [], loading: false, error: errorText(e), truncated: false } }));
      }
      return isGoneError(e) ? "gone" : "error";
    }
  }

  /** Forgets folders (and everything below them) that are gone: they are no longer listed, opened or polled. */
  function forgetDirs(gone: readonly string[]) {
    if (gone.length === 0) {
      return;
    }
    const under = (p: string) => gone.some((g) => p === g || p.startsWith(`${g}/`));
    setExpanded((prev) => new Set([...prev].filter((p) => !under(p))));
    setDirs((d) => Object.fromEntries(Object.entries(d).filter(([p]) => !under(p))));
  }

  function toggleDir(path: string) {
    const next = new Set(expanded());
    if (next.has(path)) {
      next.delete(path);
    } else {
      next.add(path);
      if (!dirs()[path]) {
        void loadDir(path);
      }
    }
    setExpanded(next);
  }

  /** Shows `path` in the file tree (its folders opened); `expand` opens a folder `path` itself too. */
  async function revealInTree(path: string, opts: { expand?: boolean } = {}) {
    const next = new Set(expanded());
    for (const dir of opts.expand && path ? [...ancestors(path), path] : ancestors(path)) {
      // a link to a path that does not exist opens no phantom folders (that would be polled forever)
      if (!dirs()[dir] || dirs()[dir]?.error) {
        if ((await loadDir(dir)) !== "ok") {
          forgetDirs([dir]);
          for (const p of [...next]) {
            if (p === dir || p.startsWith(`${dir}/`)) {
              next.delete(p);
            }
          }
          break;
        }
      }
      next.add(dir);
    }
    batch(() => {
      setExpanded(next);
      setSelectedPath(path);
      setSideTab("files");
      setRevealNonce((n) => n + 1);
    });
  }

  async function loadGit() {
    try {
      setGit(await call<GitStatus>("polymind.ide.git.status"));
    } catch {
      setGit({ isGit: false, branch: null, files: [] });
    }
  }

  async function refreshTree() {
    const open = ["", ...expanded()];
    const outcome = await Promise.all(open.map((d) => loadDir(d)));
    // folders deleted or renamed elsewhere stop being reloaded every tick
    forgetDirs(open.filter((d, i) => d !== "" && outcome[i] === "gone"));
    void loadGit();
  }

  /** Loads the project's file list for quick open; resolves false when it could not be listed. */
  async function ensureFileList(force = false): Promise<boolean> {
    if (!force && allFiles().length > 0) {
      return true;
    }
    try {
      const r = await call<{ files: string[] }>("polymind.ide.fileList");
      setAllFiles(r.files);
      return true;
    } catch {
      // quick open says so (and keeps an older list)
      return false;
    }
  }

  // ------------------------------------------------------------------------------------------ tabs
  const fileTabId = (path: string) => ideTabId({ kind: "file", path });
  const patchFile = (path: string, patch: Partial<FileState>) =>
    setFiles((f) => ({ ...f, [path]: { ...(f[path] ?? emptyFile(path)), ...patch } }));

  function emptyFile(path: string): FileState {
    return { path, loading: false, error: null, read: null, saved: "", dirty: false, saving: false, conflict: null, goto: null };
  }

  /** Reads a file; a failure is shown on the file's tab unless `quiet` (reads for a diff or a revert, where the path
   * may be gone or not open at all: reporting there would leave a stray entry in the open-files map). */
  async function readFile(path: string, quiet = false): Promise<FileRead | null> {
    try {
      return await call<FileRead>("polymind.ide.file.read", { path });
    } catch (e) {
      if (!quiet) {
        patchFile(path, { loading: false, error: errorText(e) });
      }
      return null;
    }
  }

  async function loadFile(path: string) {
    patchFile(path, { loading: true, error: null });
    const read = await readFile(path);
    if (!read) {
      return;
    }
    patchFile(path, { loading: false, read, saved: read.content ?? "", dirty: false, conflict: null, error: null });
  }

  function persistTabs() {
    // the tab list may have been written in this same tick
    flush();
    const r = root();
    if (!r) {
      return;
    }
    try {
      localStorage.setItem(
        `polymind.ide.tabs.${r.root}`,
        JSON.stringify({ files: tabs().filter((t) => t.kind === "file").map((t) => t.path), active: activeId() }),
      );
    } catch {
      // best effort
    }
  }

  /** Reopens the file tabs of the last visit (a file that is gone since then is skipped). */
  async function restoreTabs(rootPath: string) {
    if (tabs().length > 0) {
      return;
    }
    let saved: { files?: string[]; active?: string } | null = null;
    try {
      saved = JSON.parse(localStorage.getItem(`polymind.ide.tabs.${rootPath}`) ?? "null") as { files?: string[]; active?: string } | null;
    } catch {
      // ignore a broken saved value
    }
    const list = (saved?.files ?? []).filter((p): p is string => typeof p === "string" && p.length > 0);
    if (list.length === 0) {
      return;
    }
    let present = list;
    try {
      const st = await call<{ files: { path: string; exists: boolean }[] }>("polymind.ide.stat", { paths: list });
      const exists = new Set(st.files.filter((f) => f.exists).map((f) => f.path));
      present = list.filter((p) => exists.has(p));
    } catch {
      // open them anyway; a missing file shows its own error
    }
    const active = saved?.active?.replace(/^file:/, "");
    await Promise.all(present.map((path) => openFile(path, { activate: false })));
    const focus = present.includes(active ?? "") ? active! : present.at(-1);
    if (focus) {
      activate(fileTabId(focus));
    }
  }

  async function openFile(path: string, opts: { line?: number | null; activate?: boolean } = {}) {
    const id = fileTabId(path);
    const exists = tabs().some((t) => t.id === id);
    batch(() => {
      if (!exists) {
        setTabs((t) => [...t, { id, kind: "file", path }]);
      }
      if (opts.activate !== false) {
        setActiveId(id);
        setSelectedPath(path);
      }
      if (opts.line) {
        patchFile(path, { goto: { line: opts.line, nonce: nonce++ } });
      }
    });
    if (!exists || !files()[path]?.read) {
      await loadFile(path);
    }
    if (opts.activate !== false) {
      void revealInTree(path);
    }
    persistTabs();
  }

  function openDiff(path: string, source: ChangeSource) {
    const id = ideTabId({ kind: "diff", path, source });
    batch(() => {
      if (!tabs().some((t) => t.id === id)) {
        setTabs((t) => [...t, { id, kind: "diff", path, source }]);
      }
      setActiveId(id);
    });
  }

  function openMerge(path: string) {
    const id = ideTabId({ kind: "merge", path });
    batch(() => {
      if (!tabs().some((t) => t.id === id)) {
        setTabs((t) => [...t, { id, kind: "merge", path }]);
      }
      setActiveId(id);
    });
  }

  async function closeTab(id: string, force = false) {
    const tab = tabs().find((t) => t.id === id);
    if (!tab) {
      return;
    }
    if (!force && tab.kind === "file" && files()[tab.path]?.dirty) {
      const ok = await showConfirmDialog({
        title: pi("close.unsavedTitle"),
        message: pi("close.unsavedMessage", { name: basename(tab.path) }),
        confirmLabel: pi("close.discard"),
        cancelLabel: pi("common.cancel"),
        danger: true,
      });
      if (!ok) {
        return;
      }
    }
    const list = tabs();
    const index = list.findIndex((t) => t.id === id);
    const next = list.filter((t) => t.id !== id);
    editors.delete(id);
    batch(() => {
      setTabs(next);
      if (activeId() === id) {
        setActiveId(next[Math.min(index, next.length - 1)]?.id ?? null);
      }
      if (tab.kind === "file") {
        setFiles((f) => {
          const copy = { ...f };
          delete copy[tab.path];
          return copy;
        });
      }
    });
    persistTabs();
  }

  function activate(id: string) {
    setActiveId(id);
    const tab = tabs().find((t) => t.id === id);
    if (tab) {
      setSelectedPath(tab.path);
    }
    persistTabs();
  }

  // ------------------------------------------------------------------------------------------ editing
  function markDirty(path: string, doc: { length: number; toString(): string }) {
    const fs = files()[path];
    if (!fs) {
      return;
    }
    // A kept copy of a file deleted on disk (hash "") stays unsaved until it is written back. A length that differs
    // settles it without building the text; only a document of the saved length is compared in full (an undo back to
    // the saved text is then clean again, also in a big file).
    const dirty = fs.read?.hash === "" ? true : doc.length !== fs.saved.length ? true : doc.toString() !== fs.saved;
    if (dirty !== fs.dirty) {
      patchFile(path, { dirty });
    }
  }

  function activeEditor(): TextEditor | null {
    const id = activeId();
    return id ? (editors.get(id) ?? null) : null;
  }

  async function save(path: string, getText?: () => string): Promise<boolean> {
    const fs = files()[path];
    const ed = editors.get(fileTabId(path));
    const text = getText ? getText() : ed?.getText();
    if (!fs?.read || text === undefined || fs.saving) {
      return false;
    }
    if (fs.read.readOnly) {
      toast("warning", pi("save.readOnly"));
      return false;
    }
    patchFile(path, { saving: true });
    try {
      const r = await call<{ hash: string; size: number; mtimeMs: number }>("polymind.ide.file.write", {
        path,
        content: text,
        // "" = kept after the file was deleted on disk: write it back (if it reappeared meanwhile, the server refuses and
        // the next disk check shows the conflict)
        ...(fs.read.hash === "" ? { create: true } : { expectedHash: fs.read.hash }),
      });
      patchFile(path, {
        saving: false,
        saved: text,
        dirty: (ed?.getText() ?? text) !== text,
        conflict: null,
        read: { ...fs.read, hash: r.hash, size: r.size, mtimeMs: r.mtimeMs },
      });
      void loadGit();
      void loadChanges();
      return true;
    } catch (e) {
      const { code, details } = errorCode(e);
      if (code === "CONFLICT") {
        patchFile(path, { saving: false, conflict: { currentHash: String(details?.currentHash ?? ""), origin: "save" } });
        toast("warning", pi("conflict.saveRefused"));
      } else {
        patchFile(path, { saving: false });
        showErrorToast("save.failed", e);
      }
      return false;
    }
  }

  async function saveActive() {
    const tab = tabs().find((t) => t.id === activeId());
    if (tab?.kind === "file") {
      await save(tab.path);
    }
  }

  async function saveAll() {
    for (const [path, fs] of Object.entries(files())) {
      if (fs.dirty) {
        await save(path);
      }
    }
  }

  // The conflict choices of a file tab whose file changed on disk.
  async function keepMine(path: string) {
    const fs = files()[path];
    if (fs?.read && fs.conflict) {
      // a file deleted on disk ("" hash): the tab's text is now the only copy, so it counts as unsaved and Save
      // writes it back (`create`)
      const gone = fs.conflict.currentHash === "";
      patchFile(path, { read: { ...fs.read, hash: fs.conflict.currentHash }, conflict: null, ...(gone ? { dirty: true } : {}) });
      toast("info", pi("conflict.keptMine"));
    }
  }

  async function takeTheirs(path: string) {
    const read = await readFile(path);
    if (!read) {
      return;
    }
    patchFile(path, { read, saved: read.content ?? "", dirty: false, conflict: null });
    editors.get(fileTabId(path))?.setText(read.content ?? "");
    patchFile(path, { dirty: false });
  }

  /** The text of the file on disk, for the merge view. */
  async function diskText(path: string): Promise<{ text: string; hash: string } | null> {
    const read = await readFile(path);
    return read && read.kind === "text" ? { text: read.content ?? "", hash: read.hash } : null;
  }

  // -------------------------------------------------------------- file operations (tree context menu)
  async function createEntry(parent: string, name: string, kind: "file" | "directory") {
    const path = joinPath(parent, name);
    try {
      await call("polymind.ide.file.create", { path, kind });
      await loadDir(parent);
      if (parent && !expanded().has(parent)) {
        toggleDir(parent);
      }
      if (kind === "file") {
        await openFile(path);
      }
      void ensureFileList(true);
      void loadGit();
    } catch (e) {
      showErrorToast("tree.createFailed", e);
    }
  }

  async function renameEntry(path: string, newName: string) {
    const to = joinPath(dirname(path), newName);
    try {
      await call("polymind.ide.file.rename", { from: path, to });
      // retarget open tabs under the renamed path; a moved tab remounts, so its unsaved text is carried over
      const moved = (p: string) => movedPath(p, path, to);
      const oldTabs = tabs();
      const nextTabs = oldTabs.map((t) => {
        const np = moved(t.path);
        if (np === t.path) {
          return t;
        }
        const next = { ...t, path: np } as IdeTab;
        return { ...next, id: ideTabId(next) } as IdeTab;
      });
      const idMap = new Map(oldTabs.map((t, i) => [t.id, nextTabs[i]!.id]));
      const drafts = new Map<string, string>();
      for (const [k, v] of Object.entries(files())) {
        const ed = editors.get(fileTabId(k));
        if (v.dirty && ed && moved(k) !== k) {
          drafts.set(k, ed.getText());
        }
      }
      batch(() => {
        setTabs(nextTabs);
        setFiles((f) => {
          const out: Record<string, FileState> = {};
          for (const [k, v] of Object.entries(f)) {
            const np = moved(k);
            const draft = drafts.get(k);
            out[np] = { ...v, path: np, ...(draft !== undefined ? { draft } : {}) };
          }
          return out;
        });
        const a = activeId();
        if (a) {
          setActiveId(idMap.get(a) ?? a);
        }
      });
      // an open folder that was renamed stays open under its new name (and is not polled under the old one)
      setExpanded((prev) => new Set([...prev].map((p) => movedPath(p, path, to))));
      setDirs((d) => Object.fromEntries(Object.entries(d).filter(([p]) => movedPath(p, path, to) === p)));
      await loadDir(dirname(path));
      for (const p of expanded()) {
        if (p === to || p.startsWith(`${to}/`)) {
          void loadDir(p);
        }
      }
      void ensureFileList(true);
      void loadGit();
      persistTabs();
    } catch (e) {
      showErrorToast("tree.renameFailed", e);
    }
  }

  async function deleteEntry(path: string) {
    const inside = (p: string) => p === path || p.startsWith(`${path}/`);
    const unsaved = Object.values(files()).filter((f) => f.dirty && inside(f.path)).length;
    const ok = await showConfirmDialog({
      title: pi("tree.deleteTitle"),
      message: unsaved > 0
        ? `${pi("tree.deleteMessage", { name: basename(path) })} ${pi("tree.deleteUnsaved", { n: unsaved })}`
        : pi("tree.deleteMessage", { name: basename(path) }),
      confirmLabel: pi("tree.delete"),
      cancelLabel: pi("common.cancel"),
      danger: true,
    });
    if (!ok) {
      return;
    }
    try {
      const r = await call<{ trashId: string }>("polymind.ide.file.delete", { path });
      for (const t of tabs().filter((x) => inside(x.path))) {
        await closeTab(t.id, true);
      }
      forgetDirs([path]);
      await loadDir(dirname(path));
      void ensureFileList(true);
      void loadGit();
      void showToast({
        severity: "success",
        message: pi("tree.deleted", { name: basename(path) }),
        actionLabel: pi("tree.undo"),
        onAction: () => void undoDelete(r.trashId, path),
      });
    } catch (e) {
      showErrorToast("tree.deleteFailed", e);
    }
  }

  async function undoDelete(trashId: string, path: string) {
    try {
      await call("polymind.ide.trash.restore", { trashId });
      await loadDir(dirname(path));
      void ensureFileList(true);
      void loadGit();
      toast("success", pi("tree.restored", { name: basename(path) }));
    } catch (e) {
      showErrorToast("tree.restoreFailed", e);
    }
  }

  /** The project's Polymind trash (S2-53): items deleted or reverted here, restorable after the Undo toast is gone. */
  async function listTrash(): Promise<TrashItem[]> {
    return parseTrashList(await call<unknown>("polymind.ide.trash.list"));
  }

  /** Puts one trash item back; true when it worked (the failure is shown as a toast). */
  async function restoreTrash(item: TrashItem): Promise<boolean> {
    try {
      await call("polymind.ide.trash.restore", { trashId: item.trashId });
      await loadDir(dirname(item.path));
      void ensureFileList(true);
      void loadGit();
      toast("success", pi("tree.restored", { name: basename(item.path) }));
      return true;
    } catch (e) {
      showErrorToast("tree.restoreFailed", e);
      return false;
    }
  }

  async function copyPath(path: string, absolute: boolean) {
    const r = root();
    const text = absolute && r ? `${r.root.replace(/[\\/]+$/, "")}/${path}` : path;
    if (await copyToClipboard(text)) {
      toast("success", pi("tree.copied"));
    }
  }

  async function openExternally(app: string, path = "", line?: number) {
    try {
      await call("polymind.ide.openIn", { app, path, ...(line ? { line } : {}) });
    } catch (e) {
      showErrorToast("openIn.failed", e);
    }
  }

  // ------------------------------------------------------------------------------------------ changes
  /** Latest change-list request: a periodic refresh that started before the user picked another checkpoint answers
   * for the old one and must not replace the list of the new one. */
  let changesTicket = 0;
  let sourcePicked = false;
  async function loadChanges(since?: string) {
    // a write is only visible to reads after a flush: use the new value directly
    const sinceCheckpoint = since !== undefined ? since || null : sinceId();
    if (since !== undefined) {
      setSinceId(sinceCheckpoint);
    }
    const mine = ++changesTicket;
    const key = sessionKey();
    if (!key) {
      // no chat: there are no checkpoints to compare, only git
      setChanges(null);
      if (changeSource() === "session") {
        setChangeSource("git");
      }
      try {
        const r = await call<{ reviewed?: Record<string, string> }>("polymind.ide.reviewed.get");
        if (mine === changesTicket) {
          setReviewedMap(r.reviewed ?? {});
        }
      } catch {
        // marks simply show as not reviewed
      }
      return;
    }
    try {
      const r = await call<ChangesResult>("polymind.ide.changes", {
        sessionKey: key,
        ...(sinceCheckpoint ? { sinceCheckpointId: sinceCheckpoint } : {}),
      });
      if (mine !== changesTicket) {
        return;
      }
      setChanges(r);
      setReviewedMap(r.reviewed ?? {});
      setChangesError(null);
      // only the first answer picks the source for the user: later refreshes (or a checkpoint with no changes since)
      // must not take "This chat" away again
      if (!sourcePicked) {
        sourcePicked = true;
        if (r.files.length === 0 && r.git.files.length > 0 && changeSource() === "session") {
          setChangeSource("git");
        }
      }
      const paths = r.files.map((f) => f.path);
      if (paths.length) {
        // the hashes only drive the "reviewed" marks: a failed stat keeps the change list it belongs to
        try {
          const st = await call<{ files: { path: string; hash?: string }[] }>("polymind.ide.stat", { paths });
          if (mine !== changesTicket) {
            return;
          }
          setHashes(Object.fromEntries(st.files.filter((f) => f.hash).map((f) => [f.path, f.hash as string])));
        } catch {
          // the next refresh tries again
        }
      } else {
        setHashes({});
      }
    } catch (e) {
      if (mine === changesTicket) {
        setChangesError(errorText(e));
      }
    }
  }

  function isReviewed(path: string, hash: string | undefined): boolean {
    const mark = reviewedMap()[path];
    return Boolean(mark && hash && mark === hash);
  }

  /** Marks a file reviewed at `hash` (null clears it). Without a chat the mark belongs to the project folder. */
  async function setReviewed(path: string, hash: string | null) {
    const key = sessionKey();
    try {
      const r = await call<{ reviewed?: Record<string, string> }>("polymind.ide.reviewed.set", { ...(key ? { sessionKey: key } : {}), path, hash });
      setReviewedMap(r.reviewed ?? {});
    } catch (e) {
      showErrorToast("review.markFailed", e);
    }
  }

  /** A checkpoint of the current disk state, taken before anything that overwrites the agent's work. Undo = restore it. */
  async function checkpointBefore(label: string): Promise<boolean> {
    const key = sessionKey();
    if (!key) {
      return true;
    }
    try {
      await call("polymind.ide.checkpoint.take", { sessionKey: key, label });
      return true;
    } catch (e) {
      showErrorToast("review.checkpointFailed", e);
      return false;
    }
  }

  async function revertAllToCheckpoint(cp: CheckpointRow) {
    const key = sessionKey();
    if (!key) {
      return;
    }
    const ok = await showConfirmDialog({
      title: pi("review.revertAllTitle", { n: cp.number }),
      message: pi("review.revertAllMessage", { n: cp.number }),
      confirmLabel: pi("review.revertAll"),
      cancelLabel: pi("common.cancel"),
      danger: true,
    });
    if (!ok || !(await checkpointBefore("ide: before revert"))) {
      return;
    }
    try {
      await gw.call("polymind.checkpoints.restore", { sessionKey: key, checkpointId: cp.id, mode: "files" });
      toast("success", pi("review.revertedAll", { n: cp.number }));
      await refreshAll(true);
    } catch (e) {
      showErrorToast("review.revertFailed", e);
    }
  }

  /**
   * S2-57: one change of the review was rejected. The toast's Undo puts it back in the open editor, which writes the file
   * as after any edit. With the review closed the file itself is put back, but only while it is what the Reject left.
   */
  function offerRejectUndo(path: string, rejected: Rejected): void {
    const name = basename(path);
    const undo = async () => {
      if (rejected.undo()) {
        return;
      }
      try {
        const now = await readFile(path, true);
        if (now?.kind !== "text" || now.content !== rejected.after) {
          void showToast({ severity: "warning", message: pi("review.rejectUndoLate", { name }) });
          return;
        }
        await call("polymind.ide.file.write", { path, content: rejected.before, expectedHash: now.hash });
        await refreshAll(true);
      } catch (e) {
        showErrorToast("review.undoFailed", e);
      }
    };
    void showToast({ severity: "success", message: pi("review.rejected", { name }), actionLabel: pi("tree.undo"), onAction: () => void undo() });
  }

  /** Reverts one file; resolves true when it was reverted (false on Cancel or failure). */
  async function revertFile(path: string, source: ChangeSource, status?: string, baseText?: string): Promise<boolean> {
    const untracked = source === "git" && status === "?";
    // a staged new file (A) or the new name of a rename (R) has no committed version: reverting removes it
    const stagedNew = source === "git" && (status === "A" || status === "R");
    const restoreDeleted = (source === "git" && status === "D") || (source === "session" && status === "deleted");
    const name = basename(path);
    const ok = await showConfirmDialog({
      title: untracked
        ? pi("review.deleteUntrackedTitle")
        : stagedNew
          ? pi("review.removeStagedTitle")
          : restoreDeleted
            ? pi("review.restoreDeletedTitle")
            : pi("review.revertFileTitle"),
      message: untracked
        ? pi("review.deleteUntrackedMessage", { name })
        : stagedNew
          ? pi("review.removeStagedMessage", { name })
          : restoreDeleted
            ? pi("review.restoreDeletedMessage", { name })
            : source === "git"
              ? pi("review.revertGitMessage", { name })
              : pi("review.revertFileMessage", { name }),
      confirmLabel: untracked
        ? pi("review.deleteUntracked")
        : stagedNew
          ? pi("review.removeStaged")
          : restoreDeleted
            ? pi("review.restoreFile")
            : pi("review.revertFile"),
      cancelLabel: pi("common.cancel"),
      danger: !restoreDeleted,
    });
    if (!ok) {
      return false;
    }
    // what is on disk now, so "Undo" can put it back
    const before = await readFile(path, true);
    const beforeText = before?.kind === "text" ? (before.content ?? "") : null;
    let trashId: string | null = null;
    /** The file left the disk (moved to the trash): Undo puts the trash copy back. */
    let removed = untracked;
    try {
      if (source === "git") {
        // the server takes the checkpoint and keeps the current file in the trash before it touches anything
        const r = await call<{ trashId?: string | null; deleted?: boolean }>("polymind.ide.git.discard", { path, confirm: true, ...(sessionKey() ? { sessionKey: sessionKey() } : {}) });
        trashId = r.trashId ?? null;
        removed = removed || r.deleted === true;
      } else {
        if (!(await checkpointBefore("ide: before revert"))) {
          return false;
        }
        if (status === "added") {
          const r = await call<{ trashId: string }>("polymind.ide.file.delete", { path });
          trashId = r.trashId;
          removed = true;
        } else if (baseText !== undefined) {
          const cur = await readFile(path, true);
          await call("polymind.ide.file.write", {
            path,
            content: baseText,
            create: true,
            ...(cur ? { expectedHash: cur.hash } : {}),
          });
        }
      }
      const undo = async () => {
        try {
          if (trashId && removed) {
            // the file was moved to the trash: put it back
            await call("polymind.ide.trash.restore", { trashId });
          } else if (beforeText !== null) {
            // the file is there again (reverted): overwrite exactly that version, so a change made since is not lost
            const now = await readFile(path, true);
            await call("polymind.ide.file.write", { path, content: beforeText, ...(now ? { expectedHash: now.hash } : { create: true }) });
          } else if (trashId) {
            await call("polymind.ide.trash.restore", { trashId });
          }
          await refreshAll(true);
        } catch (e) {
          showErrorToast("review.undoFailed", e);
        }
      };
      const canUndo = trashId !== null || beforeText !== null;
      void showToast({
        severity: "success",
        message: removed ? pi("tree.deleted", { name }) : pi("review.reverted", { name }),
        ...(canUndo ? { actionLabel: pi("tree.undo"), onAction: () => void undo() } : {}),
      });
      if (removed) {
        for (const t of tabs().filter((x) => x.kind === "file" && x.path === path)) {
          await closeTab(t.id, true);
        }
      }
      await refreshAll(true);
      return true;
    } catch (e) {
      showErrorToast("review.revertFailed", e);
      return false;
    }
  }

  /** Base text of a changed file: the file before the agent's edit. */
  async function baseOf(
    path: string,
    source: ChangeSource,
  ): Promise<{ base: string; current: string | null; currentHash: string | null; note?: "truncated" | "binary" | "mismatch" | "large"; diff?: string }> {
    if (source === "git") {
      const d = await call<{ base: string | null; diff?: string }>("polymind.ide.git.diff", { path });
      const read = await readFile(path, true);
      if (read && read.kind !== "text") {
        // too large for the editors (or not text): the unified git diff is what can be shown
        return { base: "", current: null, currentHash: read.hash, note: read.kind === "large" ? "large" : "binary", diff: d.diff ?? "" };
      }
      return { base: d.base ?? "", current: read?.kind === "text" ? (read.content ?? "") : null, currentHash: read?.hash ?? null, diff: d.diff ?? "" };
    }
    const change = changes()?.files.find((f) => f.path === path);
    const read = change?.status === "deleted" ? null : await readFile(path, true);
    if (read && read.kind !== "text") {
      return { base: "", current: null, currentHash: read.hash, note: "binary" };
    }
    if (!change) {
      return { base: read?.content ?? "", current: read?.content ?? "", currentHash: read?.hash ?? null };
    }
    if (change.status === "added") {
      return { base: "", current: read?.content ?? "", currentHash: read?.hash ?? null };
    }
    if (diffIsTruncated(change.diff)) {
      return { base: "", current: read?.content ?? "", currentHash: read?.hash ?? null, note: "truncated" };
    }
    const r = reverseApplyDiff(read?.content ?? "", change.diff);
    if (!r.ok) {
      return { base: "", current: read?.content ?? "", currentHash: read?.hash ?? null, note: "mismatch" };
    }
    return { base: r.text, current: read ? (read.content ?? "") : null, currentHash: read?.hash ?? null };
  }

  // ------------------------------------------------------------------------------------------ refresh
  let refreshing: Promise<void> | null = null;
  let refreshAgain = false;
  /**
   * Checks open files against the disk (the agent may have changed them) and reloads tree, git and changes. A call made
   * while a refresh runs (for example right after a revert) is not dropped: one more refresh follows, and the returned
   * promise settles after it.
   */
  async function refreshAll(_full = false): Promise<void> {
    if (refreshing) {
      refreshAgain = true;
      return refreshing;
    }
    refreshing = (async () => {
      do {
        refreshAgain = false;
        await refreshOnce();
      } while (refreshAgain);
    })();
    try {
      await refreshing;
    } finally {
      refreshing = null;
    }
  }

  async function refreshOnce() {
    try {
      const open = Object.keys(files());
      if (open.length) {
        const st = await call<{ files: { path: string; exists: boolean; hash?: string }[] }>("polymind.ide.stat", { paths: open });
        for (const f of st.files) {
          const fs = files()[f.path];
          if (!fs?.read || fs.saving) {
            continue;
          }
          const action = diskAction({ hash: fs.read.hash, dirty: fs.dirty, conflict: fs.conflict }, f);
          if (action === "gone") {
            patchFile(f.path, { conflict: { currentHash: "", origin: "disk" } });
          } else if (action === "clear") {
            patchFile(f.path, { conflict: null });
          } else if (action === "conflict") {
            patchFile(f.path, { conflict: { currentHash: f.hash ?? "", origin: "disk" } });
          } else if (action === "reload") {
            const read = await readFile(f.path);
            // the user may have typed while the file was read: keep their text then, as a conflict
            const now = files()[f.path];
            if (read && now && !now.dirty) {
              patchFile(f.path, { read, saved: read.content ?? "", dirty: false, conflict: null });
              editors.get(fileTabId(f.path))?.setText(read.content ?? "");
              patchFile(f.path, { dirty: false });
            } else if (read && now) {
              patchFile(f.path, { conflict: { currentHash: read.hash, origin: "disk" } });
            }
          }
        }
      }
      const gitDiffs = [...new Set(tabs().filter((t) => t.kind === "diff" && t.source === "git").map((t) => t.path))];
      if (gitDiffs.length) {
        const st = await call<{ files: { path: string; hash?: string }[] }>("polymind.ide.stat", { paths: gitDiffs });
        setGitHashes(Object.fromEntries(st.files.filter((f) => f.hash).map((f) => [f.path, f.hash as string])));
      }
      await Promise.all([refreshTree(), loadChanges()]);
      // Listing every file of a big project each tick is costly: only while quick open shows the list (opening it
      // lists again anyway).
      if (quickOpen()) {
        void ensureFileList(true);
      }
    } catch {
      // the next tick tries again
    }
  }

  let lastEventRefresh = 0;
  let pending: ReturnType<typeof setTimeout> | null = null;
  /** Gateway events that mean "the agent may have touched files". Throttled to one refresh per 2.5 s. */
  function onGatewayEvent(event: string) {
    if (event.startsWith("polymind.ide.terminal") || event === "tick" || event === "health" || event === "presence") {
      return;
    }
    const relevant =
      event === "polymind.ide.file.changed" ||
      event === "chat" ||
      event.startsWith("session.") ||
      event.startsWith("agent") ||
      event.startsWith("sessions.") ||
      event.includes("checkpoint") ||
      event.includes("tool");
    if (!relevant) {
      return;
    }
    const wait = Math.max(600, 2500 - (Date.now() - lastEventRefresh));
    if (pending) {
      return;
    }
    pending = setTimeout(() => {
      pending = null;
      lastEventRefresh = Date.now();
      void refreshAll();
    }, wait);
  }

  onSettled(() => {
    const timer = setInterval(() => {
      if (!document.hidden && gw.connected() && root()) {
        void refreshAll();
      }
    }, 5000);
    return () => {
      clearInterval(timer);
      if (pending) {
        clearTimeout(pending);
      }
    };
  });

  return {
    target,
    root,
    rootError,
    settings,
    setSettings,
    dirs,
    expanded,
    selectedPath,
    setSelectedPath,
    git,
    tabs,
    activeId,
    files,
    sideTab,
    setSideTab,
    changes,
    changesError,
    changeSource,
    setChangeSource,
    sinceId,
    hashes,
    gitHashes,
    openIn,
    allFiles,
    quickOpen,
    setQuickOpen,
    terminalOpen,
    setTerminalOpen,
    revealNonce,
    cursor,
    setCursor,
    editors,
    sessionKey,
    call,
    gw,
    toast,
    loadRoot,
    loadDir,
    toggleDir,
    revealInTree,
    refreshTree,
    ensureFileList,
    openFile,
    openDiff,
    openMerge,
    closeTab,
    activate,
    markDirty,
    activeEditor,
    save,
    saveActive,
    saveAll,
    keepMine,
    takeTheirs,
    diskText,
    patchFile,
    createEntry,
    renameEntry,
    deleteEntry,
    listTrash,
    restoreTrash,
    copyPath,
    openExternally,
    loadChanges,
    reviewedMap,
    isReviewed,
    setReviewed,
    checkpointBefore,
    revertAllToCheckpoint,
    revertFile,
    offerRejectUndo,
    baseOf,
    refreshAll,
    onGatewayEvent,
  };
}
