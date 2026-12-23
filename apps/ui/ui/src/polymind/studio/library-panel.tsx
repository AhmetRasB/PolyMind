// POLYMIND: Studio > Library. Knowledge collections, memory, per-chat library switch, search tester.
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { Icon } from "../../components/solid/icon.tsx";
import {
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsRow,
  SettingsSection,
  SettingsSegmented,
  SettingsStatus,
} from "../../components/solid/settings-ui.tsx";
import { Switch } from "../../components/solid/switch.tsx";
import { showToast } from "../../lib/toast.ts";
import { MEMORY_CHANGED } from "../coding/change-events.ts";
import { isProjectsChange } from "../common/rpc.ts";
import { errorMessage, formatBytes, type StudioGateway } from "./api.ts";
import { ps } from "./i18n.ts";
import { openCollectionAction, projectChoice } from "./library-logic.ts";
import { Badge, ErrorNote, Field, StudioDialog } from "./ui.tsx";

type Collection = {
  id: string;
  name: string;
  description?: string;
  documentCount: number;
  chunkCount: number;
  ingesting?: boolean;
};
type Doc = { id: string; path: string; title: string; size: number; chunkCount: number };
type Hit = {
  label: string;
  text: string;
  score: number;
  collection: string;
  location: string;
};
type Memory = { id: string; content: string; projectId?: string | null };
type SessionRow = { key: string; title: string; updatedAt?: number; enabled: boolean };
type Report = {
  added?: number;
  updated?: number;
  unchanged?: number;
  removed?: number;
  skipped?: unknown[];
  embedFailures?: number;
};

