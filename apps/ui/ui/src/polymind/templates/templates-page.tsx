// POLYMIND: Templates. Reusable prompt / agent presets (name, prompt, model, mode, project) kept on the gateway, with
// "start a chat from this template" and JSON import / export.
import { createEffect, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { HubPageHeader } from "../../components/solid/hub-page-header.tsx";
import { Icon } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { SettingsEmpty, SettingsLoadingSkeleton, SettingsPage, SettingsSection } from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { formatRelativeTimestamp } from "../../lib/format.ts";
import { CodingDialog } from "../coding/dialog.tsx";
import { openChatSession } from "../common/open-session.ts";
import { TEMPLATES_CHANGED } from "../coding/change-events.ts";
import { createLoader, errText, isProjectsChange, refreshOnEvents, useHubGateway } from "../common/rpc.ts";
import { sessionHubTabs, type SessionHubTab } from "../../pages/sessions/session-hub-tabs.ts";
import "../common/hub.css";
import {
  downloadJson,
  draftOf,
  draftProblem,
  emptyDraft,
  errorCode,
  errorKey,
  expectsInput,
  problemKey,
  startParams,
  type ImportProblem,
  type Template,
  type TemplateDraft,
} from "./logic.ts";
import { tt } from "./strings.ts";

type Listing = { templates: Template[]; max: number };
type ModelChoice = { ref: string; name: string; providerName: string; usable: boolean };
type ProjectChoice = { id: string; displayName: string };

const METHOD = "polymind.templates.list";
/** How many import problems are listed by name; the rest are counted. */
const SHOWN_PROBLEMS = 5;

/** A failed templates call in the UI language when the gateway gave a known code, else its own text. */
function failText(e: unknown): string {
  const key = errorKey(errorCode(e));
  return key ? tt(key) : errText(e);
}

/** The skipped entries of an import, worded in the UI language from the gateway's problem codes. */
function problemsText(problems: readonly ImportProblem[] | undefined, errors: readonly string[], skipped: number): string {
  const listed = problems && problems.length > 0
    ? problems.slice(0, SHOWN_PROBLEMS).map((p) => tt(problemKey(p.code), { i: p.index, limit: p.limit ?? "" }))
    : errors.slice(0, SHOWN_PROBLEMS);
  const rest = skipped - listed.length;
  return rest > 0 ? `${listed.join("; ")}${listed.length > 0 ? "; " : ""}${tt("probMore", { n: rest })}` : listed.join("; ");
}

export function TemplatesPage() {
  const { app, gw, advertised } = useHubGateway();
  const connected = () => app.gateway.snapshot.phase === "connected";
  const L = createLoader(() => gw.call<Listing>(METHOD, {}));
  const [models, setModels] = createSignal<ModelChoice[]>([]);
  const [projects, setProjects] = createSignal<ProjectChoice[]>([]);
  async function loadChoices() {
    try {
      const m = await gw.call<{ models: ModelChoice[] }>("polymind.models.list", {});
      setModels(m.models ?? []);
    } catch {
      setModels([]);
    }
    await loadProjects();
  }
  async function loadProjects() {
    try {
      const p = await gw.call<{ projects: ProjectChoice[] }>("projects.list", {});
      setProjects(p.projects ?? []);
    } catch {
      setProjects([]);
    }
  }
  createEffect(
    () => advertised(METHOD) && connected(),
    (ok) => {
      if (ok) {
        void L.load();
        void loadChoices();
      }
    },
  );
  // A project added, renamed or removed in another window.
  onCleanup(
    gw.onEvent((event, payload) => {
      if (isProjectsChange(event, payload) && advertised(METHOD) && connected()) {
        void loadProjects();
      }
    }),
  );
  const [notice, setNotice] = createSignal<{ tone: "success" | "danger" | "info"; text: string } | null>(null);
  const say = (tone: "success" | "danger" | "info", text: string) => {
    setNotice({ tone, text });
    if (tone !== "danger") {
      setTimeout(() => setNotice((n) => (n?.text === text ? null : n)), 5000);
    }
  };
  // A template saved, deleted or imported in another window: the server says so (S2-10), re-read quietly.
  refreshOnEvents(
    gw,
    [TEMPLATES_CHANGED],
    () => {
      if (advertised(METHOD) && connected()) {
        void L.load(true);
      }
    },
    250,
  );
  // Templates deleted or changed in another window: refresh quietly when this one comes back to the front.
  onSettled(() => {
    const refresh = () => {
      if (document.visibilityState === "visible" && advertised(METHOD) && connected()) {
        void L.load(true);
      }
    };
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
    };
  });

  // Actions guarded by plain flags: the busy signals below only drive the buttons, and a second click in the same
  // tick still reads their old value (Solid batches signal writes).
  const running = new Set<string>();
  async function once(key: string, fn: () => Promise<void>): Promise<void> {
    if (running.has(key)) {
      return;
    }
    running.add(key);
    try {
      await fn();
    } finally {
      running.delete(key);
    }
  }

  const [starting, setStarting] = createSignal<string | null>(null);

  const start = (t: Template) =>
    once("start", async () => {
      setStarting(t.id);
      try {
        const r = await gw.call<{ key: string; entry?: { agentId?: string } }>("sessions.create", startParams(t));
        void gw.call("polymind.templates.used", { id: t.id }).catch(() => undefined);
        // a prompt that waits for the user's text opens in the message box instead of being sent
        openChatSession(app, r.key, { agentId: r.entry?.agentId, ...(expectsInput(t.prompt) ? { draft: `${t.prompt.trim()}\n\n` } : {}) });
      } catch (e) {
        say("danger", tt("startFailed", { e: failText(e) }));
        void L.load(true);
      } finally {
        setStarting(null);
      }
    });

  // ----------------------------------------------------------------- edit
  const [editing, setEditing] = createSignal<{ id: string | null; draft: TemplateDraft } | null>(null);
  const [saving, setSaving] = createSignal(false);
  const [formError, setFormError] = createSignal<string | null>(null);
  const patchDraft = (patch: Partial<TemplateDraft>) => {
    const e = editing();
    if (e) {
      setEditing({ ...e, draft: { ...e.draft, ...patch } });
    }
  };
  function openEdit(t?: Template) {
    setFormError(null);
    setEditing(t ? { id: t.id, draft: draftOf(t) } : { id: null, draft: emptyDraft() });
  }
  const save = () => once("save", saveNow);
  async function saveNow() {
    const e = editing();
    if (!e) {
      return;
    }
    const problem = draftProblem(e.draft);
    if (problem) {
      setFormError(tt(problem));
      return;
    }
    setSaving(true);
    setFormError(null);
    try {
      await gw.call("polymind.templates.save", { ...(e.id ? { id: e.id } : {}), ...e.draft, projectId: e.draft.projectId || null });
      setEditing(null);
      say("success", tt("saved"));
      await L.load(true);
    } catch (err) {
      setFormError(failText(err));
    } finally {
      setSaving(false);
    }
  }
  // one copy per click: a second click while the first copy is being saved does nothing
  const [duplicating, setDuplicating] = createSignal<string | null>(null);
  const duplicate = (t: Template) => once("duplicate", () => duplicateNow(t));
  async function duplicateNow(t: Template) {
    setDuplicating(t.id);
    try {
      await gw.call("polymind.templates.save", { ...draftOf(t), name: tt("copySuffix", { name: t.name }), projectId: draftOf(t).projectId || null });
      await L.load(true);
    } catch (err) {
      say("danger", tt("actionFailed", { e: failText(err) }));
    } finally {
      setDuplicating(null);
    }
  }

  // --------------------------------------------------------------- delete
  const [del, setDel] = createSignal<Template | null>(null);
  const [deleting, setDeleting] = createSignal(false);
  const confirmDelete = () => once("delete", deleteNow);
  async function deleteNow() {
    const t = del();
    if (!t) {
      return;
    }
    setDeleting(true);
    try {
      await gw.call("polymind.templates.delete", { id: t.id });
      setDel(null);
      say("success", tt("deleted"));
      await L.load(true);
    } catch (err) {
      setDel(null);
      say("danger", tt("actionFailed", { e: failText(err) }));
    } finally {
      setDeleting(false);
    }
  }

  // ------------------------------------------------------- starters / io
  const [addingStarters, setAddingStarters] = createSignal(false);
  const addStarters = () => once("starters", addStartersNow);
  async function addStartersNow() {
    setAddingStarters(true);
    const sets: [Parameters<typeof tt>[0], Parameters<typeof tt>[0], Parameters<typeof tt>[0], "act" | "plan"][] = [
      ["s1Name", "s1Desc", "s1Prompt", "plan"],
      ["s2Name", "s2Desc", "s2Prompt", "plan"],
      ["s3Name", "s3Desc", "s3Prompt", "act"],
      ["s4Name", "s4Desc", "s4Prompt", "act"],
    ];
    try {
      for (const [n, d, p, mode] of sets.toReversed()) {
        await gw.call("polymind.templates.save", { name: tt(n), description: tt(d), prompt: tt(p), mode, model: "" });
      }
      say("success", tt("startersAdded", { n: sets.length }));
      await L.load(true);
    } catch (err) {
      say("danger", tt("actionFailed", { e: failText(err) }));
      await L.load(true);
    } finally {
      setAddingStarters(false);
    }
  }

  async function exportAll() {
    try {
      const r = await gw.call<{ templates: unknown[] }>("polymind.templates.export", {});
      if (r.templates.length === 0) {
        say("info", tt("expEmpty"));
        return;
      }
      downloadJson("polymind-templates.json", r);
      say("success", tt("expDone", { n: r.templates.length }));
    } catch (err) {
      say("danger", tt("actionFailed", { e: failText(err) }));
    }
  }

  const [importing, setImporting] = createSignal<{ text: string; busy: boolean; error: string | null } | null>(null);
  async function readFile(file: File | undefined) {
    if (!file) {
      return;
    }
    if (file.size > 5_000_000) {
      setImporting({ text: "", busy: false, error: tt("impTooBig") });
      return;
    }
    try {
      setImporting({ text: await file.text(), busy: false, error: null });
    } catch (err) {
      setImporting({ text: "", busy: false, error: tt("actionFailed", { e: failText(err) }) });
    }
  }
  const runImport = () => once("import", runImportNow);
  async function runImportNow() {
    const i = importing();
    if (!i || i.busy || !i.text.trim()) {
      return;
    }
    setImporting({ ...i, busy: true, error: null });
    try {
      const r = await gw.call<{ imported: number; skipped: number; errors: string[]; problems?: ImportProblem[] }>("polymind.templates.import", { json: i.text });
      setImporting(null);
      if (r.imported === 0 && r.skipped === 0) {
        say("info", tt("errNoTemplates"));
        return;
      }
      say(
        r.skipped > 0 && r.imported === 0 ? "danger" : "success",
        r.skipped > 0
          ? `${tt("impDone", { n: r.imported })} ${tt("impSkipped", { n: r.skipped, e: problemsText(r.problems, r.errors ?? [], r.skipped) })}`
          : tt("impDone", { n: r.imported }),
      );
      await L.load(true);
    } catch (err) {
      // the dialog may have been closed meanwhile: do not open it again just to show the error
      const now = importing();
      if (now) {
        setImporting({ ...now, busy: false, error: failText(err) });
      } else {
        say("danger", tt("actionFailed", { e: failText(err) }));
      }
    }
  }

  const modelLabel = (ref: string) => {
    if (!ref || ref === "auto") {
      return tt("modelAuto");
    }
    return models().find((m) => m.ref === ref)?.name ?? ref;
  };

  return (
    <div class="pm-tpl-page">
      <HubPageHeader<SessionHubTab>
        active="templates"
        wide
        tabs={sessionHubTabs("templates", (tab) => app.navigate(tab))}
        title={tt("title")}
        subtitle={tt("subtitle")}
        actions={
          <span class="pm-hub-actions">
            <button class="btn btn--sm" type="button" onClick={() => setImporting({ text: "", busy: false, error: null })}>{tt("import")}</button>
            <button class="btn btn--sm" type="button" disabled={(L.data()?.templates.length ?? 0) === 0} onClick={() => void exportAll()}>{tt("export")}</button>
            <button class="btn btn--sm primary" type="button" onClick={() => openEdit()}>
              <Icon name="fileText" /> {tt("newTemplate")}
            </button>
          </span>
        }
      />
      <SettingsWorkspace id="sessions-hub-panel">
        <SettingsPage wide>
          <div class="pm-hub">
            <Show
              when={advertised(METHOD)}
              fallback={
                connected() ? <SettingsEmpty message={tt("unavailable")} /> : <InlineAlert tone="warning" role="status">{tt("offline")}</InlineAlert>
              }
            >
              <Show when={notice()}>
                {(n) => (
                  <InlineAlert tone={n().tone} onDismiss={() => setNotice(null)} dismissLabel={tt("close")}>
                    {n().text}
                  </InlineAlert>
                )}
              </Show>
              <Show when={L.error()}>
                {(e) => (
                  <InlineAlert tone="danger" role="alert" action={<button class="btn btn--sm" type="button" onClick={() => void L.load()}>{tt("retry")}</button>}>
                    {tt("loadFailed", { e: e() })}
                  </InlineAlert>
                )}
              </Show>
              <Show when={L.data()} fallback={<Show when={!L.error()}><SettingsLoadingSkeleton label={tt("loading")} rows={3} /></Show>}>
                {(d) => (
                  <Show
                    when={d().templates.length > 0}
                    fallback={
                      <InlineAlert tone="info" title={tt("emptyTitle")} action={<button class="btn btn--sm primary" type="button" disabled={addingStarters()} onClick={() => void addStarters()}>{tt("addStarters")}</button>}>
                        {tt("emptyText")}
                      </InlineAlert>
                    }
                  >
                    <SettingsSection>
                      <For each={d().templates}>
                        {(t) => (
                          <div class="pm-hub-item">
                            <span class="pm-hub-item__main">
                              <span class="pm-hub-item__title"><strong>{t.name}</strong></span>
                              <Show when={t.description}>
                                <span class="pm-hub-item__meta">{t.description}</span>
                              </Show>
                              <span class="pm-hub-item__meta pm-tpl-excerpt">{t.prompt.length > 160 ? `${t.prompt.slice(0, 160)}…` : t.prompt}</span>
                              <span class="pm-hub-item__meta">
                                <span class={["pm-hub-badge", { "pm-hub-badge--warn": t.mode === "plan" }]}>{t.mode === "plan" ? tt("modePlan") : tt("modeAct")}</span>
                                <span class={{ "pm-hub-mono": Boolean(t.model) && t.model !== "auto" }}>{modelLabel(t.model)}</span>
                                <Show when={t.projectId}>
                                  <span>{t.projectMissing ? tt("projectGone") : tt("project", { name: t.projectName ?? "" })}</span>
                                </Show>
                                <Show when={(t.useCount ?? 0) > 0}>
                                  <span>
                                    {t.useCount === 1 ? tt("usedOne") : tt("usedN", { n: t.useCount ?? 0 })}
                                    <Show when={t.lastUsedAt}> · {tt("lastUsed", { t: formatRelativeTimestamp(t.lastUsedAt) })}</Show>
                                  </span>
                                </Show>
                              </span>
                            </span>
                            <span class="pm-hub-item__side">
                              <button class="btn btn--sm primary" type="button" disabled={starting() !== null} onClick={() => void start(t)}>
                                {starting() === t.id ? tt("starting") : tt("start")}
                              </button>
                              <button class="btn btn--sm" type="button" onClick={() => openEdit(t)}>{tt("edit")}</button>
                              <button class="btn btn--sm" type="button" disabled={duplicating() !== null} onClick={() => void duplicate(t)}>{tt("duplicate")}</button>
                              <button class="btn btn--sm danger" type="button" onClick={() => setDel(t)}>{tt("remove")}</button>
                            </span>
                          </div>
                        )}
                      </For>
                    </SettingsSection>
                  </Show>
                )}
              </Show>
            </Show>
          </div>
        </SettingsPage>
      </SettingsWorkspace>

      <Show when={editing()}>
        {(e) => (
          <CodingDialog
            title={e().id ? tt("dlgEditTitle") : tt("dlgNewTitle")}
            width="640px"
            onClose={() => setEditing(null)}
            footer={
              <>
                <button class="btn" type="button" onClick={() => setEditing(null)}>{tt("cancel")}</button>
                <button class="btn primary" type="button" disabled={saving()} onClick={() => void save()}>
                  {saving() ? tt("saving") : tt("save")}
                </button>
              </>
            }
          >
            <div class="pm-hub-form">
              <Show when={formError()}>
                {(m) => <InlineAlert tone="danger" role="alert">{m()}</InlineAlert>}
              </Show>
              <label class="pm-hub-field">
                <span>{tt("fName")}</span>
                <input class="settings-input" type="text" maxlength="80" value={e().draft.name} onInput={(ev) => patchDraft({ name: ev.currentTarget.value })} />
              </label>
              <label class="pm-hub-field">
                <span>{tt("fDesc")}</span>
                <input class="settings-input" type="text" maxlength="300" value={e().draft.description} onInput={(ev) => patchDraft({ description: ev.currentTarget.value })} />
              </label>
              <label class="pm-hub-field">
                <span>{tt("fPrompt")}</span>
                <textarea class="settings-input" maxlength="20000" placeholder={tt("fPromptPh")} value={e().draft.prompt} onInput={(ev) => patchDraft({ prompt: ev.currentTarget.value })} />
                <small class="pm-hub-muted">{tt("fPromptHint")}</small>
              </label>
              <div class="pm-hub-two">
                <label class="pm-hub-field">
                  <span>{tt("fModel")}</span>
                  <select class="settings-input" value={e().draft.model} onChange={(ev) => patchDraft({ model: ev.currentTarget.value })}>
                    <option value="" selected={!e().draft.model}>{tt("modelAuto")}</option>
                    <Show when={e().draft.model && !models().some((m) => m.ref === e().draft.model)}>
                      <option value={e().draft.model}>{e().draft.model}</option>
                    </Show>
                    <For each={models()}>
                      {(m) => (
                        <option value={m.ref} selected={m.ref === e().draft.model}>
                          {m.providerName} · {m.name} {m.usable ? "" : tt("notReady")}
                        </option>
                      )}
                    </For>
                  </select>
                </label>
                <label class="pm-hub-field">
                  <span>{tt("fMode")}</span>
                  <select class="settings-input" value={e().draft.mode} onChange={(ev) => patchDraft({ mode: ev.currentTarget.value as "act" | "plan" })}>
                    <option value="act" selected={e().draft.mode === "act"}>{tt("modeAct")}</option>
                    <option value="plan" selected={e().draft.mode === "plan"}>{tt("modePlan")}</option>
                  </select>
                </label>
              </div>
              <label class="pm-hub-field">
                <span>{tt("fProject")}</span>
                <select class="settings-input" value={e().draft.projectId} onChange={(ev) => patchDraft({ projectId: ev.currentTarget.value })}>
                  <option value="" selected={!e().draft.projectId}>{tt("noProject")}</option>
                  <For each={projects()}>{(p) => <option value={p.id} selected={p.id === e().draft.projectId}>{p.displayName}</option>}</For>
                </select>
              </label>
            </div>
          </CodingDialog>
        )}
      </Show>

      <Show when={del()}>
        {(t) => (
          <CodingDialog
            title={tt("delTitle")}
            width="460px"
            onClose={() => setDel(null)}
            footer={
              <>
                <button class="btn" type="button" onClick={() => setDel(null)}>{tt("cancel")}</button>
                <button class="btn danger" type="button" disabled={deleting()} onClick={() => void confirmDelete()}>{tt("delConfirm")}</button>
              </>
            }
          >
            <p>{tt("delText", { name: t().name })}</p>
          </CodingDialog>
        )}
      </Show>

      <Show when={importing()}>
        {(i) => (
          <CodingDialog
            title={tt("impTitle")}
            description={tt("impDesc")}
            width="600px"
            onClose={() => setImporting(null)}
            footer={
              <>
                <button class="btn" type="button" onClick={() => setImporting(null)}>{tt("cancel")}</button>
                <button class="btn primary" type="button" disabled={i().busy || !i().text.trim()} onClick={() => void runImport()}>
                  {i().busy ? tt("impRunning") : tt("impRun")}
                </button>
              </>
            }
          >
            <div class="pm-hub-form">
              <Show when={i().error}>
                {(m) => <InlineAlert tone="danger" role="alert">{m()}</InlineAlert>}
              </Show>
              <label class="pm-hub-field">
                <span>{tt("impFile")}</span>
                <input class="settings-input" type="file" accept="application/json,.json" disabled={i().busy} onChange={(ev) => void readFile(ev.currentTarget.files?.[0])} />
              </label>
              <label class="pm-hub-field">
                <span>{tt("impPaste")}</span>
                <textarea class="settings-input" spellcheck={false} value={i().text} disabled={i().busy} onInput={(ev) => setImporting({ ...i(), text: ev.currentTarget.value })} />
              </label>
            </div>
          </CodingDialog>
        )}
      </Show>
    </div>
  );
}
