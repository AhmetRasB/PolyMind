// POLYMIND: Code view > Files. Lazy file tree with git colours, context menu, new file / folder, rename, delete.
import { createEffect, createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { pi, type IdeKey } from "./i18n.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { basename, dirname, folderStatuses, gitLetterClass, entryNameProblem, type EntryNameProblem, type TrashItem } from "./logic.ts";
import { errorText } from "./api.ts";
import type { IdeStore } from "./store.ts";
import { IdeDialog } from "./ui.tsx";

type MenuState = { x: number; y: number; path: string; kind: "directory" | "file" | "root" };
type NameRequest = { mode: "file" | "directory" | "rename"; parent: string; path?: string; initial: string };

export function FileTree(props: { store: IdeStore }) {
  const s = props.store;
  const [menu, setMenu] = createSignal<MenuState | null>(null);
  const [nameReq, setNameReq] = createSignal<NameRequest | null>(null);
  const [trashOpen, setTrashOpen] = createSignal(false);
  const gitMap = createMemo(() => new Map(s.git().files.map((f) => [f.path, f.status])));
  const folderMap = createMemo(() => folderStatuses(s.git().files));
  let host: HTMLDivElement | undefined;

  createEffect(
    () => s.revealNonce(),
    () => {
      const path = s.selectedPath();
      if (!path || !host) {
        return;
      }
      queueMicrotask(() => {
        const el = [...host!.querySelectorAll<HTMLElement>("[data-path]")].find((e) => e.dataset.path === path);
        el?.scrollIntoView({ block: "nearest" });
      });
    },
  );

  onSettled(() => {
    const close = () => setMenu(null);
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setMenu(null);
    window.addEventListener("click", close);
    window.addEventListener("blur", close);
    window.addEventListener("keydown", esc);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("blur", close);
      window.removeEventListener("keydown", esc);
    };
  });

  const onKeyNav = (e: KeyboardEvent) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") {
      return;
    }
    const rows = [...(host?.querySelectorAll<HTMLElement>(".ide-row") ?? [])];
    const i = rows.indexOf(document.activeElement as HTMLElement);
    const next = rows[i + (e.key === "ArrowDown" ? 1 : -1)];
    if (next) {
      e.preventDefault();
      next.focus();
    }
  };

  const openMenu = (e: MouseEvent, path: string, kind: MenuState["kind"]) => {
    e.preventDefault();
    e.stopPropagation();
    setMenu({ x: Math.min(e.clientX, window.innerWidth - 200), y: Math.min(e.clientY, window.innerHeight - 260), path, kind });
  };

  const submitName = (value: string) => {
    const req = nameReq();
    setNameReq(null);
    if (!req) {
      return;
    }
    if (req.mode === "rename" && req.path) {
      if (value !== basename(req.path)) {
        void s.renameEntry(req.path, value);
      }
    } else {
      void s.createEntry(req.parent, value, req.mode === "directory" ? "directory" : "file");
    }
  };

  function Rows(p: { dir: string; depth: number }) {
    const state = () => s.dirs()[p.dir];
    return (
      <>
        <For each={state()?.entries ?? []} keyed={(e) => e.path}>
          {(entry) => {
            const e = () => entry();
            const isDir = () => e().kind === "directory";
            const open = () => s.expanded().has(e().path);
            const letter = () => (isDir() ? folderMap().get(e().path) ?? gitMap().get(e().path) : gitMap().get(e().path));
            return (
              <>
                <button
                  type="button"
                  class={["ide-row", s.selectedPath() === e().path && "ide-row--selected"]}
                  style={{ "padding-inline-start": `${8 + p.depth * 14}px` }}
                  data-path={e().path}
                  title={e().path}
                  onClick={() => (isDir() ? s.toggleDir(e().path) : void s.openFile(e().path))}
                  onContextMenu={(ev: MouseEvent) => openMenu(ev, e().path, e().kind)}
                >
                  <span class="ide-row__chev">
                    <Show when={isDir()}>
                      <Icon name={open() ? "chevronDown" : "chevronRight"} />
                    </Show>
                  </span>
                  <span class="ide-row__icon">
                    <Icon name={isDir() ? "folder" : "fileText"} />
                  </span>
                  <span class={["ide-row__name", gitLetterClass(letter())]}>{e().name}</span>
                  <Show when={e().symlink}>
                    <span class="ide-row__tag">{pi("tree.link")}</span>
                  </Show>
                  <Show when={letter()}>
                    <span class={["ide-row__git", gitLetterClass(letter())]}>{letter() === "?" ? "U" : letter()}</span>
                  </Show>
                </button>
                <Show when={isDir() && open()}>
                  <Rows dir={e().path} depth={p.depth + 1} />
                </Show>
              </>
            );
          }}
        </For>
        <Show when={state()?.loading && !(state()?.entries.length)}>
          <div class="ide-hint" style={{ "padding-inline-start": `${8 + p.depth * 14}px` }}>
            {pi("common.loading")}
          </div>
        </Show>
        <Show when={state()?.error}>
          {(err) => <div class="ide-hint ide-hint--error">{err()}</div>}
        </Show>
        <Show when={state()?.truncated}>
          <div class="ide-hint" style={{ "padding-inline-start": `${8 + p.depth * 14}px` }}>
            {pi("tree.truncated")}
          </div>
        </Show>
        <Show when={p.dir === "" && state() && !state()!.loading && !state()!.error && state()!.entries.length === 0}>
          <div class="ide-hint">{pi("tree.empty")}</div>
        </Show>
      </>
    );
  }

  const m = () => menu();
  const parentOf = (path: string, kind: MenuState["kind"]) => (kind === "directory" ? path : kind === "root" ? "" : dirname(path));
  /** Where the toolbar's New file / New folder go: the selected folder, or the folder of the selected file. */
  const selectedFolder = () => {
    const sel = s.selectedPath();
    if (!sel) {
      return "";
    }
    const parent = dirname(sel);
    const isDir = s.dirs()[parent]?.entries.some((e) => e.path === sel && e.kind === "directory") ?? false;
    return isDir ? sel : parent;
  };

  return (
    <div
      class="ide-tree"
      ref={(el) => (host = el)}
      role="tree"
      aria-label={pi("side.files")}
      onKeyDown={onKeyNav}
      onContextMenu={(ev: MouseEvent) => openMenu(ev, "", "root")}
    >
      <div class="ide-tree__tools">
        <span class="ide-tree__title" title={s.root()?.root}>
          {s.root()?.name}
        </span>
        <button type="button" class="ide-iconbtn" title={pi("tree.newFile")} onClick={() => setNameReq({ mode: "file", parent: selectedFolder(), initial: "" })}>
          <Icon name="plus" />
        </button>
        <button type="button" class="ide-iconbtn" title={pi("tree.newFolder")} onClick={() => setNameReq({ mode: "directory", parent: selectedFolder(), initial: "" })}>
          <Icon name="folder" />
        </button>
        <button type="button" class="ide-iconbtn" title={pi("common.refresh")} onClick={() => void s.refreshAll()}>
          <Icon name="refresh" />
        </button>
        <button type="button" class="ide-iconbtn" title={pi("trash.open")} aria-label={pi("trash.open")} onClick={() => setTrashOpen(true)}>
          <Icon name="archiveRestore" />
        </button>
      </div>
      <div class="ide-tree__rows">
        <Rows dir="" depth={0} />
      </div>
      <Show when={m()}>
        {(mm) => (
          <div class="ide-menu" style={{ left: `${mm().x}px`, top: `${mm().y}px` }} role="menu" onClick={(e) => e.stopPropagation()}>
            <Show when={mm().kind === "file"}>
              <button type="button" role="menuitem" onClick={() => (setMenu(null), void s.openFile(mm().path))}>
                {pi("tree.open")}
              </button>
            </Show>
            <button type="button" role="menuitem" onClick={() => (setMenu(null), setNameReq({ mode: "file", parent: parentOf(mm().path, mm().kind), initial: "" }))}>
              {pi("tree.newFile")}
            </button>
            <button type="button" role="menuitem" onClick={() => (setMenu(null), setNameReq({ mode: "directory", parent: parentOf(mm().path, mm().kind), initial: "" }))}>
              {pi("tree.newFolder")}
            </button>
            <Show when={mm().kind !== "root"}>
              <hr />
              <button type="button" role="menuitem" onClick={() => (setMenu(null), setNameReq({ mode: "rename", parent: dirname(mm().path), path: mm().path, initial: basename(mm().path) }))}>
                {pi("tree.rename")}
              </button>
              <button type="button" role="menuitem" onClick={() => (setMenu(null), void s.copyPath(mm().path, false))}>
                {pi("tree.copyRelative")}
              </button>
              <button type="button" role="menuitem" onClick={() => (setMenu(null), void s.copyPath(mm().path, true))}>
                {pi("tree.copyPath")}
              </button>
              <button type="button" role="menuitem" onClick={() => (setMenu(null), void s.openExternally("file-manager", mm().path))}>
                {pi("tree.reveal")}
              </button>
              <hr />
              <button type="button" role="menuitem" class="ide-menu__danger" onClick={() => (setMenu(null), void s.deleteEntry(mm().path))}>
                {pi("tree.delete")}
              </button>
            </Show>
          </div>
        )}
      </Show>
      <Show when={nameReq()}>
        {(req) => (
          <NameDialog
            title={req().mode === "rename" ? pi("tree.rename") : req().mode === "file" ? pi("tree.newFile") : pi("tree.newFolder")}
            initial={req().initial}
            where={req().mode === "rename" ? undefined : req().parent || s.root()?.name}
            onCancel={() => setNameReq(null)}
            onSubmit={submitName}
          />
        )}
      </Show>
      <Show when={trashOpen()}>
        <TrashDialog store={s} onClose={() => setTrashOpen(false)} />
      </Show>
    </div>
  );
}

