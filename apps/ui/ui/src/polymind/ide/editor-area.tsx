// POLYMIND: Code view > editor area: tab bar, text editors, image preview, large / binary guards, conflict banner.
import { createEffect, createSignal, For, Match, onSettled, Show, Switch } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { DiffPane } from "./diff-pane.tsx";
import type { TextEditor } from "./editor.ts";
import { askAgent } from "./handoff.ts";
import { pi } from "./i18n.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { formatSize as formatBytes, gitLetterClass, ideTabId, languageLabel, tabLabels } from "./logic.ts";
import { editorLabels } from "./labels.ts";
import type { IdeStore, IdeTab } from "./store.ts";

export const modKey = () => (typeof navigator !== "undefined" && /mac|iphone|ipad/i.test(navigator.platform) ? "\u2318" : "Ctrl+");

const formatSize = (bytes: number) => formatBytes(bytes, getLocale());

/** The status bar's language name ("Plain text" is the only one that is not a proper name). */
const languageText = (path: string) => {
  const label = languageLabel(path);
  return label === "Plain text" ? pi("status.plainText") : label;
};

export function EditorArea(props: { store: IdeStore }) {
  const s = props.store;
  let strip: HTMLDivElement | undefined;
  const labels = () => tabLabels(s.tabs().map((t) => t.path));
  // the active tab is always visible in a tab bar that overflows (opened from quick open, restored, ...)
  createEffect(
    () => [s.activeId(), s.tabs().length] as const,
    () => {
      queueMicrotask(() => strip?.querySelector<HTMLElement>(".ide-tab--active")?.scrollIntoView({ block: "nearest", inline: "nearest" }));
    },
  );
  return (
    <div class="ide-editor-area">
      <div class="ide-tabs" role="tablist" aria-label={pi("tabs.aria")} ref={(el) => (strip = el)}>
        <For each={s.tabs()} keyed={(t) => t.id}>
          {(tab) => <TabButton store={s} tab={tab()} label={labels().get(tab().path) ?? tab().path} />}
        </For>
      </div>
      <div class="ide-panes">
        <Show when={s.tabs().length === 0}>
          <Welcome store={s} />
        </Show>
        <For each={s.tabs()} keyed={(t) => t.id}>
          {(tab) => (
            <div class={["ide-pane", s.activeId() !== tab().id && "ide-pane--hidden"]} role="tabpanel">
              <Switch>
                <Match when={tab().kind === "file"}>
                  <TextPane store={s} tab={tab()} />
                </Match>
                <Match when={tab().kind !== "file"}>
                  <DiffPane store={s} tab={tab()} />
                </Match>
              </Switch>
            </div>
          )}
        </For>
      </div>
    </div>
  );
}

function tabTitle(tab: IdeTab, name: string): string {
  return tab.kind === "diff" ? `${name} \u21C4` : tab.kind === "merge" ? `${name} (${pi("merge.short")})` : name;
}

function TabButton(props: { store: IdeStore; tab: IdeTab; label: string }) {
  const s = props.store;
  const fs = () => (props.tab.kind === "file" ? s.files()[props.tab.path] : undefined);
  const active = () => s.activeId() === props.tab.id;
  const letter = () => s.git().files.find((f) => f.path === props.tab.path)?.status;
  return (
    <div class={["ide-tab", active() && "ide-tab--active"]} role="presentation">
      <button
        type="button"
        class="ide-tab__main"
        role="tab"
        aria-selected={(active()) ? "true" : "false"}
        title={props.tab.path}
        onClick={() => void s.activate(props.tab.id)}
        onAuxClick={(e: MouseEvent) => {
          if (e.button === 1) {
            void s.closeTab(props.tab.id);
          }
        }}
      >
        <span class={["ide-tab__name", gitLetterClass(letter())]}>{tabTitle(props.tab, props.label)}</span>
        <Show when={fs()?.conflict}>
          <span class="ide-tab__warn" title={pi("conflict.title")}>
            !
          </span>
        </Show>
      </button>
      <button
        type="button"
        class="ide-tab__close"
        title={pi("tabs.closeNamed", { name: tabTitle(props.tab, props.label) })}
        aria-label={pi("tabs.closeNamed", { name: tabTitle(props.tab, props.label) })}
        onClick={() => void s.closeTab(props.tab.id)}
      >
        <Show when={fs()?.dirty} fallback={<Icon name="x" />}>
          <span class="ide-tab__dot" title={pi("tabs.unsaved")} />
        </Show>
      </button>
    </div>
  );
}

