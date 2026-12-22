// POLYMIND: Import memory. Paste text / Markdown / JSON or choose a file, review what was found (duplicates and too-long
// entries are flagged), untick what you do not want, then save. Nothing is written before the last click.
import { createEffect, createMemo, For, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { SettingsSelect } from "../../components/solid/settings-select.tsx";
import {
  SettingsEmpty,
  SettingsPageHeader,
  SettingsSection,
  SettingsUnavailable,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { showToast } from "../../lib/toast.ts";
import {
  addTarget,
  importable,
  importFormatForFile,
  importTooLarge,
  invalidJsonImport,
  parseScope,
  projectScopeValue,
  type ImportFormat,
  type ImportItem,
  type MemoryOverview,
} from "./logic.ts";
import { errText, MEMORY_METHODS as M, sig, useMemoryGateway } from "./store.ts";
import { mt } from "./strings.ts";
import "../../styles/config.css";
import "../../styles/sessions.css";
import "./memory.css";

const MAX_FILE_BYTES = 2_000_000;

type Preview = {
  format: "json" | "markdown";
  items: ImportItem[];
  counts: { new: number; duplicate: number; invalid: number };
  truncated: boolean;
};

type Done = { imported: number; duplicates: number; failed: number };

export function MemoryImportPage() {
  const gw = useMemoryGateway();
  const [text, setText] = sig("");
  const [format, setFormat] = sig<ImportFormat>("auto");
  const [destination, setDestination] = sig("personal");
  const [overview, setOverview] = sig<MemoryOverview | null>(null);
  const [preview, setPreview] = sig<Preview | null>(null);
  const [items, setItems] = sig<ImportItem[]>([]);
  const [excluded, setExcluded] = sig<ReadonlySet<number>>(new Set());
  const [busy, setBusy] = sig<"preview" | "import" | null>(null);
  const [error, setError] = sig<string | null>(null);
  const [fileName, setFileName] = sig<string | null>(null);
  const [done, setDone] = sig<Done | null>(null);
  let fileInput: HTMLInputElement | undefined;

  async function loadOverview() {
    try {
      setOverview(await gw.call<MemoryOverview>(M.overview));
    } catch {
      // the destination list just keeps "Personal"
    }
  }
  createEffect(
    () => gw.connected(),
    (ok) => {
      if (ok) {
        void loadOverview();
      }
    },
  );
  const projects = () => (overview()?.projects ?? []).filter((p) => p.known);

  const destinationOptions = () => [
    { value: "personal", label: mt("scopePersonal") },
    ...projects().map((p) => ({ value: projectScopeValue(p.key), label: mt("scopeProject", { name: p.name }) })),
  ];
  const chosen = createMemo(() => importable(items(), excluded()));
  // a project that was removed (or a folder that is no longer a project) falls back to personal
  const destinationValue = createMemo(() => addTarget(destination(), overview()));

  async function chooseFile(file: File | undefined) {
    if (!file) {
      return;
    }
    if (file.size > MAX_FILE_BYTES) {
      setError(mt("impFileTooBig"));
      return;
    }
    try {
      setText(await file.text());
      setFileName(file.name);
      setFormat(importFormatForFile(file.name));
      setPreview(null);
      setDone(null);
      setError(null);
    } catch (e) {
      setError(errText(e));
    }
  }

  async function review() {
    if (!text().trim()) {
      setError(mt("impPasteFirst"));
      return;
    }
    const dest = parseScope(destinationValue());
    const body = text().trim();
    if (importTooLarge(text())) {
      setPreview(null);
      setError(mt("impTextTooBig"));
      return;
    }
    if (invalidJsonImport(format(), body)) {
      setPreview(null);
      setError(mt("impBadJson"));
      return;
    }
    setBusy("preview");
    try {
      const res = await gw.call<Preview>(M.importPreview, {
        text: text(),
        format: format() === "text" ? "markdown" : format(),
        scope: dest.scope === "project" ? "project" : "personal",
        ...(dest.projectKey ? { projectKey: dest.projectKey } : {}),
      });
      setPreview(res.items.length === 0 ? null : res);
      setItems(res.items);
      setExcluded(new Set<number>());
      setDone(null);
      setError(res.items.length === 0 ? mt("impNoEntries") : null);
    } catch (e) {
      setPreview(null);
      setError(errText(e));
    } finally {
      setBusy(null);
    }
  }

  // Plain flag, not the signal: two clicks in one tick must import the list once, not twice.
  let importing = false;
  async function run() {
    const list = chosen();
    if (importing) {
      return;
    }
    if (list.length === 0) {
      setError(mt("impNothing"));
      return;
    }
    importing = true;
    setBusy("import");
    try {
      const res = await gw.call<{ imported: number; duplicates: number; failed: unknown[] }>(M.importRun, {
        items: list.map((i) => ({ content: i.content, tags: i.tags, scope: i.scope, projectKey: i.projectKey, ...(i.disabled ? { disabled: true } : {}) })),
      });
      const result = { imported: res.imported, duplicates: res.duplicates, failed: res.failed.length };
      setDone(result);
      setPreview(null);
      setItems([]);
      setText("");
      setFileName(null);
      setError(null);
      showToast({ message: result.imported === 1 ? mt("impDoneOne") : mt("impDone", { n: result.imported }), severity: "success" });
    } catch (e) {
      setError(errText(e));
    } finally {
      importing = false;
      setBusy(null);
    }
  }

  function toggle(index: number, include: boolean) {
    setExcluded((prev) => {
      const next = new Set(prev);
      if (include) {
        next.delete(index);
      } else {
        next.add(index);
      }
      return next;
    });
  }

  function editItem(index: number, content: string) {
    setItems((prev) => prev.map((i) => (i.index === index ? { ...i, content } : i)));
  }

  const statusLabel = (s: ImportItem["status"]) =>
    s === "new" ? mt("impNew") : s === "duplicate" ? mt("impDuplicate") : s === "tooLong" ? mt("impTooLong") : mt("impEmpty");

  return (
    <div class="pm-import-page">
      <SettingsPageHeader
        title={mt("impTitle")}
        subtitle={mt("impSubtitle")}
        actions={
          <button type="button" class="btn btn--sm" onClick={() => gw.app.navigate("memory")}>
            {mt("impViewMemory")}
          </button>
        }
      />
      <SettingsWorkspace>
        <Show
          when={gw.advertised(M.importPreview)}
          fallback={<SettingsUnavailable message={gw.connected() ? mt("unavailable") : mt("connecting")} />}
        >
          <div class="pm-memory-stack">
            <Show when={error()}>
              {(e) => (
                <InlineAlert tone="danger" onDismiss={() => setError(null)} dismissLabel={mt("close")}>
                  {e()}
                </InlineAlert>
              )}
            </Show>

            <Show when={done()}>
              {(d) => (
                <InlineAlert tone="success" role="status">
                  {[d().imported === 1 ? mt("impDoneOne") : mt("impDone", { n: d().imported }), d().duplicates === 1 ? mt("impDoneDupOne") : d().duplicates > 0 ? mt("impDoneDup", { d: d().duplicates }) : "", d().failed > 0 ? mt("impDoneFailed", { f: d().failed }) : ""]
                    .filter(Boolean)
                    .join(" ")}
                </InlineAlert>
              )}
            </Show>

            <Show when={!preview()}>
              <SettingsSection title={mt("impPaste")} description={mt("impPasteHint")}>
                <div class="settings-row settings-row--stacked">
                  <textarea
                    class="settings-input pm-import-text"
                    aria-label={mt("impTextLabel")}
                    spellcheck={false}
                    value={text()}
                    onInput={(event) => {
                      setText(event.currentTarget.value);
                      setFileName(null);
                    }}
                  />
                  <span class="pm-memory-note">{mt("impTip")}</span>
                  <div class="pm-import-controls">
                    <input
                      ref={(el) => (fileInput = el)}
                      type="file"
                      accept=".txt,.md,.markdown,.json,text/plain,text/markdown,application/json"
                      hidden
                      onChange={(event) => {
                        void chooseFile(event.currentTarget.files?.[0]);
                        event.currentTarget.value = "";
                      }}
                    />
                    <button type="button" class="btn btn--sm" onClick={() => fileInput?.click()}>
                      <Icon name="file" />
                      {mt("impChooseFile")}
                    </button>
                    <Show when={fileName()}>{(name) => <span class="pm-memory-note">{mt("impFileLoaded", { name: name() })}</span>}</Show>
                    <label class="pm-import-field">
                      <span>{mt("impFormat")}</span>
                      <SettingsSelect
                        aria-label={mt("impFormat")}
                        value={format()}
                        options={[
                          { value: "auto", label: mt("impFormatAuto") },
                          { value: "text", label: mt("impFormatText") },
                          { value: "json", label: mt("impFormatJson") },
                        ]}
                        onChange={(event) => setFormat(event.currentTarget.value as ImportFormat)}
                      />
                    </label>
                    <label class="pm-import-field" title={mt("impDestinationHint")}>
                      <span>{mt("impDestination")}</span>
                      <SettingsSelect
                        aria-label={mt("impDestination")}
                        value={destinationValue()}
                        options={destinationOptions()}
                        onChange={(event) => setDestination(event.currentTarget.value)}
                      />
                    </label>
                    <button type="button" class="btn btn--sm primary" disabled={busy() !== null || !text().trim()} onClick={() => void review()}>
                      {busy() === "preview" ? mt("impPreviewing") : mt("impPreview")}
                    </button>
                  </div>
                </div>
              </SettingsSection>
            </Show>

            <Show when={preview()}>
              {(pv) => (
                <SettingsSection
                  title={mt("impReviewTitle")}
                  description={`${mt("impReviewDesc")} ${pv().items.length === 1 ? mt("impFoundOne", { format: pv().format === "json" ? mt("impFormatNameJson") : mt("impFormatNameText") }) : mt("impFound", { format: pv().format === "json" ? mt("impFormatNameJson") : mt("impFormatNameText"), n: pv().items.length })}`}
                >
                  <Show when={pv().truncated}>
                    <div class="settings-row settings-row--stacked">
                      <InlineAlert tone="warning">{mt("impTruncated")}</InlineAlert>
                    </div>
                  </Show>
                  <Show when={items().length > 0} fallback={<SettingsEmpty message={mt("impNoEntries")} />}>
                    <For each={items()} keyed={(i) => i.index}>
                      {(item) => (
                        <div class={["settings-row pm-import-item", { "pm-import-item--skip": item().status !== "new" || excluded().has(item().index) }]}>
                          <input
                            type="checkbox"
                            aria-label={mt("impIncludeItem", { text: item().content.length > 80 ? `${item().content.slice(0, 80)}…` : item().content })}
                            checked={item().status === "new" && !excluded().has(item().index)}
                            disabled={item().status !== "new"}
                            onChange={(event) => toggle(item().index, event.currentTarget.checked)}
                          />
                          <div class="settings-row__text pm-memory-row__text">
                            <Show
                              when={item().status === "new"}
                              fallback={<span class="settings-row__title pm-memory-row__content">{item().content}</span>}
                            >
                              <input
                                class="settings-input"
                                type="text"
                                aria-label={mt("editMemory")}
                                value={item().content}
                                maxlength={2000}
                                onInput={(event) => editItem(item().index, event.currentTarget.value)}
                              />
                            </Show>
                            <span class="settings-row__desc pm-memory-row__meta">
                              <span class="pm-memory-badge">
                                {item().scope === "personal" ? mt("badgePersonal") : mt("badgeProject", { name: item().projectName ?? "" })}
                              </span>
                              <span class={["pm-memory-badge", item().status === "new" ? "pm-memory-badge--ok" : "pm-memory-badge--off"]}>
                                {statusLabel(item().status)}
                              </span>
                              <For each={item().tags}>{(tag) => <span class="pm-memory-badge pm-memory-badge--tag">{tag}</span>}</For>
                            </span>
                          </div>
                        </div>
                      )}
                    </For>
                  </Show>
                  <div class="settings-row">
                    <div class="pm-import-footer">
                      <button type="button" class="btn btn--sm primary" disabled={busy() !== null || chosen().length === 0} onClick={() => void run()}>
                        {busy() === "import" ? mt("impRunning") : chosen().length === 1 ? mt("impRunOne") : mt("impRun", { n: chosen().length })}
                      </button>
                      <button
                        type="button"
                        class="btn btn--sm"
                        disabled={busy() !== null}
                        onClick={() => {
                          setPreview(null);
                          setError(null);
                        }}
                      >
                        {mt("back")}
                      </button>
                    </div>
                  </div>
                </SettingsSection>
              )}
            </Show>
          </div>
        </Show>
      </SettingsWorkspace>
    </div>
  );
}