/** Polymind trash of this project (S2-53): deleted and reverted items, restorable after the Undo toast is gone. */
function TrashDialog(props: { store: IdeStore; onClose: () => void }) {
  const [items, setItems] = createSignal<TrashItem[] | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  // plain set, not a signal read: Solid batches writes, so a double click in one tick would see the old state
  const restoring = new Set<string>();
  const [busyIds, setBusyIds] = createSignal<ReadonlySet<string>>(new Set<string>());
  const load = async () => {
    setError(null);
    try {
      setItems(await props.store.listTrash());
    } catch (e) {
      setError(pi("trash.loadFailed", { error: errorText(e) }));
      setItems((prev) => prev ?? []);
    }
  };
  onSettled(() => {
    void load();
  });
  const restore = async (item: TrashItem) => {
    if (restoring.has(item.trashId)) {
      return;
    }
    restoring.add(item.trashId);
    setBusyIds(new Set(restoring));
    const ok = await props.store.restoreTrash(item);
    restoring.delete(item.trashId);
    setBusyIds(new Set(restoring));
    if (ok) {
      setItems((prev) => (prev ?? []).filter((x) => x.trashId !== item.trashId));
    } else {
      void load(); // it may have gone elsewhere (another window restored it)
    }
  };
  const when = (ms: number | null) => {
    if (ms === null) {
      return "";
    }
    try {
      return new Intl.DateTimeFormat(String(getLocale()), { dateStyle: "short", timeStyle: "short" }).format(new Date(ms));
    } catch {
      return new Date(ms).toISOString();
    }
  };
  return (
    <IdeDialog
      label={pi("trash.title")}
      description={pi("trash.hint")}
      width={560}
      onClose={props.onClose}
      footer={
        <>
          <button type="button" class="btn btn--sm" onClick={() => void load()}>
            {pi("common.refresh")}
          </button>
          <button type="button" class="btn btn--sm primary" onClick={props.onClose}>
            {pi("trash.close")}
          </button>
        </>
      }
    >
      <Show when={error()}>{(m) => <p class="ide-hint ide-hint--error" role="alert">{m()}</p>}</Show>
      <Show when={items() !== null} fallback={<p class="ide-hint" role="status">{pi("common.loading")}</p>}>
        <Show when={(items() ?? []).length > 0} fallback={<p class="ide-hint">{pi("trash.empty")}</p>}>
          <ul class="ide-trash" data-testid="ide-trash-list">
            <For each={items() ?? []} keyed={(i) => i.trashId}>
              {(item) => (
                <li class="ide-trash__row">
                  <span class="ide-trash__icon">
                    <Icon name={item().kind === "directory" ? "folder" : "fileText"} />
                  </span>
                  <span class="ide-trash__path" title={item().path}>
                    {item().path}
                    <Show when={item().kind === "directory"}>
                      <span class="ide-row__tag">{pi("trash.folder")}</span>
                    </Show>
                  </span>
                  <span class="ide-trash__when">{when(item().deletedAtMs)}</span>
                  <button
                    type="button"
                    class="btn btn--sm"
                    disabled={busyIds().has(item().trashId)}
                    aria-label={pi("trash.restoreAria", { name: basename(item().path) })}
                    onClick={() => void restore(item())}
                  >
                    {pi("trash.restore")}
                  </button>
                </li>
              )}
            </For>
          </ul>
        </Show>
      </Show>
    </IdeDialog>
  );
}

