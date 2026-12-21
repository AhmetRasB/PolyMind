// POLYMIND: "Code" page, a light IDE for the project folder of a coding chat: file tree, tabs, CodeMirror editor (find /
// replace, go to line, save, conflict handling), review of what the agent wrote (side-by-side / unified diffs with hunk
// accept / reject), project search, quick open, real terminals and "Open in VS Code / Cursor / Zed / ...".
// No AI inline completion in this version. CodeMirror 6, xterm.js and portable-pty are MIT licensed.
import { createEffect, createSignal, For, Match, onSettled, Show, Switch } from "solid-js";
import { ShellLayoutBoundary } from "../../app/shell-layout-traits-solid.tsx";
import { Icon } from "../../components/solid/icon.tsx";
import { ChangesPanel } from "./changes-panel.tsx";
import { EditorArea, modKey, StatusBar } from "./editor-area.tsx";
import { FileTree } from "./file-tree.tsx";
import { chatHrefFromHere, followAppLink } from "./link.ts";
import { errorText, useIdeGateway, type Target } from "./api.ts";
import { pi } from "./i18n.ts";
import { crumbs, normalizeLinkedPath } from "./logic.ts";
import { QuickOpen } from "./quick-open.tsx";
import { SearchPanel } from "./search-panel.tsx";
import { createIdeStore, type IdeStore, type SideTab } from "./store.ts";
import { TerminalPanel } from "./terminal-panel.tsx";
import "./ide.css";

type Recent = { projectId: string; name: string; path: string; exists: boolean };

function readParams() {
  const p = new URLSearchParams(window.location.search);
  return {
    session: p.get("session"),
    project: p.get("project"),
    file: p.get("file"),
    line: Number(p.get("line")) || null,
  };
}

export function IdePage() {
  const gw = useIdeGateway();
  const initial = readParams();
  const [target, setTarget] = createSignal<Target | null>(
    initial.session ? { sessionKey: initial.session } : initial.project ? { projectId: initial.project } : null,
  );
  const [resolved, setResolved] = createSignal<Target | null>(null);
  const [error, setError] = createSignal<string | null>(null);

  // A project (without a chat) is shown with its newest chat, so "Changes" has a session to read checkpoints from.
  createEffect(
    () => [target(), gw.connected(), gw.revision()] as const,
    ([t, connected]) => {
      if (!t || !connected) {
        setResolved(null);
        return;
      }
      if (t.sessionKey || !t.projectId) {
        setResolved(t);
        return;
      }
      const projectId = t.projectId;
      void (async () => {
        try {
          const r = await gw.call<{ sessions?: { key?: string; updatedAt?: number }[] }>("sessions.list", { projectId });
          const newest = [...(r.sessions ?? [])].sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0))[0];
          setResolved(newest?.key ? { sessionKey: newest.key, projectId } : t);
        } catch (e) {
          setError(errorText(e));
          setResolved(t);
        }
      })();
    },
  );

  return (
    <ShellLayoutBoundary traits={{}}>
      <div class="ide-page">
        <Show when={gw.connected()} fallback={<div class="ide-center">{pi("common.disconnected")}</div>}>
          <Show when={resolved()} keyed fallback={<Show when={!target()}><ProjectPicker gw={gw} onPick={(id) => {
            const url = new URL(window.location.href);
            url.searchParams.delete("session");
            url.searchParams.set("project", id);
            window.history.replaceState(window.history.state, "", url);
            setTarget({ projectId: id });
          }} /></Show>}>
            {(t) => <IdeWorkspace gw={gw} target={t} file={initial.file} line={initial.line} />}
          </Show>
          <Show when={error()}>
            <div class="ide-hint ide-hint--error">{error()}</div>
          </Show>
        </Show>
      </div>
    </ShellLayoutBoundary>
  );
}