function Welcome(props: { store: IdeStore }) {
  const s = props.store;
  const changed = () => (s.changes()?.files.length ?? 0) + 0;
  return (
    <div class="ide-welcome">
      <h2>{pi("welcome.title")}</h2>
      <p>{s.sessionKey() ? pi("welcome.body") : pi("welcome.bodyProject")}</p>
      <ul>
        <li>
          <kbd>{modKey()}P</kbd> {pi("welcome.quickOpen")}
        </li>
        <li>
          <kbd>{modKey()}S</kbd> {pi("welcome.save")}
        </li>
        <li>
          <kbd>{modKey()}F</kbd> {pi("welcome.find")}
        </li>
        <li>
          <kbd>Ctrl+G</kbd> {pi("welcome.goto")}
        </li>
      </ul>
      <div class="ide-welcome__actions">
        <button type="button" class="btn btn--sm" onClick={() => s.setQuickOpen(true)}>
          {pi("toolbar.quickOpen")}
        </button>
        <Show when={s.sessionKey()}>
          <button type="button" class="btn btn--sm" onClick={() => s.setSideTab("changes")}>
            {changed() === 1 ? pi("welcome.reviewChangesOne") : changed() > 0 ? pi("welcome.reviewChanges", { n: changed() }) : pi("side.changes")}
          </button>
        </Show>
      </div>
    </div>
  );
}

function TextPane(props: { store: IdeStore; tab: IdeTab }) {
  const s = props.store;
  const path = props.tab.path;
  const tabId = props.tab.id;
  const fs = () => s.files()[path];
  const [selection, setSelection] = createSignal<{ startLine: number; endLine: number; text: string } | null>(null);
  let host: HTMLDivElement | undefined;
  let editor: TextEditor | undefined;
  let creating = false;

  const kind = () => fs()?.read?.kind;

  async function ensureEditor() {
    const read = fs()?.read;
    if (editor || creating || !host || !read || read.kind !== "text") {
      return;
    }
    creating = true;
    try {
      const mod = await import("./editor.ts");
      if (!host || editor) {
        return;
      }
      // a draft is the unsaved text of this file from before the tab moved (rename): keep it
      const draft = fs()?.draft;
      editor = mod.createTextEditor({
        parent: host,
        doc: draft ?? fs()?.saved ?? read.content ?? "",
        path,
        readOnly: read.readOnly,
        settings: s.settings(),
        labels: editorLabels(),
        onChange: (doc) => s.markDirty(path, doc),
        onSave: () => void s.save(path),
        onCursor: (info) => {
          if (s.activeId() === tabId) {
            s.setCursor(info);
          }
        },
        onSelection: setSelection,
        onQuickOpen: () => s.setQuickOpen(true),
      });
      editor.setSettings(s.settings());
      s.editors.set(tabId, editor);
      if (draft !== undefined) {
        s.patchFile(path, { draft: undefined, dirty: draft !== (fs()?.saved ?? "") });
      }
      const g = fs()?.goto;
      if (g) {
        editor.goto(g.line);
      }
      if (s.activeId() === tabId) {
        editor.focus();
      }
    } finally {
      creating = false;
    }
  }

  createEffect(
    () => [kind(), fs()?.loading] as const,
    ([k]) => {
      if (k === "text") {
        queueMicrotask(() => void ensureEditor());
      }
    },
  );
  createEffect(
    () => fs()?.goto,
    (g) => {
      if (g && editor) {
        editor.goto(g.line);
      }
    },
  );
  createEffect(
    () => s.activeId() === tabId,
    (isActive) => {
      if (isActive && editor) {
        queueMicrotask(() => {
          editor?.view.requestMeasure();
          editor?.focus();
        });
        const sel = editor.selection();
        setSelection(sel);
      }
    },
  );
  onSettled(() => () => {
    editor?.destroy();
    editor = undefined;
    s.editors.delete(tabId);
  });

  const ask = () => {
    const sel = selection();
    if (sel) {
      void askAgent(s, { path, ...sel });
    }
  };

  return (
    <div class="ide-textpane">
      <ConflictBanner store={s} path={path} />
      <Switch>
        <Match when={fs()?.loading && !fs()?.read}>
          <div class="ide-center">{pi("common.loading")}</div>
        </Match>
        <Match when={fs()?.error}>
          <div class="ide-center ide-center--error">
            <p>{fs()?.error}</p>
            <button type="button" class="btn btn--sm" onClick={() => void s.openFile(path)}>
              {pi("common.retry")}
            </button>
          </div>
        </Match>
        <Match when={kind() === "image"}>
          <ImagePreview read={fs()!.read!} />
        </Match>
        <Match when={kind() === "large" || kind() === "binary"}>
          <Unsupported store={s} path={path} kind={kind() as "large" | "binary"} size={fs()?.read?.size ?? 0} />
        </Match>
        <Match when={kind() === "text"}>
          <Show when={fs()?.read?.readOnly}>
            <div class="ide-banner ide-banner--info">{pi("editor.readOnly")}</div>
          </Show>
          <div class="ide-cm" ref={(el) => (host = el)} />
          <Show when={selection() && s.sessionKey() && s.activeId() === tabId}>
            <button type="button" class="ide-ask" onMouseDown={(e: MouseEvent) => e.preventDefault()} onClick={ask}>
              <Icon name="messageSquarePlus" />
              {pi("ask.button")}
            </button>
          </Show>
        </Match>
      </Switch>
    </div>
  );
}