const NAME_PROBLEM_TEXT: Record<EntryNameProblem, IdeKey> = {
  empty: "tree.nameEmpty",
  dots: "tree.nameDots",
  chars: "tree.nameChars",
  control: "tree.nameControl",
  long: "tree.nameLong",
};

function NameDialog(props: { title: string; initial: string; where?: string; onSubmit: (v: string) => void; onCancel: () => void }) {
  const [value, setValue] = createSignal(props.initial);
  const problem = () => entryNameProblem(value());
  const valid = () => problem() === null;
  let input: HTMLInputElement | undefined;
  onSettled(() => {
    // the modal focuses `initialFocus` itself once it is open; selecting here keeps Rename's old name selected
    queueMicrotask(() => {
      input?.focus();
      input?.select();
    });
  });
  const submit = () => valid() && props.onSubmit(value().trim());
  return (
    <IdeDialog
      label={props.title}
      width={420}
      onClose={props.onCancel}
      initialFocus={() => input ?? null}
      footer={
        <>
          <button type="button" class="btn btn--sm" onClick={props.onCancel}>
            {pi("common.cancel")}
          </button>
          <button type="button" class="btn btn--sm primary" disabled={!valid()} onClick={submit}>
            {pi("common.ok")}
          </button>
        </>
      }
    >
      <Show when={props.where}>
        <p class="ide-dialog__where">{props.where}/</p>
      </Show>
      <input
        ref={(el) => (input = el)}
        class="ide-input"
        value={value()}
        aria-label={pi("tree.nameLabel")}
        placeholder={pi("tree.nameLabel")}
        onInput={(e) => setValue(e.currentTarget.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            submit();
          }
        }}
      />
      <Show when={value().length > 0 && problem()}>
        {(p) => <p class="ide-hint ide-hint--error">{pi(NAME_PROBLEM_TEXT[p()])}</p>}
      </Show>
    </IdeDialog>
  );
}