function ProjectPicker(props: { gw: ReturnType<typeof useIdeGateway>; onPick: (projectId: string) => void }) {
  const [items, setItems] = createSignal<Recent[] | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  onSettled(() => {
    void props.gw
      .call<{ folders: Recent[] }>("polymind.projects.recent")
      .then((r) => setItems(r.folders))
      .catch((e) => (setError(errorText(e)), setItems([])));
  });
  return (
    <div class="ide-picker">
      <h2>{pi("picker.title")}</h2>
      <p>{pi("picker.body")}</p>
      <Show when={error()}>
        <div class="ide-hint ide-hint--error">{error()}</div>
      </Show>
      <Show when={items()} fallback={<p class="ide-hint">{pi("common.loading")}</p>}>
        <Show when={items()!.length > 0} fallback={<p class="ide-hint">{pi("picker.none")}</p>}>
          <div class="ide-picker__list">
            <For each={items()!.filter((i) => i.exists)} keyed={(i) => i.projectId}>
              {(i) => (
                <button type="button" class="ide-picker__item" onClick={() => props.onPick(i().projectId)}>
                  <Icon name="folder" />
                  <span>
                    <strong>{i().name}</strong>
                    <small>{i().path}</small>
                  </span>
                </button>
              )}
            </For>
          </div>
        </Show>
      </Show>
    </div>
  );
}

function IdeWorkspace(props: { gw: ReturnType<typeof useIdeGateway>; target: Target; file: string | null; line: number | null }) {
  const store = createIdeStore(props.gw, props.target);
  const s = store;
  const [sideWidth, setSideWidth] = createSignal(Number(localStorage.getItem("polymind.ide.sideWidth")) || 280);
  const [menuOpen, setMenuOpen] = createSignal<"openIn" | "settings" | null>(null);

  onSettled(() => {
    void s.loadRoot().then(() => {
      if (props.file) {
        const link = normalizeLinkedPath(props.file, s.root()?.root);
        if (link.path) {
          void s.openFile(link.path, { line: props.line ?? link.line });
        }
      }
    });
  });
  props.gw.onEvent((event) => s.onGatewayEvent(event));
  createEffect(
    () => props.gw.revision(),
    () => {
      if (props.gw.connected() && s.root()) {
        void s.refreshAll();
      }
    },
  );

  onSettled(() => {
    const keys = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (mod && e.shiftKey && e.key.toLowerCase() === "f") {
        e.preventDefault();
        s.setSideTab("search");
      } else if (mod && e.key.toLowerCase() === "s") {
        e.preventDefault();
        void s.saveActive();
      } else if (e.ctrlKey && e.key === "`") {
        e.preventDefault();
        s.setTerminalOpen(!s.terminalOpen());
      } else if (e.key === "Escape") {
        setMenuOpen(null);
      }
    };
    // Cmd/Ctrl+P belongs to quick open here: take it in the capture phase so the global palette never sees it.
    const quick = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "p") {
        e.preventDefault();
        e.stopImmediatePropagation();
        s.setQuickOpen(true);
      }
    };
    const unsaved = (e: BeforeUnloadEvent) => {
      if (Object.values(s.files()).some((f) => f.dirty)) {
        e.preventDefault();
      }
    };
    const click = () => setMenuOpen(null);
    window.addEventListener("keydown", keys);
    window.addEventListener("keydown", quick, true);
    window.addEventListener("beforeunload", unsaved);
    window.addEventListener("click", click);
    return () => {
      window.removeEventListener("keydown", keys);
      window.removeEventListener("keydown", quick, true);
      window.removeEventListener("beforeunload", unsaved);
      window.removeEventListener("click", click);
    };
  });

  const startResize = (e: PointerEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const start = sideWidth();
    const move = (ev: PointerEvent) => setSideWidth(Math.min(560, Math.max(200, start + ev.clientX - startX)));
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      try {
        localStorage.setItem("polymind.ide.sideWidth", String(sideWidth()));
      } catch {
        // best effort
      }
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  const activePath = () => s.tabs().find((t) => t.id === s.activeId())?.path ?? "";
  const dirtyCount = () => Object.values(s.files()).filter((f) => f.dirty).length;
  const changeCount = () => (s.changes()?.files.length ?? 0) || s.git().files.length;

  return (
    <Switch>
      <Match when={s.rootError()}>
        <div class="ide-center ide-center--error">
          <h3>{pi("root.errorTitle")}</h3>
          <p>{s.rootError()}</p>
          <button type="button" class="btn btn--sm" onClick={() => void s.loadRoot()}>
            {pi("common.retry")}
          </button>
        </div>
      </Match>
      <Match when={!s.root()}>
        <div class="ide-center">{pi("common.loading")}</div>
      </Match>
      <Match when={s.root()}>
        <div class="ide">
          <Toolbar store={s} menuOpen={menuOpen()} setMenuOpen={setMenuOpen} activePath={activePath()} dirtyCount={dirtyCount()} />
          <div class="ide-body">
            <aside class="ide-side" style={{ width: `${sideWidth()}px` }}>
              <div class="ide-side__tabs" role="tablist" aria-label={pi("side.aria")}>
                <SideTabButton store={s} id="files" label={pi("side.files")} />
                <SideTabButton store={s} id="search" label={pi("side.search")} />
                <SideTabButton store={s} id="changes" label={pi("side.changes")} count={changeCount()} />
              </div>
              <div class="ide-side__body" role="tabpanel">
                <Switch>
                  <Match when={s.sideTab() === "files"}>
                    <FileTree store={s} />
                  </Match>
                  <Match when={s.sideTab() === "search"}>
                    <SearchPanel store={s} />
                  </Match>
                  <Match when={s.sideTab() === "changes"}>
                    <ChangesPanel store={s} />
                  </Match>
                </Switch>
              </div>
            </aside>
            <div class="ide-resizer" role="separator" aria-orientation="vertical" onPointerDown={startResize} />
            <div class="ide-main">
              <div class="ide-crumbs" aria-label={pi("crumbs.aria")}>
                <Show when={activePath()} fallback={<span class="ide-crumbs__root">{s.root()?.name}</span>}>
                  <button type="button" class="ide-crumb" onClick={() => void s.revealInTree("")}>
                    {s.root()?.name}
                  </button>
                  <For each={crumbs(activePath())} keyed={(c) => c.path}>
                    {(c) => (
                      <>
                        <span class="ide-crumbs__sep">/</span>
                        <button type="button" class="ide-crumb" title={pi("crumbs.reveal")} onClick={() => void s.revealInTree(c().path)}>
                          {c().name}
                        </button>
                      </>
                    )}
                  </For>
                  <button type="button" class="ide-iconbtn" title={pi("tree.copyRelative")} onClick={() => void s.copyPath(activePath(), false)}>
                    <Icon name="copy" />
                  </button>
                </Show>
              </div>
              <EditorArea store={s} />
              <Show when={s.terminalOpen()}>
                <TerminalPanel store={s} />
              </Show>
              <StatusBar store={s} />
            </div>
          </div>
          <Show when={s.quickOpen()}>
            <QuickOpen store={s} />
          </Show>
        </div>
      </Match>
    </Switch>
  );
}

