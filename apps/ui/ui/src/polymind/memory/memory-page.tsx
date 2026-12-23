// POLYMIND: Settings > Memory. Every personal and project memory in one list: add, edit, delete, switch off one by one or
// per project, export, and a door to the importer. Memories the assistant saves with "remember" in a chat show up here too
// (the list refreshes by itself while the page is open).
import { createEffect, createMemo, For, onSettled, Show } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { Icon } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { SettingsSelect } from "../../components/solid/settings-select.tsx";
import {
  RetryAction,
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsPageHeader,
  SettingsRow,
  SettingsSection,
  SettingsToggleRow,
  SettingsUnavailable,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { Switch } from "../../components/solid/switch.tsx";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { MEMORY_CHANGED } from "../coding/change-events.ts";
import { showToast } from "../../lib/toast.ts";
import {
  addTarget,
  fileNameStamp,
  formatWhen,
  memoryCount,
  offCount,
  parseScope,
  projectScopeValue,
  scopeParams,
  validScope,
  type MemoryEntry,
  type MemoryOverview,
  type ProjectScope,
} from "./logic.ts";
import { charCount, downloadText, errCode, errText, MEMORY_METHODS as M, sig, useMemoryGateway } from "./store.ts";
import { mt } from "./strings.ts";
import "../../styles/config.css";
import "../../styles/sessions.css";
import "./memory.css";

const MAX_CHARS = 2000;

/** The Search page opens this page with `?q=words` so the list is already filtered. */
function initialQuery(): string {
  try {
    return new URLSearchParams(window.location.search).get("q")?.slice(0, 200) ?? "";
  } catch {
    return "";
  }
}
const POLL_MS = 4000;

export function MemoryPage() {
  const gw = useMemoryGateway();
  const [overview, setOverview] = sig<MemoryOverview | null>(null);
  const [entries, setEntries] = sig<MemoryEntry[] | null>(null);
  const [error, setError] = sig<string | null>(null);
  // Retry only helps when loading failed: a refused change (too long, duplicate) shows no Retry button
  const [loadFailed, setLoadFailed] = sig(false);
  // newest-first list size the server holds back beyond `limit`
  const [listTotal, setListTotal] = sig(0);
  const [scope, setScope] = sig<string>("all");
  const [query, setQuery] = sig(initialQuery());
  const [text, setText] = sig("");
  const [addScope, setAddScope] = sig<string>("personal");
  const [addDirty, setAddDirty] = sig(false);
  const [editing, setEditing] = sig<string | null>(null);
  const [editText, setEditText] = sig("");
  const [busy, setBusy] = sig(false);
  let lastRevision = "";
  let seq = 0;
  let overviewSeq = 0;
  let personalSwitch: HTMLInputElement | undefined;
  let projectSwitch: HTMLInputElement | undefined;

  const ready = () => gw.connected() && gw.advertised(M.overview);
  const locale = () => (getLocale() === "tr" ? "tr-TR" : "en-US");
  const current = createMemo(() => validScope(scope(), overview()));
  const projects = () => overview()?.projects ?? [];
  const known = () => projects().filter((p) => p.known);
  const selectedProject = (): ProjectScope | null => {
    const s = parseScope(current());
    return s.scope === "project" ? (projects().find((p) => p.key === s.projectKey) ?? null) : null;
  };

  async function loadOverview(): Promise<boolean> {
    const mine = ++overviewSeq;
    const ov = await gw.call<MemoryOverview>(M.overview);
    // the poll and a reload after an action can overlap: an older answer never replaces a newer one
    if (mine !== overviewSeq) {
      return false;
    }
    setOverview(ov);
    const changed = ov.revision !== lastRevision;
    lastRevision = ov.revision;
    return changed;
  }

  async function loadEntries() {
    const mine = ++seq;
    try {
      const res = await gw.call<{ memories: MemoryEntry[]; total?: number }>(M.entries, {
        ...scopeParams(current()),
        ...(query().trim() ? { query: query().trim() } : {}),
      });
      if (mine === seq) {
        setEntries(res.memories);
        setListTotal(res.total ?? res.memories.length);
        setError(null);
        setLoadFailed(false);
      }
    } catch (e) {
      if (mine === seq) {
        setError(errText(e));
        setLoadFailed(true);
        setEntries((prev) => prev ?? []);
      }
    }
  }

  async function reload() {
    try {
      await loadOverview();
    } catch (e) {
      setError(errText(e));
      setLoadFailed(true);
    }
    await loadEntries();
  }

  // first load, reconnect, scope and search changes (search waits a moment while typing)
  createEffect(
    () => [ready(), current(), query()] as const,
    ([ok]) => {
      if (!ok) {
        return undefined;
      }
      const timer = setTimeout(() => void reload(), query() ? 200 : 0);
      return () => clearTimeout(timer);
    },
  );

  // the assistant can save or forget memories in a chat while this page is open: poll the cheap overview
  onSettled(() => {
    const tick = async () => {
      if (!ready() || document.visibilityState === "hidden" || busy() || editing()) {
        return;
      }
      try {
        if (await loadOverview()) {
          await loadEntries();
        }
      } catch {
        // the next tick tries again
      }
    };
    const timer = setInterval(() => void tick(), POLL_MS);
    const onFocus = () => void tick();
    window.addEventListener("focus", onFocus);
    // a change on a page of another window is shown at once; what the assistant saves in a chat waits for the poll
    const offEvents = gw.app.gateway.subscribeEvents((frame) => {
      if (frame.event === MEMORY_CHANGED) {
        void tick();
      }
    });
    return () => {
      offEvents();
      clearInterval(timer);
      window.removeEventListener("focus", onFocus);
    };
  });

  // the "save to" choice follows the list you are looking at until you pick one yourself
  createEffect(
    () => [current(), addDirty()] as const,
    ([value, dirty]) => {
      if (!dirty) {
        setAddScope(value);
      }
    },
  );
  // a folder that is no longer one of your projects (or a removed project) falls back to personal
  const addValue = createMemo(() => addTarget(addScope(), overview()));

  const toast = (message: string, severity: "success" | "error" = "success") => {
    showToast({ message, severity });
  };

  // A plain flag, not the `busy` signal: a double click in the same tick still reads the old signal value.
  let working = false;
  /** Runs one change at a time; false when it failed or another change was still running (the error is shown). */
  async function guarded(work: () => Promise<void>): Promise<boolean> {
    if (working) {
      return false;
    }
    working = true;
    setBusy(true);
    try {
      await work();
      setError(null);
      return true;
    } catch (e) {
      setError(errText(e));
      setLoadFailed(false);
      return false;
    } finally {
      working = false;
      setBusy(false);
    }
  }

  /** Puts keyboard focus back on a row's Edit button after its inline editor closes. */
  function focusEditButton(id: string) {
    // after the row has switched back from the editor
    setTimeout(() => {
      for (const el of document.querySelectorAll<HTMLButtonElement>("button[data-memory-edit]")) {
        if (el.dataset.memoryEdit === id) {
          el.focus();
          return;
        }
      }
    }, 0);
  }

  function closeEdit(id: string) {
    setEditing(null);
    focusEditButton(id);
  }

  async function add() {
    const content = text().trim();
    if (!content) {
      return;
    }
    if (charCount(content) > MAX_CHARS) {
      setError(mt("tooLong"));
      setLoadFailed(false);
      return;
    }
    const target = parseScope(addValue());
    await guarded(async () => {
      const res = await gw.call<{ existed?: boolean }>(M.add, {
        content,
        ...(target.scope === "project" && target.projectKey ? { projectId: target.projectKey } : {}),
      });
      setText("");
      toast(res.existed ? mt("toastExisted") : mt("toastAdded"));
      await reload();
    });
  }

  async function saveEdit(m: MemoryEntry) {
    const content = editText().trim();
    if (!content) {
      return;
    }
    if (charCount(content) > MAX_CHARS) {
      setError(mt("tooLong"));
      setLoadFailed(false);
      return;
    }
    await guarded(async () => {
      if (content !== m.content) {
        try {
          await gw.call(M.update, { id: m.id, content });
        } catch (e) {
          const code = errCode(e);
          if (code === "not_found") {
            // deleted in another window or by the assistant: close the editor and show the list as it is now
            setEditing(null);
            toast(mt("toastGone"), "error");
            await reload();
            return;
          }
          throw code === "duplicate" ? new Error(mt("editDuplicate")) : e;
        }
        toast(mt("toastUpdated"));
      }
      closeEdit(m.id);
      await reload();
    });
  }

  async function remove(m: MemoryEntry) {
    const ok = await showConfirmDialog({
      title: mt("deleteTitle"),
      message: mt("deleteMessage"),
      details: m.content,
      confirmLabel: mt("delete"),
      danger: true,
    });
    if (!ok) {
      return;
    }
    await guarded(async () => {
      const res = await gw.call<{ forgotten?: boolean }>(M.forget, { id: m.id });
      toast(res.forgotten === false ? mt("toastGone") : mt("toastDeleted"));
      await reload();
    });
  }

  // A switch keeps the position it was flipped to; when the change fails it is put back by hand, because the
  // saved value did not change and so the switch would not redraw.
  async function setUsed(m: MemoryEntry, used: boolean, input: HTMLInputElement | undefined) {
    const ok = await guarded(async () => {
      await gw.call(M.setDisabled, { id: m.id, disabled: !used });
      toast(used ? mt("toastOn") : mt("toastOff"));
    });
    if (ok) {
      await reload();
    } else if (input) {
      input.checked = !used;
    }
  }

  async function setScopeUsed(used: boolean, input: HTMLInputElement | undefined) {
    const s = parseScope(current());
    const ok = await guarded(async () => {
      await gw.call(M.setScopeEnabled, {
        scope: s.scope === "project" ? "project" : "personal",
        ...(s.projectKey ? { projectKey: s.projectKey } : {}),
        enabled: used,
      });
    });
    if (ok) {
      await reload();
    } else if (input) {
      input.checked = !used;
    }
  }

  async function clearScope() {
    const s = parseScope(current());
    if (s.scope === "all") {
      return;
    }
    const n = memoryCount(overview(), current());
    const ok = await showConfirmDialog({
      title: n === 1 ? mt("clearTitleOne") : mt("clearTitle", { n }),
      message: mt("clearMessage"),
      confirmLabel: mt("delete"),
      danger: true,
    });
    if (!ok) {
      return;
    }
    await guarded(async () => {
      const res = await gw.call<{ removed: number }>(M.clear, {
        scope: s.scope,
        ...(s.projectKey ? { projectKey: s.projectKey } : {}),
      });
      toast(res.removed === 1 ? mt("clearToastOne") : mt("clearToast", { n: res.removed }));
      setScope("all");
      await reload();
    });
  }

  async function exportAs(format: "json" | "markdown" | "copy") {
    await guarded(async () => {
      const res = await gw.call<{ content: string; filename: string; count: number }>(M.exportAll, {
        ...scopeParams(current()),
        format: format === "copy" ? "markdown" : format,
      });
      if (res.count === 0) {
        toast(mt("exportNone"), "error");
        return;
      }
      if (format === "copy") {
        try {
          await navigator.clipboard.writeText(res.content);
        } catch {
          throw new Error(mt("exportFailed", { e: mt("clipboardBlocked") }));
        }
        toast(res.count === 1 ? mt("exportCopiedOne") : mt("exportCopied", { n: res.count }));
        return;
      }
      const stamp = fileNameStamp(new Date());
      const file = res.filename.replace(/(\.\w+)$/, `-${stamp}$1`);
      if (downloadText(file, res.content, format === "json" ? "application/json" : "text/markdown")) {
        toast(res.count === 1 ? mt("exportDoneOne", { file }) : mt("exportDone", { n: res.count, file }));
      } else {
        throw new Error(mt("exportFailed", { e: mt("downloadBlocked") }));
      }
    });
  }

  const scopeOptions = () => {
    const ov = overview();
    const label = (name: string, n: number) => mt("scopeOptionCount", { label: name, n });
    return [
      { value: "all", label: label(mt("scopeAll"), ov?.total ?? 0) },
      { value: "personal", label: label(mt("scopePersonal"), ov?.personal.count ?? 0) },
      ...projects().map((p) => ({
        value: projectScopeValue(p.key),
        label: label(p.known ? mt("scopeProject", { name: p.name }) : mt("orphanProject", { name: p.name }), p.count),
      })),
    ];
  };
  const addOptions = () => [
    { value: "personal", label: mt("scopePersonal") },
    ...known().map((p) => ({ value: projectScopeValue(p.key), label: mt("scopeProject", { name: p.name }) })),
  ];

  const countText = () => {
    const list = entries() ?? [];
    // the server sends the newest rows up to its limit: count all of them, and say when some are not listed
    const n = Math.max(listTotal(), list.length);
    const base = n === 1 ? mt("countOne") : mt("countMany", { n });
    const off = offCount(list);
    const parts = [base];
    if (off > 0) {
      parts.push(mt("countOff", { n: off }));
    }
    if (n > list.length) {
      parts.push(mt("countTruncated", { shown: list.length, total: n }));
    }
    return parts.join(" · ");
  };

  return (
    <div class="pm-memory-page">
      <SettingsPageHeader
        title={mt("memTitle")}
        subtitle={mt("memSubtitle")}
        actions={
          <div class="pm-memory-actions">
            <button type="button" class="btn btn--sm" disabled={busy()} onClick={() => void exportAs("json")}>
              <Icon name="download" />
              {mt("exportJson")}
            </button>
            <button type="button" class="btn btn--sm" disabled={busy()} onClick={() => void exportAs("markdown")}>
              <Icon name="download" />
              {mt("exportMd")}
            </button>
            <button type="button" class="btn btn--sm btn--ghost" disabled={busy()} onClick={() => void exportAs("copy")}>
              <Icon name="copy" />
              {mt("exportCopy")}
            </button>
            <button type="button" class="btn btn--sm primary" onClick={() => gw.app.navigate("memory-import")}>
              <Icon name="archiveRestore" />
              {mt("importBtn")}
            </button>
          </div>
        }
      />
      <SettingsWorkspace>
        <Show
          when={gw.advertised(M.overview)}
          fallback={<SettingsUnavailable message={gw.connected() ? mt("unavailable") : mt("connecting")} />}
        >
          <div class="pm-memory-stack">
            <p class="pm-memory-hint">{mt("memIntro")}</p>
            <Show when={error()}>
              {(e) => (
                <InlineAlert tone="danger" onDismiss={() => setError(null)} dismissLabel={mt("close")} action={loadFailed() ? <RetryAction onRetry={() => void reload()} label={mt("retry")} /> : undefined}>
                  {e()}
                </InlineAlert>
              )}
            </Show>

            <SettingsSection title={mt("addTitle")}>
              <div class="settings-row settings-row--stacked">
                <form
                  class="pm-memory-add"
                  onSubmit={(event) => {
                    event.preventDefault();
                    void add();
                  }}
                >
                  <input
                    class="settings-input pm-memory-add__input"
                    type="text"
                    aria-label={mt("addTitle")}
                    placeholder={mt("addPlaceholder")}
                    value={text()}
                    maxlength={MAX_CHARS * 2}
                    onInput={(event) => setText(event.currentTarget.value)}
                  />
                  <label class="pm-memory-add__scope">
                    <span>{mt("saveTo")}</span>
                    <SettingsSelect
                      aria-label={mt("saveTo")}
                      value={addValue()}
                      options={addOptions()}
                      onChange={(event) => {
                        setAddDirty(true);
                        setAddScope(event.currentTarget.value);
                      }}
                    />
                  </label>
                  <button type="submit" class="btn btn--sm primary" disabled={busy() || !text().trim()}>
                    <Icon name="plus" />
                    {mt("add")}
                  </button>
                </form>
                <Show when={charCount(text()) > MAX_CHARS * 0.8}>
                  <span class="pm-memory-counter">{mt("chars", { n: charCount(text()) })}</span>
                </Show>
              </div>
            </SettingsSection>

            <SettingsSection
              title={mt("listTitle")}
              description={entries() ? countText() : undefined}
              actions={
                <div class="pm-memory-filters">
                  <SettingsSelect
                    aria-label={mt("show")}
                    value={current()}
                    options={scopeOptions()}
                    onChange={(event) => setScope(event.currentTarget.value)}
                  />
                  <div class="sessions-search pm-memory-search">
                    <span class="sessions-search__icon" aria-hidden="true">
                      <Icon name="search" />
                    </span>
                    <input
                      type="search"
                      class="sessions-search__input"
                      aria-label={mt("searchMemories")}
                      placeholder={mt("searchMemories")}
                      value={query()}
                      onInput={(event) => setQuery(event.currentTarget.value)}
                    />
                  </div>
                </div>
              }
            >
              <Show when={entries()} fallback={<Show when={!error()}><SettingsLoadingSkeleton rows={3} /></Show>}>
                {(list) => (
                  <Show
                    when={list().length > 0}
                    fallback={
                      <SettingsEmpty
                        message={
                          query().trim()
                            ? mt("noMatches", { q: query().trim() })
                            : parseScope(current()).scope === "project" && !selectedProject()
                              ? mt("noProjects")
                              : mt("noMemories")
                        }
                      />
                    }
                  >
                    <For each={list()} keyed={(m) => m.id}>
                      {(m) => {
                        let useSwitch: HTMLInputElement | undefined;
                        return (
                        <div class={["settings-row pm-memory-row", { "pm-memory-row--off": !m().active }]}>
                          <Show
                            when={editing() === m().id}
                            fallback={
                              <>
                                <div class="settings-row__text pm-memory-row__text">
                                  <span class="settings-row__title pm-memory-row__content">{m().content}</span>
                                  <span class="settings-row__desc pm-memory-row__meta">
                                    <span class="pm-memory-badge">
                                      {m().scope === "personal" ? mt("badgePersonal") : mt("badgeProject", { name: m().projectName ?? "" })}
                                    </span>
                                    <Show when={m().disabled}>
                                      <span class="pm-memory-badge pm-memory-badge--off">{mt("badgeOff")}</span>
                                    </Show>
                                    <Show when={!m().disabled && !m().scopeEnabled}>
                                      <span class="pm-memory-badge pm-memory-badge--off">
                                        {m().scope === "personal" ? mt("badgeOff") : mt("badgeProjectOff")}
                                      </span>
                                    </Show>
                                    <For each={m().tags}>{(tag) => <span class="pm-memory-badge pm-memory-badge--tag">{tag}</span>}</For>
                                    <span class="pm-memory-when">{formatWhen(m().updatedAt, locale())}</span>
                                  </span>
                                </div>
                                <div class="pm-memory-row__actions">
                                  <Switch
                                    size="sm"
                                    ariaLabel={`${mt("useMemory")}: ${m().content}`}
                                    checked={!m().disabled}
                                    disabled={busy()}
                                    inputRef={(el) => (useSwitch = el)}
                                    onChange={(used) => void setUsed(m(), used, useSwitch)}
                                  />
                                  <button
                                    type="button"
                                    class="btn btn--sm btn--ghost"
                                    data-memory-edit={m().id}
                                    aria-label={`${mt("edit")}: ${m().content}`}
                                    disabled={busy()}
                                    onClick={() => {
                                      setEditing(m().id);
                                      setEditText(m().content);
                                    }}
                                  >
                                    <Icon name="pencil" />
                                    {mt("edit")}
                                  </button>
                                  <button
                                    type="button"
                                    class="btn btn--sm btn--ghost danger"
                                    aria-label={`${mt("delete")}: ${m().content}`}
                                    disabled={busy()}
                                    onClick={() => void remove(m())}
                                  >
                                    <Icon name="trash" />
                                    {mt("delete")}
                                  </button>
                                </div>
                              </>
                            }
                          >
                            <form
                              class="pm-memory-edit"
                              onSubmit={(event) => {
                                event.preventDefault();
                                void saveEdit(m());
                              }}
                              onKeyDown={(event) => {
                                if (event.key === "Escape") {
                                  event.preventDefault();
                                  event.stopPropagation();
                                  closeEdit(m().id);
                                }
                              }}
                            >
                              <input
                                class="settings-input"
                                type="text"
                                aria-label={mt("editMemory")}
                                value={editText()}
                                maxlength={MAX_CHARS * 2}
                                ref={(el) => setTimeout(() => el.focus(), 0)}
                                onInput={(event) => setEditText(event.currentTarget.value)}
                              />
                              <button type="submit" class="btn btn--sm primary" disabled={busy() || !editText().trim()}>
                                {mt("save")}
                              </button>
                              <button type="button" class="btn btn--sm" onClick={() => closeEdit(m().id)}>
                                {mt("cancel")}
                              </button>
                            </form>
                          </Show>
                        </div>
                        );
                      }}
                    </For>
                  </Show>
                )}
              </Show>
            </SettingsSection>

            <Show when={parseScope(current()).scope === "personal"}>
              <SettingsSection title={mt("scopePersonal")}>
                <SettingsToggleRow
                  title={mt("useScopePersonal")}
                  description={mt("useScopePersonalDesc")}
                  checked={overview()?.personal.enabled ?? true}
                  disabled={busy()}
                  inputRef={(el) => (personalSwitch = el)}
                  onChange={(used) => void setScopeUsed(used, personalSwitch)}
                />
                <SettingsRow
                  title={mt("clearPersonal")}
                  control={
                    <button type="button" class="btn btn--sm danger" disabled={busy() || (overview()?.personal.count ?? 0) === 0} onClick={() => void clearScope()}>
                      <Icon name="trash" />
                      {mt("delete")}
                    </button>
                  }
                />
              </SettingsSection>
            </Show>

            <Show when={selectedProject()}>
              {(p) => (
                <SettingsSection title={mt("scopeProject", { name: p().name })} description={p().path ?? undefined}>
                  <SettingsToggleRow
                    title={mt("useScopeProject", { name: p().name })}
                    description={mt("useScopeProjectDesc")}
                    checked={p().enabled}
                    disabled={busy()}
                    inputRef={(el) => (projectSwitch = el)}
                    onChange={(used) => void setScopeUsed(used, projectSwitch)}
                  />
                  <SettingsRow
                    title={mt("clearProject")}
                    control={
                      <button type="button" class="btn btn--sm danger" disabled={busy() || p().count === 0} onClick={() => void clearScope()}>
                        <Icon name="trash" />
                        {mt("delete")}
                      </button>
                    }
                  />
                  <Show when={p().known}>
                    <div class="settings-row settings-row--stacked">
                      <span class="settings-row__title">{mt("instrTitle")}</span>
                      <span class="settings-row__desc">{mt("instrDesc")}</span>
                      <Show when={p().instructions.length > 0} fallback={<span class="pm-memory-note">{mt("instrNone")}</span>}>
                        <ul class="pm-memory-files">
                          <For each={p().instructions} keyed={(f) => f.path}>
                            {(f) => (
                              <li>
                                <code>{f().label}</code>
                                <span class="pm-memory-note">
                                  {mt("instrChars", { n: f().chars })}
                                  {f().truncated ? ` · ${mt("instrTruncated")}` : ""}
                                </span>
                              </li>
                            )}
                          </For>
                        </ul>
                      </Show>
                    </div>
                  </Show>
                </SettingsSection>
              )}
            </Show>
          </div>
        </Show>
      </SettingsWorkspace>
    </div>
  );
}