export function LibraryPanel(props: { gateway: StudioGateway }) {
  const gw = props.gateway;
  const [collections, setCollections] = createSignal<Collection[] | null>(null);
  const [embedder, setEmbedder] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [open, setOpen] = createSignal<string | null>(null);
  const [docs, setDocs] = createSignal<Doc[]>([]);
  const [creating, setCreating] = createSignal(false);
  const [running, setRunning] = createSignal<Record<string, boolean>>({});
  const [sessions, setSessions] = createSignal<SessionRow[] | null>(null);

  async function reload() {
    try {
      const res = await gw.call<{ collections: Collection[]; embedder?: string | null }>(
        "polymind.knowledge.collections",
      );
      setCollections(res.collections);
      setEmbedder(res.embedder ?? null);
      setError(null);
    } catch (e) {
      setError(errorMessage(e));
      setCollections((p) => p ?? []);
    }
  }
  async function loadSessions() {
    try {
      const res = await gw.call<{ sessions: SessionRow[] }>("polymind.knowledge.sessions");
      setSessions(res.sessions);
    } catch {
      setSessions([]);
    }
  }
  async function loadDocs(id: string) {
    try {
      const res = await gw.call<{ documents: Doc[] }>("polymind.knowledge.documents", { collection: id });
      // a slow answer for a collection that was closed or swapped for another one must not show up under it
      if (open() === id) {
        setDocs(res.documents);
      }
    } catch (e) {
      if (open() === id) {
        setError(errorMessage(e));
      }
    }
  }
  createEffect(
    () => gw.revision(),
    () => {
      if (gw.connected()) {
        // "indexing" marks from before a reconnect may never get their end event (the server restarted): the
        // collection list's own `ingesting` flag says what is still running
        setRunning({});
        void reload();
        void loadSessions();
      }
    },
  );
  // Collections changed in another window arrive as an event (below). Indexed chats have none: read again when this
  // window is back in front.
  const onVisible = () => {
    if (document.visibilityState !== "visible" || !gw.connected()) {
      return;
    }
    const id = open();
    void reload();
    void loadSessions();
    if (id) {
      void loadDocs(id);
    }
  };
  document.addEventListener("visibilitychange", onVisible);
  onCleanup(() => document.removeEventListener("visibilitychange", onVisible));
  gw.onEvent((event, payload) => {
    if (event !== "polymind.knowledge.ingest") {
      return;
    }
    const id = String(payload.collection ?? "");
    const name = String(payload.name ?? id);
    const state = String(payload.state ?? "");
    if (state === "running") {
      setRunning((p) => ({ ...p, [id]: true }));
      return;
    }
    setRunning((p) => {
      const next = { ...p };
      delete next[id];
      return next;
    });
    if (state === "done") {
      const r = (payload.report ?? {}) as Report;
      const parts = [
        ps("lib.report", {
          added: r.added ?? 0,
          updated: r.updated ?? 0,
          unchanged: r.unchanged ?? 0,
          removed: r.removed ?? 0,
        }),
      ];
      if (r.skipped?.length) {
        parts.push(ps("lib.reportSkipped", { n: r.skipped.length }));
      }
      if (r.embedFailures) {
        parts.push(ps("lib.reportEmbed", { n: r.embedFailures }));
      }
      showToast({ message: ps("lib.indexDone", { name }), description: parts.join(" "), severity: "success" });
    } else if (state === "error") {
      showToast({ message: ps("lib.indexFailed", { message: String(payload.error ?? "") }), severity: "error" });
    } else if (state === "cancelled") {
      showToast({ message: ps("lib.indexCancelled"), severity: "info" });
    }
    void reload();
    const action = openCollectionAction(payload, open());
    if (action === "close") {
      setOpen(null);
      setDocs([]);
    } else if (action === "reload") {
      void loadDocs(id);
    }
  });

  const act = async (method: string, params: Record<string, unknown>) => {
    try {
      await gw.call(method, params);
      return true;
    } catch (e) {
      const code = (e as { details?: { code?: string } } | null)?.details?.code;
      showToast({
        message: code === "KNOWLEDGE_PATH_NOT_FOUND" ? ps("lib.pathNotFound") : ps("common.failed", { message: errorMessage(e) }),
        severity: "error",
      });
      return false;
    }
  };
  async function remove(c: Collection) {
    const ok = await showConfirmDialog({
      title: ps("lib.deleteTitle", { name: c.name }),
      message: ps("lib.deleteMessage"),
      confirmLabel: ps("common.delete"),
      danger: true,
    });
    if (ok && (await act("polymind.knowledge.deleteCollection", { collection: c.id }))) {
      if (open() === c.id) {
        setOpen(null);
      }
      await reload();
    }
  }
  function toggleOpen(id: string) {
    if (open() === id) {
      setOpen(null);
    } else {
      setOpen(id);
      setDocs([]);
      void loadDocs(id);
    }
  }

  return (
    <div class="studio-stack">
      <ErrorNote message={error()} onRetry={() => void reload()} />
      <SettingsSection
        title={ps("lib.collections")}
        count={collections()?.length}
        description={
          embedder() ? ps("lib.embedder", { id: embedder() ?? "" }) : collections() ? ps("lib.keywordOnly") : undefined
        }
        actions={
          <button type="button" class="btn btn--sm" onClick={() => setCreating(true)}>
            <Icon name="plus" />
            {ps("lib.newCollection")}
          </button>
        }
      >
        <Show when={collections()} fallback={<SettingsLoadingSkeleton rows={2} />}>
          {(list) => (
            <Show when={list().length > 0} fallback={<SettingsEmpty message={ps("lib.noCollections")} />}>
              <For each={list()} keyed={(c) => c.id}>
                {(c) => (
                  <CollectionRow
                    collection={c()}
                    open={open() === c().id}
                    docs={docs()}
                    busy={Boolean(running()[c().id]) || Boolean(c().ingesting)}
                    onToggle={() => toggleOpen(c().id)}
                    onDelete={() => void remove(c())}
                    onChanged={() => {
                      void reload();
                      void loadDocs(c().id);
                    }}
                    act={act}
                  />
                )}
              </For>
            </Show>
          )}
        </Show>
      </SettingsSection>

      <SearchTester gateway={gw} collections={collections() ?? []} />
      <SessionsSection rows={sessions()} gateway={gw} onChange={() => void loadSessions()} />
      <MemorySection gateway={gw} />

      <Show when={creating()}>
        <CreateDialog
          gateway={gw}
          onClose={() => setCreating(false)}
          onCreated={(id) => {
            setCreating(false);
            void reload();
            setOpen(id);
            setDocs([]);
          }}
        />
      </Show>
    </div>
  );
}