function SideTabButton(props: { store: IdeStore; id: SideTab; label: string; count?: number }) {
  const on = () => props.store.sideTab() === props.id;
  return (
    <button type="button" role="tab" aria-selected={(on()) ? "true" : "false"} class={["ide-side__tab", on() && "is-on"]} onClick={() => void props.store.setSideTab(props.id)}>
      {props.label}
      <Show when={props.count}>
        <span class="ide-count">{props.count}</span>
      </Show>
    </button>
  );
}

function Toolbar(props: {
  store: IdeStore;
  menuOpen: "openIn" | "settings" | null;
  setMenuOpen: (m: "openIn" | "settings" | null) => void;
  activePath: string;
  dirtyCount: number;
}) {
  const s = props.store;
  const fromChat = () => new URLSearchParams(window.location.search).has("from");
  const activeFile = () => {
    const t = s.tabs().find((x) => x.id === s.activeId());
    return t?.kind === "file" ? s.files()[t.path] : undefined;
  };
  const stop = (e: Event) => e.stopPropagation();
  return (
    <div class="ide-toolbar">
      <Show when={fromChat()}>
        <button type="button" class="btn btn--sm" onClick={() => followAppLink(chatHrefFromHere())}>
          <Icon name="arrowLeft" /> {pi("toolbar.backToChat")}
        </button>
      </Show>
      <span class="ide-toolbar__title" title={s.root()?.root}>
        <Icon name="folder" /> {s.root()?.name}
      </span>
      <Show when={s.root()?.branch}>
        <span class="ide-tag">
          <Icon name="gitBranch" /> {s.root()?.branch}
        </span>
      </Show>
      <span class="ide-toolbar__fill" />
      <button type="button" class="btn btn--sm" onClick={() => s.setQuickOpen(true)} title={`${modKey()}P`}>
        <Icon name="search" /> {pi("toolbar.quickOpen")}
      </button>
      <button type="button" class="btn btn--sm primary" disabled={!activeFile()?.dirty || activeFile()?.saving} onClick={() => void s.saveActive()} title={`${modKey()}S`}>
        {pi("toolbar.save")}
      </button>
      <Show when={props.dirtyCount > 1}>
        <button type="button" class="btn btn--sm" onClick={() => void s.saveAll()}>
          {pi("toolbar.saveAll", { n: props.dirtyCount })}
        </button>
      </Show>
      <button type="button" class="btn btn--sm" onClick={() => s.activeEditor()?.openGoto()} disabled={!activeFile()}>
        {pi("toolbar.goto")}
      </button>
      <button type="button" class="btn btn--sm" onClick={() => void s.setTerminalOpen(!s.terminalOpen())} aria-pressed={(s.terminalOpen()) ? "true" : "false"} title="Ctrl+`">
        <Icon name="terminal" /> {pi("toolbar.terminal")}
      </button>
      <div class="ide-dropdown" onClick={stop}>
        <button type="button" class="btn btn--sm" aria-haspopup="menu" aria-expanded={(props.menuOpen === "openIn") ? "true" : "false"} onClick={() => void props.setMenuOpen(props.menuOpen === "openIn" ? null : "openIn")}>
          <Icon name="externalLink" /> {pi("openIn.button")}
        </button>
        <Show when={props.menuOpen === "openIn"}>
          <div class="ide-menu ide-menu--drop" role="menu">
            <For each={s.openIn()} keyed={(a) => a.id}>
              {(a) => (
                <button
                  type="button"
                  role="menuitem"
                  disabled={!a().available}
                  title={a().available ? "" : pi("openIn.notInstalled")}
                  onClick={() => (props.setMenuOpen(null), void s.openExternally(a().id, props.activePath, s.cursor()?.line))}
                >
                  {a().id === "file-manager" ? pi("openIn.fileManager") : a().name}
                  <Show when={!a().available}>
                    <small>{pi("openIn.notInstalled")}</small>
                  </Show>
                </button>
              )}
            </For>
            <Show when={s.openIn().length === 0}>
              <div class="ide-hint">{pi("openIn.none")}</div>
            </Show>
          </div>
        </Show>
      </div>
      <div class="ide-dropdown" onClick={stop}>
        <button type="button" class="ide-iconbtn" aria-label={pi("settings.title")} title={pi("settings.title")} aria-haspopup="dialog" onClick={() => void props.setMenuOpen(props.menuOpen === "settings" ? null : "settings")}>
          <Icon name="settings" />
        </button>
        <Show when={props.menuOpen === "settings"}>
          <div class="ide-menu ide-menu--drop ide-settings" role="dialog" aria-label={pi("settings.title")}>
            <label class="ide-settings__row">
              <span>{pi("settings.fontSize")}</span>
              <span class="ide-stepper">
                <button type="button" class="ide-iconbtn" aria-label={pi("settings.smaller")} onClick={() => s.setSettings({ fontSize: s.settings().fontSize - 1 })}>
                  -
                </button>
                <output>{s.settings().fontSize}</output>
                <button type="button" class="ide-iconbtn" aria-label={pi("settings.larger")} onClick={() => s.setSettings({ fontSize: s.settings().fontSize + 1 })}>
                  +
                </button>
              </span>
            </label>
            <label class="ide-settings__row">
              <span>{pi("settings.wrap")}</span>
              <input type="checkbox" checked={s.settings().wrap} onChange={(e) => s.setSettings({ wrap: e.currentTarget.checked })} />
            </label>
            <p class="ide-hint">{pi("settings.theme")}</p>
          </div>
        </Show>
      </div>
    </div>
  );
}