function ImagePreview(props: { read: { mime: string; base64?: string; name: string; size: number } }) {
  return (
    <div class="ide-image">
      <Show when={props.read.base64} fallback={<p>{pi("editor.noPreview")}</p>}>
        <img src={`data:${props.read.mime};base64,${props.read.base64}`} alt={props.read.name} />
      </Show>
      <p class="ide-image__meta">
        {props.read.name} · {props.read.mime} · {formatSize(props.read.size)}
      </p>
    </div>
  );
}

function Unsupported(props: { store: IdeStore; path: string; kind: "large" | "binary"; size: number }) {
  const s = props.store;
  const apps = () => s.openIn().filter((a) => a.available && a.id !== "file-manager" && a.id !== "xcode");
  return (
    <div class="ide-center">
      <h3>{props.kind === "large" ? pi("editor.tooLarge") : pi("editor.binary")}</h3>
      <p>
        {props.kind === "large"
          ? pi("editor.tooLargeBody", { size: formatSize(props.size) })
          : pi("editor.binaryBody", { size: formatSize(props.size) })}
      </p>
      <div class="ide-welcome__actions">
        <For each={apps()} keyed={(a) => a.id}>
          {(a) => (
            <button type="button" class="btn btn--sm" onClick={() => void s.openExternally(a().id, props.path)}>
              {pi("openIn.openWith", { app: a().name })}
            </button>
          )}
        </For>
        <button type="button" class="btn btn--sm" onClick={() => void s.openExternally("file-manager", props.path)}>
          {pi("openIn.reveal")}
        </button>
      </div>
    </div>
  );
}

function ConflictBanner(props: { store: IdeStore; path: string }) {
  const s = props.store;
  const fs = () => s.files()[props.path];
  const gone = () => fs()?.conflict && fs()?.conflict?.currentHash === "";
  const body = () => (gone() ? (fs()?.dirty ? pi("conflict.bodyDeleted") : pi("conflict.bodyDeletedClean")) : pi("conflict.body"));
  return (
    <Show when={fs()?.conflict}>
      <div class="ide-banner ide-banner--warn" role="alert">
        <strong>{gone() ? pi("conflict.deleted") : fs()?.conflict?.origin === "save" ? pi("conflict.saveRefused") : pi("conflict.title")}</strong>
        <span>{body()}</span>
        <span class="ide-banner__actions">
          <Show when={gone() && !fs()?.dirty}>
            <button type="button" class="btn btn--sm" onClick={() => void s.closeTab(ideTabId({ kind: "file", path: props.path }), true)}>
              {pi("conflict.closeTab")}
            </button>
          </Show>
          <button type="button" class="btn btn--sm" onClick={() => void s.keepMine(props.path)}>
            {pi("conflict.keepMine")}
          </button>
          <Show when={!gone()}>
            <button type="button" class="btn btn--sm" onClick={() => void s.takeTheirs(props.path)}>
              {pi("conflict.takeTheirs")}
            </button>
            <button type="button" class="btn btn--sm" onClick={() => s.openMerge(props.path)}>
              {pi("conflict.merge")}
            </button>
          </Show>
        </span>
      </div>
    </Show>
  );
}

export function StatusBar(props: { store: IdeStore }) {
  const s = props.store;
  // the branch of the last git status (a checkout outside the app shows after the next refresh)
  const branch = () => (s.git().isGit ? s.git().branch : null) ?? s.root()?.branch;
  const active = () => s.tabs().find((t) => t.id === s.activeId());
  const fs = () => {
    const t = active();
    return t?.kind === "file" ? s.files()[t.path] : undefined;
  };
  return (
    <div class="ide-status">
      <Show when={branch()}>
        <span class="ide-status__item">
          <Icon name="gitBranch" /> {branch()}
        </span>
      </Show>
      <span class="ide-status__fill" />
      <Show when={active()}>
        <Show when={s.cursor() && active()?.kind === "file" && fs()?.read?.kind === "text"}>
          <span class="ide-status__item">
            {pi("status.pos", { line: s.cursor()!.line, col: s.cursor()!.col })}
            <Show when={s.cursor()!.selectedChars > 0}>
              {" "}
              ({pi("status.selected", { n: s.cursor()!.selectedChars })})
            </Show>
          </span>
        </Show>
        <Show when={fs()?.read?.kind === "text"}>
          <span class="ide-status__item">{fs()!.read!.eol === "crlf" ? "CRLF" : "LF"}</span>
          <span class="ide-status__item">UTF-8{fs()!.read!.bom ? " BOM" : ""}</span>
          <span class="ide-status__item">{formatSize(fs()!.read!.size)}</span>
        </Show>
        <span class="ide-status__item">{languageText(active()!.path)}</span>
      </Show>
    </div>
  );
}