function CollectionRow(props: {
  collection: Collection;
  open: boolean;
  docs: Doc[];
  busy: boolean;
  onToggle: () => void;
  onDelete: () => void;
  onChanged: () => void;
  act: (method: string, params: Record<string, unknown>) => Promise<boolean>;
}) {
  const c = () => props.collection;
  const [path, setPath] = createSignal("");
  return (
    <div class={["mcp-server-row studio-collection", { "mcp-server-row--open": props.open }]}>
      <div class="mcp-server-row__head">
        <button
          type="button"
          class="mcp-server-row__summary"
          aria-expanded={props.open ? "true" : "false"}
          onClick={() => props.onToggle()}
        >
          <span class="mcp-server-row__name">{c().name}</span>
          <span class="mcp-server-row__status">
            <Show
              when={props.busy}
              fallback={
                <span class="settings-row__desc">
                  {ps("lib.docs", { n: c().documentCount })} · {ps("lib.chunks", { n: c().chunkCount })}
                </span>
              }
            >
              <SettingsStatus kind="running" label={ps("lib.indexing")} />
            </Show>
          </span>
          <Show when={c().description}>
            <span class="mcp-server-row__target">{c().description}</span>
          </Show>
          <Icon name="chevronDown" class="mcp-server-row__chevron" />
        </button>
      </div>
      <Show when={props.open}>
        <div class="mcp-server-row__detail">
          <form
            class="studio-inline-form"
            onSubmit={async (event) => {
              event.preventDefault();
              const p = path().trim();
              if (p && (await props.act("polymind.knowledge.addPath", { collection: c().id, path: p }))) {
                setPath("");
              }
            }}
          >
            <input
              class="settings-input"
              type="text"
              spellcheck={false}
              aria-label={ps("lib.addPath")}
              placeholder={ps("lib.pathPlaceholder")}
              value={path()}
              onInput={(event) => setPath(event.currentTarget.value)}
            />
            <button type="submit" class="btn btn--sm" disabled={!path().trim() || props.busy}>
              <Icon name="plus" />
              {ps("lib.addPath")}
            </button>
          </form>
          <div class="studio-row-actions">
            <button
              type="button"
              class="btn btn--sm"
              disabled={props.busy}
              onClick={() => void props.act("polymind.knowledge.reindex", { collection: c().id })}
            >
              <Icon name="repeat" />
              {ps("lib.reindex")}
            </button>
            <Show when={props.busy}>
              <button
                type="button"
                class="btn btn--sm"
                onClick={() => void props.act("polymind.knowledge.cancelIngest", { collection: c().id })}
              >
                {ps("lib.cancelIndex")}
              </button>
            </Show>
            <button type="button" class="btn btn--sm btn--ghost danger" onClick={() => props.onDelete()}>
              {ps("common.delete")}
            </button>
          </div>
          <div>
            <p class="mcp-server-row__label">{ps("lib.docList")}</p>
            <Show when={props.docs.length > 0} fallback={<span class="settings-row__desc">{ps("lib.noDocs")}</span>}>
              <ul class="mcp-server-tools__list">
                <For each={props.docs} keyed={(d) => d.id}>
                  {(d) => (
                    <li class="studio-tool">
                      <span class="studio-tool__text">
                        <span class="studio-tool__name" title={d().path}>
                          {d().title || d().path}
                        </span>
                        <span class="studio-tool__desc">
                          {ps("lib.chunks", { n: d().chunkCount })} · {formatBytes(d().size)}
                        </span>
                      </span>
                      <button
                        type="button"
                        class="btn btn--sm btn--ghost"
                        title={ps("lib.removeDoc")}
                        aria-label={`${ps("lib.removeDoc")}: ${d().title || d().path}`}
                        onClick={async () => {
                          if (
                            await props.act("polymind.knowledge.removeDocument", {
                              collection: c().id,
                              document: d().id,
                            })
                          ) {
                            props.onChanged();
                          }
                        }}
                      >
                        <Icon name="x" />
                      </button>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </div>
        </div>
      </Show>
    </div>
  );
}

function CreateDialog(props: { gateway: StudioGateway; onClose: () => void; onCreated: (id: string) => void }) {
  const [name, setName] = createSignal("");
  const [desc, setDesc] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  let nameInput: HTMLInputElement | undefined;
  // A plain flag, not the signal: two Enter presses in one tick must create one collection.
  let creating = false;
  async function submit() {
    if (creating || !name().trim()) {
      return;
    }
    creating = true;
    setBusy(true);
    setError(null);
    try {
      const res = await props.gateway.call<{ collection: { id: string } }>("polymind.knowledge.createCollection", {
        name: name().trim(),
        description: desc().trim() || undefined,
      });
      props.onCreated(res.collection.id);
    } catch (e) {
      setError(errorMessage(e));
      creating = false;
      setBusy(false);
    }
  }
  // Enter in either field creates the collection, like the footer button (not while an IME is composing)
  const submitOnEnter = (event: KeyboardEvent) => {
    if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      void submit();
    }
  };
  return (
    <StudioDialog
      label={ps("lib.newCollection")}
      width={460}
      initialFocus={() => nameInput ?? null}
      busy={busy()}
      onClose={props.onClose}
      footer={
        <>
          <button type="button" class="btn" disabled={busy()} onClick={props.onClose}>
            {ps("common.cancel")}
          </button>
          <button type="button" class="btn primary" disabled={busy() || !name().trim()} onClick={() => void submit()}>
            {ps("lib.create")}
          </button>
        </>
      }
    >
      <ErrorNote message={error()} />
      <Field label={ps("lib.collectionName")}>
        <input
          class="settings-input"
          type="text"
          ref={nameInput}
          value={name()}
          onInput={(e) => setName(e.currentTarget.value)}
          onKeyDown={submitOnEnter}
        />
      </Field>
      <Field label={ps("lib.collectionDesc")}>
        <input
          class="settings-input"
          type="text"
          value={desc()}
          onInput={(e) => setDesc(e.currentTarget.value)}
          onKeyDown={submitOnEnter}
        />
      </Field>
    </StudioDialog>
  );
}

function SearchTester(props: { gateway: StudioGateway; collections: Collection[] }) {
  const [q, setQ] = createSignal("");
  const [collection, setCollection] = createSignal("");
  const [hits, setHits] = createSignal<Hit[] | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const nameOf = (id: string) => props.collections.find((c) => c.id === id)?.name ?? id;
  async function run() {
    if (!q().trim()) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const res = await props.gateway.call<{ hits: Hit[] }>("polymind.knowledge.search", {
        query: q().trim(),
        // a collection deleted since it was picked falls back to searching all of them
        collections: collection() && props.collections.some((c) => c.id === collection()) ? [collection()] : [],
        limit: 6,
      });
      setHits(res.hits);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <SettingsSection title={ps("lib.search")} description={ps("lib.searchHint")}>
      <div class="settings-row settings-row--stacked">
        <form
          class="studio-inline-form"
          onSubmit={(event) => {
            event.preventDefault();
            void run();
          }}
        >
          <input
            class="settings-input"
            type="search"
            aria-label={ps("lib.search")}
            placeholder={ps("lib.searchPlaceholder")}
            value={q()}
            onInput={(event) => setQ(event.currentTarget.value)}
          />
          <select
            class="settings-select settings-input"
            style={{ flex: "0 1 12rem" }}
            aria-label={ps("lib.collections")}
            value={props.collections.some((c) => c.id === collection()) ? collection() : ""}
            onChange={(event) => setCollection(event.currentTarget.value)}
          >
            <option value="">{ps("lib.searchAll")}</option>
            <For each={props.collections}>{(c) => <option value={c.id}>{c.name}</option>}</For>
          </select>
          <button type="submit" class="btn btn--sm primary" disabled={busy() || !q().trim()}>
            <Icon name="search" />
            {ps("common.search")}
          </button>
        </form>
        <ErrorNote message={error()} />
        <Show when={hits()}>
          {(list) => (
            <Show when={list().length > 0} fallback={<p class="studio-note">{ps("lib.noHits")}</p>}>
              <div class="studio-stack">
                <For each={list()}>
                  {(h) => (
                    <div class="studio-hit">
                      <div class="studio-hit__head">
                        <span class="studio-hit__label">[{h.label}]</span>
                        <span>{h.location}</span>
                        <Badge>{nameOf(h.collection)}</Badge>
                      </div>
                      <p class="studio-hit__text">{h.text}</p>
                    </div>
                  )}
                </For>
              </div>
            </Show>
          )}
        </Show>
      </div>
    </SettingsSection>
  );
}

function SessionsSection(props: { rows: SessionRow[] | null; gateway: StudioGateway; onChange: () => void }) {
  const [saving, setSaving] = createSignal<Record<string, boolean>>({});
  return (
    <SettingsSection title={ps("lib.useInChat")} description={ps("lib.useInChatHint")}>
      <Show when={props.rows} fallback={<SettingsLoadingSkeleton rows={2} />}>
        {(rows) => (
          <Show when={rows().length > 0} fallback={<SettingsEmpty message={ps("lib.noSessions")} />}>
            <For each={rows().slice(0, 30)} keyed={(r) => r.key}>
              {(r) => (
                <SettingsRow
                  title={r().title || r().key}
                  control={
                    <Switch
                      ariaLabel={`${ps("lib.useInChat")}: ${r().title || r().key}`}
                      checked={r().enabled}
                      saving={saving()[r().key] === true}
                      onChange={(enabled) => {
                        const key = r().key;
                        setSaving((prev) => ({ ...prev, [key]: true }));
                        void props.gateway
                          .call("polymind.knowledge.sessionSet", { key, enabled })
                          .then(() => props.onChange())
                          .catch((e) =>
                            showToast({
                              message: ps("common.failed", { message: errorMessage(e) }),
                              severity: "error",
                            }),
                          )
                          .finally(() =>
                            setSaving((prev) => {
                              const next = { ...prev };
                              delete next[key];
                              return next;
                            }),
                          );
                        return false;
                      }}
                    />
                  }
                />
              )}
            </For>
          </Show>
        )}
      </Show>
    </SettingsSection>
  );
}

function MemorySection(props: { gateway: StudioGateway }) {
  const gw = props.gateway;
  const [scope, setScope] = createSignal<"personal" | "project">("personal");
  const [projects, setProjects] = createSignal<{ id: string; name: string }[]>([]);
  const [projectId, setProjectId] = createSignal("");
  const [items, setItems] = createSignal<Memory[] | null>(null);
  const [text, setText] = createSignal("");
  const [editing, setEditing] = createSignal<string | null>(null);
  const [editText, setEditText] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);
  // a second Enter while a save is on its way would store the same memory twice
  const [saving, setSaving] = createSignal(false);

  const scopeParams = (): Record<string, unknown> =>
    scope() === "project" && projectId() ? { projectId: projectId() } : {};
  // Switching personal/project or the project quickly: only the newest list may land.
  let loadSeq = 0;
  async function load() {
    const seq = ++loadSeq;
    if (scope() === "project" && !projectId()) {
      setItems([]);
      return;
    }
    try {
      const res = await gw.call<{ memories: Memory[] }>("polymind.memory.list", scopeParams());
      if (seq !== loadSeq) {
        return;
      }
      setItems(res.memories);
      setError(null);
    } catch (e) {
      if (seq !== loadSeq) {
        return;
      }
      setError(errorMessage(e));
      setItems((p) => p ?? []);
    }
  }
  createEffect(
    () => [gw.revision(), scope(), projectId()] as const,
    () => {
      if (gw.connected()) {
        void load();
      }
    },
  );
  const loadProjects = () => {
    gw.call<{ projects?: { id: string; displayName?: string }[] }>("projects.list")
      .then((res) => {
        const list = (res.projects ?? []).map(projectChoice);
        setProjects(list);
        if (!projectId() && list[0]) {
          setProjectId(list[0].id);
        }
      })
      .catch(() => setProjects([]));
  };
  createEffect(
    () => gw.revision(),
    () => {
      if (gw.connected()) {
        loadProjects();
      }
    },
  );
  gw.onEvent((event, payload) => {
    if (!gw.connected()) {
      return;
    }
    if (isProjectsChange(event, payload)) {
      loadProjects();
    } else if (event === MEMORY_CHANGED) {
      void load();
    }
  });
  // Plain flag, not the signal: two Enter presses in one tick must save one memory.
  let writing = false;
  async function add() {
    const v = text().trim();
    if (!v || writing) {
      return;
    }
    writing = true;
    setSaving(true);
    try {
      await gw.call("polymind.memory.add", { content: v, ...scopeParams() });
      setText("");
      await load();
    } catch (e) {
      const code = (e as { details?: { code?: unknown } } | null)?.details?.code;
      setError(code === "unknown_project" ? ps("lib.unknownProject") : errorMessage(e));
    } finally {
      writing = false;
      setSaving(false);
    }
  }
  async function saveEdit(id: string) {
    const v = editText().trim();
    if (!v || writing) {
      return;
    }
    writing = true;
    setSaving(true);
    try {
      await gw.call("polymind.memory.update", { id, content: v });
      setEditing(null);
      await load();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      writing = false;
      setSaving(false);
    }
  }
  async function forget(m: Memory) {
    const ok = await showConfirmDialog({
      title: ps("lib.forgetTitle"),
      message: ps("lib.forgetMessage"),
      details: m.content,
      confirmLabel: ps("lib.forget"),
      danger: true,
    });
    if (!ok) {
      return;
    }
    try {
      await gw.call("polymind.memory.forget", { id: m.id });
      await load();
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  return (
    <SettingsSection
      title={ps("lib.memory")}
      description={ps("lib.memoryHint")}
      actions={
        <SettingsSegmented<"personal" | "project">
          mode="buttons"
          ariaLabel={ps("lib.memory")}
          value={scope()}
          options={[
            { value: "personal", label: ps("lib.personal") },
            { value: "project", label: ps("lib.project") },
          ]}
          onChange={(v) => setScope(v)}
        />
      }
    >
      <div class="settings-row settings-row--stacked">
        <ErrorNote message={error()} />
        <Show when={scope() === "project"}>
          <Show when={projects().length > 0} fallback={<p class="studio-note">{ps("lib.noProjects")}</p>}>
            <select
              class="settings-select settings-input"
              aria-label={ps("lib.projectPick")}
              value={projectId()}
              onChange={(event) => setProjectId(event.currentTarget.value)}
            >
              <For each={projects()}>{(p) => <option value={p.id}>{p.name}</option>}</For>
            </select>
          </Show>
        </Show>
        <form
          class="studio-inline-form"
          onSubmit={(event) => {
            event.preventDefault();
            void add();
          }}
        >
          <input
            class="settings-input"
            type="text"
            aria-label={ps("lib.addMemory")}
            placeholder={ps("lib.memoryPlaceholder")}
            value={text()}
            onInput={(event) => setText(event.currentTarget.value)}
          />
          <button
            type="submit"
            class="btn btn--sm"
            disabled={saving() || !text().trim() || (scope() === "project" && !projectId())}
          >
            <Icon name="plus" />
            {ps("lib.addMemory")}
          </button>
        </form>
      </div>
      <Show when={items()} fallback={<SettingsLoadingSkeleton rows={2} />}>
        {(list) => (
          <Show when={list().length > 0} fallback={<SettingsEmpty message={ps("lib.noMemories")} />}>
            <For each={list()} keyed={(m) => m.id}>
              {(m) => (
                <div class="settings-row">
                  <Show
                    when={editing() === m().id}
                    fallback={
                      <>
                        <span class="settings-row__text">
                          <span class="settings-row__title" style={{ "font-weight": "400" }}>
                            {m().content}
                          </span>
                        </span>
                        <span class="studio-row-actions">
                          <button
                            type="button"
                            class="btn btn--sm btn--ghost"
                            onClick={() => {
                              setEditing(m().id);
                              setEditText(m().content);
                            }}
                          >
                            <Icon name="pencil" />
                            {ps("common.edit")}
                          </button>
                          <button type="button" class="btn btn--sm btn--ghost danger" onClick={() => void forget(m())}>
                            {ps("lib.forget")}
                          </button>
                        </span>
                      </>
                    }
                  >
                    <form
                      class="studio-inline-form"
                      style={{ flex: "1 1 auto" }}
                      onSubmit={(event) => {
                        event.preventDefault();
                        void saveEdit(m().id);
                      }}
                    >
                      <input
                        class="settings-input"
                        type="text"
                        aria-label={ps("common.edit")}
                        value={editText()}
                        onInput={(event) => setEditText(event.currentTarget.value)}
                        onKeyDown={(event) => {
                          // Esc leaves the edit without saving, like the Cancel button
                          if (event.key === "Escape") {
                            event.preventDefault();
                            event.stopPropagation();
                            setEditing(null);
                          }
                        }}
                      />
                      <button type="submit" class="btn btn--sm primary" disabled={saving() || !editText().trim()}>
                        {ps("common.save")}
                      </button>
                      <button type="button" class="btn btn--sm" onClick={() => setEditing(null)}>
                        {ps("common.cancel")}
                      </button>
                    </form>
                  </Show>
                </div>
              )}
            </For>
          </Show>
        )}
      </Show>
    </SettingsSection>
  );
}
