// POLYMIND: Meetings. Create a meeting, add a recording (file or microphone) or a transcript, get a summary with
// decisions and action items from your own models, export it, link it to a project, send action items to a chat.
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { ShellLayoutBoundary } from "../../app/shell-layout-traits-solid.tsx";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { HubPageHeader } from "../../components/solid/hub-page-header.tsx";
import { Icon } from "../../components/solid/icon.tsx";
import { SettingsEmpty, SettingsPage, SettingsSection } from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { showToast } from "../../lib/toast.ts";
import { openChatSession } from "../common/open-session.ts";
import { errorMessage, formatBytes, useStudioGateway, type StudioGateway } from "../studio/api.ts";
import { Badge, ErrorNote, Field, SearchField, StudioDialog } from "../studio/ui.tsx";
import { CalendarPanel } from "./calendar-panel.tsx";
import { RecordPanel } from "./record-panel.tsx";
import { pm } from "./i18n.ts";
import { pmr } from "./record-i18n.ts";
import { serverError, serverText } from "./server-i18n.ts";
import { plainTitle } from "../chat/titles.ts";
import {
  clock,
  downloadText,
  extensionForMime,
  foldText,
  fromLocalInput,
  linesOf,
  meetingDateText,
  modelOptions,
  parseParticipants,
  readAsBase64,
  recorderMime,
  segmentsToText,
  speakerKey,
  statusKey,
  toLocalInput,
  type ActionItem,
  type Meeting,
  type MeetingRow,
  type ModelOption,
} from "./logic.ts";
import "../../styles/config.css";
import "../../styles/sessions.css";
import "../studio/studio.css";
import "./meetings.css";

const MAX_UPLOAD = 64 * 1024 * 1024;

type Project = { id: string; name: string };
type TxModel = { ref: string; name: string; free: boolean; needsKey: boolean; local: boolean };
type Capabilities = { transcription: { available: boolean; models: TxModel[] } };
type SessionRow = { key: string; title: string };

const dateText = (ms: number) => meetingDateText(ms, getLocale());

function speakerLabel(speaker: string | null | undefined): string {
  const key = speakerKey(speaker);
  return key ? pmr(key === "you" ? "live.you" : "live.others") : (speaker ?? "");
}

function statusBadgeKind(key: ReturnType<typeof statusKey>): "ok" | "warn" | "muted" {
  if (key === "summarized") {
    return "ok";
  }
  if (key === "failed" || key === "transcribing" || key === "recording") {
    return "warn";
  }
  return "muted";
}

function idFromSearch(search: string): string {
  try {
    return new URLSearchParams(search).get("id") ?? "";
  } catch {
    return "";
  }
}

/** `search` is the route's query (`?id=`); it changes without a remount when a link opens another meeting. */
export function MeetingsPage(props: { search?: string }) {
  const initialId = () => idFromSearch(props.search ?? window.location.search);
  const gw = useStudioGateway();
  const [rows, setRows] = createSignal<MeetingRow[] | null>(null);
  const [query, setQuery] = createSignal("");
  const [selected, setSelected] = createSignal(initialId());
  const [detail, setDetail] = createSignal<Meeting | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [projects, setProjects] = createSignal<Project[]>([]);
  const [caps, setCaps] = createSignal<Capabilities | null>(null);
  const [models, setModels] = createSignal<ModelOption[]>([]);
  const [form, setForm] = createSignal<"new" | "edit" | null>(null);

  const fail = (e: unknown) => showToast({ message: pm("common.failed", { message: serverError(e) }), severity: "error" });

  // Searches and refreshes overlap: only the newest list request may publish (a slow older search must not win).
  let listSeq = 0;
  async function loadList() {
    const seq = ++listSeq;
    try {
      const res = await gw.call<{ meetings: MeetingRow[] }>("polymind.meetings.list", { query: query().trim() || undefined });
      if (seq !== listSeq) {
        return;
      }
      setRows(Array.isArray(res?.meetings) ? res.meetings : []);
      setError(null);
    } catch (e) {
      if (seq !== listSeq) {
        return;
      }
      setError(serverError(e));
      setRows((p) => p ?? []);
    }
  }
  async function loadDetail(id: string, quiet = false) {
    try {
      const res = await gw.call<{ meeting: Meeting }>("polymind.meetings.get", { id });
      if (selected() === id) {
        setDetail(res.meeting);
      }
      if (!quiet) {
        setError(null);
      }
    } catch (e) {
      if (selected() === id) {
        setDetail(null);
        if (!quiet) {
          select("");
        }
      }
      if (!quiet) {
        setError(serverError(e));
      }
    }
  }
  function select(id: string) {
    setSelected(id);
    setDetail(null);
    try {
      const url = new URL(window.location.href);
      if (id) {
        url.searchParams.set("id", id);
      } else {
        url.searchParams.delete("id");
      }
      window.history.replaceState(window.history.state, "", url);
    } catch {
      // history is best effort
    }
    if (id) {
      void loadDetail(id);
    }
  }
  /** A fresh copy of one meeting from a mutation: keeps the list and the open detail in sync. */
  function applyMeeting(m: Meeting) {
    if (selected() === m.id) {
      setDetail(m);
    }
    void loadList();
  }

  createEffect(
    () => gw.revision(),
    () => {
      if (!gw.connected()) {
        return;
      }
      void loadList();
      if (selected()) {
        void loadDetail(selected());
      }
      gw.call<Capabilities>("polymind.meetings.capabilities").then(setCaps).catch(() => setCaps(null));
      gw.call<{ projects?: { id: string; displayName?: string; name?: string }[] }>("projects.list")
        .then((res) => setProjects((res.projects ?? []).map((p) => ({ id: p.id, name: p.displayName ?? p.name ?? p.id }))))
        .catch(() => setProjects([]));
      gw.call<Parameters<typeof modelOptions>[0]>("models.list")
        .then((res) => setModels(modelOptions(res)))
        .catch(() => setModels([]));
    },
  );
  // Search is server side (it looks into transcripts too).
  createEffect(
    () => query(),
    () => {
      if (gw.connected()) {
        const t = setTimeout(() => void loadList(), 200);
        return () => clearTimeout(t);
      }
      return undefined;
    },
  );
  // While a recording is being transcribed, poll the meeting.
  createEffect(
    () => detail()?.status,
    (status) => {
      if (status === "transcribing" && gw.connected()) {
        const id = detail()?.id;
        const timer = setInterval(() => {
          if (id && selected() === id) {
            void loadDetail(id, true).then(() => {
              if (detail()?.status !== "transcribing") {
                void loadList();
              }
            });
          }
        }, 2000);
        return () => clearInterval(timer);
      }
      return undefined;
    },
  );

  // A link to another meeting while the page is open (banner "Open meeting", detected-meeting toast).
  createEffect(
    () => idFromSearch(props.search ?? ""),
    (id) => {
      if (!id || id === selected()) {
        return;
      }
      if (gw.connected()) {
        select(id);
      } else {
        // Loaded by the connection effect once the gateway is back.
        setSelected(id);
        setDetail(null);
      }
    },
  );

  const projectName = (id?: string | null) => projects().find((p) => p.id === id)?.name ?? null;

  return (
    <ShellLayoutBoundary traits={{ settingsPage: true, settingsWide: true, settingsWorkspace: true }}>
      <HubPageHeader
        active="meetings"
        title={pm("title")}
        subtitle={pm("subtitle")}
        wide
        actions={
          <button type="button" class="btn primary" disabled={!gw.connected()} onClick={() => setForm("new")}>
            <Icon name="plus" />
            {pm("new")}
          </button>
        }
      />
      <SettingsWorkspace id="meetings-panel">
        <SettingsPage wide>
          <Show
            when={gw.connected()}
            fallback={
              <div class="settings-empty" role="status">
                {pm("common.disconnected")}
              </div>
            }
          >
            <ErrorNote message={error()} onRetry={() => void loadList()} />
            <CalendarPanel onOpenMeeting={select} onMeetingsChanged={() => void loadList()} />
            <div class="meetings-layout">
              <aside class="meetings-list" aria-label={pm("list.aria")}>
                <div class="meetings-list__tools">
                  <SearchField label={pm("search")} value={query()} onInput={setQuery} />
                  <button type="button" class="btn btn--sm btn--ghost" title={pm("refresh")} aria-label={pm("refresh")} onClick={() => void loadList()}>
                    <Icon name="repeat" />
                  </button>
                </div>
                <Show when={rows()} fallback={<p class="studio-note">{pm("common.loading")}</p>}>
                  {(list) => (
                    <Show
                      when={list().length > 0}
                      fallback={<SettingsEmpty message={query().trim() ? pm("list.noMatch") : pm("list.empty")} />}
                    >
                      <ul class="meetings-rows">
                        <For each={list()} keyed={(r) => r.id}>
                          {(r) => {
                            const key = () => statusKey(r());
                            return (
                              <li>
                                <button
                                  type="button"
                                  class={["meetings-row", { "meetings-row--active": selected() === r().id }]}
                                  aria-current={selected() === r().id ? "true" : undefined}
                                  onClick={() => select(r().id)}
                                >
                                  <span class="meetings-row__title">{r().title}</span>
                                  <span class="meetings-row__meta">
                                    {dateText(r().date)}
                                    <Show when={r().participants.length > 0}>
                                      {" · "}
                                      {pm("list.participants", { n: r().participants.length })}
                                    </Show>
                                    <Show when={r().actionOpen > 0}>
                                      {" · "}
                                      {pm("list.openActions", { n: r().actionOpen })}
                                    </Show>
                                  </span>
                                  <span class="meetings-row__badges">
                                    <Badge kind={statusBadgeKind(key())}>{pm(`status.${key()}`)}</Badge>
                                    <Show when={r().projectName}>
                                      <Badge>{r().projectName}</Badge>
                                    </Show>
                                  </span>
                                </button>
                              </li>
                            );
                          }}
                        </For>
                      </ul>
                    </Show>
                  )}
                </Show>
              </aside>
              <section class="meetings-detail">
                <Show when={detail()} fallback={<Show when={!selected()}><SettingsEmpty message={pm("list.pick")} /></Show>}>
                  {(m) => (
                    <MeetingDetail
                      gateway={gw}
                      meeting={m()}
                      projectName={m().projectName ?? projectName(m().projectId)}
                      caps={caps()}
                      models={models()}
                      onChange={applyMeeting}
                      onEdit={() => setForm("edit")}
                      onDeleted={() => {
                        select("");
                        void loadList();
                      }}
                      fail={fail}
                    />
                  )}
                </Show>
              </section>
            </div>
          </Show>
        </SettingsPage>
      </SettingsWorkspace>
      <Show when={form()}>
        {(mode) => (
          <MeetingFormDialog
            gateway={gw}
            meeting={mode() === "edit" ? detail() : null}
            projects={projects()}
            onClose={() => setForm(null)}
            onSaved={(m, created) => {
              setForm(null);
              if (created) {
                select(m.id);
                setDetail(m);
              } else {
                applyMeeting(m);
              }
              void loadList();
            }}
          />
        )}
      </Show>
    </ShellLayoutBoundary>
  );
}

// ------------------------------------------------------------------ create / edit dialog

function MeetingFormDialog(props: {
  gateway: StudioGateway;
  meeting: Meeting | null;
  projects: Project[];
  onClose: () => void;
  onSaved: (m: Meeting, created: boolean) => void;
}) {
  const editing = props.meeting;
  const [title, setTitle] = createSignal(editing?.title ?? "");
  const [date, setDate] = createSignal(toLocalInput(editing?.date ?? Date.now()));
  const [people, setPeople] = createSignal((editing?.participants ?? []).join(", "));
  const [projectId, setProjectId] = createSignal(editing?.projectId ?? "");
  const [transcript, setTranscript] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [err, setErr] = createSignal<string | null>(null);
  let fileInput: HTMLInputElement | undefined;

  async function importFile(file: File | undefined) {
    if (!file) {
      return;
    }
    try {
      setTranscript(await file.text());
      if (!title().trim()) {
        setTitle(file.name.replace(/\.[^.]+$/u, ""));
      }
    } catch (e) {
      setErr(errorMessage(e));
    }
  }
  async function submit() {
    if (!title().trim()) {
      setErr(pm("form.needTitle"));
      return;
    }
    setBusy(true);
    setErr(null);
    try {
      const params: Record<string, unknown> = {
        title: title().trim(),
        // A cleared date field keeps the meeting's date (a new meeting gets "now").
        date: fromLocalInput(date()) ?? editing?.date ?? Date.now(),
        participants: parseParticipants(people()),
        projectId: projectId() || null,
      };
      if (editing) {
        const res = await props.gateway.call<{ meeting: Meeting }>("polymind.meetings.update", { id: editing.id, ...params });
        props.onSaved(res.meeting, false);
      } else {
        if (transcript().trim()) {
          params.transcript = transcript();
        }
        const res = await props.gateway.call<{ meeting: Meeting }>("polymind.meetings.create", params);
        props.onSaved(res.meeting, true);
      }
    } catch (e) {
      setErr(serverError(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <StudioDialog
      label={editing ? pm("form.editTitle") : pm("form.newTitle")}
      width={560}
      busy={busy()}
      onClose={props.onClose}
      footer={
        <>
          <button type="button" class="btn" disabled={busy()} onClick={props.onClose}>
            {pm("common.cancel")}
          </button>
          <button type="button" class="btn primary" disabled={busy()} onClick={() => void submit()}>
            {editing ? pm("common.save") : pm("common.create")}
          </button>
        </>
      }
    >
      <ErrorNote message={err()} />
      <Field label={pm("form.title")}>
        <input
          class="settings-input"
          type="text"
          maxlength={200}
          placeholder={pm("form.titlePlaceholder")}
          value={title()}
          onInput={(e) => setTitle(e.currentTarget.value)}
        />
      </Field>
      <div class="meetings-grid2">
        <Field label={pm("form.date")}>
          <input class="settings-input" type="datetime-local" value={date()} onInput={(e) => setDate(e.currentTarget.value)} />
        </Field>
        <Field label={pm("form.project")} hint={pm("form.projectHint")}>
          <select class="settings-select settings-input" value={projectId()} onChange={(e) => setProjectId(e.currentTarget.value)}>
            <option value="">{pm("common.none")}</option>
            <For each={props.projects}>{(p) => <option value={p.id}>{p.name}</option>}</For>
          </select>
        </Field>
      </div>
      <Field label={pm("form.participants")} hint={pm("form.participantsHint")}>
        <input class="settings-input" type="text" value={people()} onInput={(e) => setPeople(e.currentTarget.value)} />
      </Field>
      <Show when={!editing}>
        <Field label={pm("form.transcript")} hint={pm("form.transcriptHint")}>
          <textarea
            class="settings-input studio-textarea"
            rows={6}
            value={transcript()}
            onInput={(e) => setTranscript(e.currentTarget.value)}
          />
        </Field>
        <div>
          <input
            ref={fileInput}
            type="file"
            hidden
            accept=".txt,.md,.vtt,.srt,.text,text/plain"
            onChange={(e) => {
              void importFile(e.currentTarget.files?.[0]);
              e.currentTarget.value = "";
            }}
          />
          <button type="button" class="btn btn--sm" onClick={() => fileInput?.click()}>
            <Icon name="download" />
            {pm("form.importFile")}
          </button>
        </div>
      </Show>
    </StudioDialog>
  );
}

// ------------------------------------------------------------------ detail

function MeetingDetail(props: {
  gateway: StudioGateway;
  meeting: Meeting;
  projectName: string | null;
  caps: Capabilities | null;
  models: ModelOption[];
  onChange: (m: Meeting) => void;
  onEdit: () => void;
  onDeleted: () => void;
  fail: (e: unknown) => void;
}) {
  const gw = props.gateway;
  const m = () => props.meeting;
  const [exportOpen, setExportOpen] = createSignal(false);
  let menuBox: HTMLSpanElement | undefined;
  let menuButton: HTMLButtonElement | undefined;
  // The export menu closes on Escape (focus back on its button) and on a click anywhere outside it.
  createEffect(
    () => exportOpen(),
    (open) => {
      if (!open) {
        return undefined;
      }
      const onDown = (e: PointerEvent) => {
        if (menuBox && e.target instanceof Node && !menuBox.contains(e.target)) {
          setExportOpen(false);
        }
      };
      const onKey = (e: KeyboardEvent) => {
        if (e.key === "Escape") {
          e.preventDefault();
          setExportOpen(false);
          menuButton?.focus();
        }
      };
      document.addEventListener("pointerdown", onDown, true);
      document.addEventListener("keydown", onKey, true);
      return () => {
        document.removeEventListener("pointerdown", onDown, true);
        document.removeEventListener("keydown", onKey, true);
      };
    },
  );

  async function patch(params: Record<string, unknown>): Promise<boolean> {
    try {
      const res = await gw.call<{ meeting: Meeting }>("polymind.meetings.update", { id: m().id, ...params });
      props.onChange(res.meeting);
      return true;
    } catch (e) {
      props.fail(e);
      return false;
    }
  }
  async function exportAs(format: "markdown" | "txt" | "json") {
    setExportOpen(false);
    try {
      const res = await gw.call<{ filename: string; mimeType: string; text: string }>("polymind.meetings.export", {
        id: m().id,
        format,
      });
      downloadText(res.filename, res.mimeType, res.text);
      showToast({ message: pm("detail.exported", { name: res.filename }), severity: "success" });
    } catch (e) {
      props.fail(e);
    }
  }
  async function remove() {
    const ok = await showConfirmDialog({
      title: pm("detail.deleteTitle", { name: m().title }),
      message: pm("detail.deleteMessage"),
      confirmLabel: pm("common.delete"),
      danger: true,
    });
    if (!ok) {
      return;
    }
    try {
      await gw.call("polymind.meetings.delete", { id: m().id });
      showToast({ message: pm("detail.deleted"), severity: "success" });
      props.onDeleted();
    } catch (e) {
      props.fail(e);
    }
  }

  return (
    <div class="studio-stack">
      <header class="meetings-head">
        <div class="meetings-head__text">
          <h2 class="meetings-head__title">{m().title}</h2>
          <p class="meetings-head__meta">
            {dateText(m().date)}
            <Show when={m().participants.length > 0}>
              {" · "}
              {m().participants.join(", ")}
            </Show>
            <Show when={props.projectName}>
              {(name) => (
                <>
                  {" · "}
                  {pm("detail.project", { name: name() })}
                </>
              )}
            </Show>
          </p>
        </div>
        <div class="meetings-head__actions">
          <button type="button" class="btn btn--sm" onClick={props.onEdit}>
            <Icon name="pencil" />
            {pm("detail.edit")}
          </button>
          <span class="meetings-menu" ref={menuBox}>
            <button
              ref={menuButton}
              type="button"
              class="btn btn--sm"
              aria-haspopup="menu"
              aria-expanded={exportOpen() ? "true" : "false"}
              onClick={() => setExportOpen(!exportOpen())}
            >
              <Icon name="download" />
              {pm("detail.export")}
            </button>
            <Show when={exportOpen()}>
              <div class="meetings-menu__list" role="menu">
                <button type="button" role="menuitem" class="meetings-menu__item" onClick={() => void exportAs("markdown")}>
                  {pm("detail.exportMd")}
                </button>
                <button type="button" role="menuitem" class="meetings-menu__item" onClick={() => void exportAs("txt")}>
                  {pm("detail.exportTxt")}
                </button>
                <button type="button" role="menuitem" class="meetings-menu__item" onClick={() => void exportAs("json")}>
                  {pm("detail.exportJson")}
                </button>
              </div>
            </Show>
          </span>
          <button type="button" class="btn btn--sm btn--ghost danger" onClick={() => void remove()}>
            <Icon name="trash" />
            {pm("common.delete")}
          </button>
        </div>
      </header>

      <TranscriptSection {...props} meeting={m()} patch={patch} />
      <SummarySection {...props} meeting={m()} patch={patch} />
      <NotesSection meeting={m()} patch={patch} />
    </div>
  );
}

// ------------------------------------------------------------------ summary + action items

function SummarySection(props: {
  gateway: StudioGateway;
  meeting: Meeting;
  models: ModelOption[];
  onChange: (m: Meeting) => void;
  fail: (e: unknown) => void;
  patch: (params: Record<string, unknown>) => Promise<boolean>;
}) {
  const gw = props.gateway;
  const [model, setModel] = createSignal("");
  const [language, setLanguage] = createSignal(getLocale() === "tr" ? "tr" : "en");
  const [busy, setBusy] = createSignal(false);
  const [failure, setFailure] = createSignal<string | null>(null);
  const [editing, setEditing] = createSignal(false);
  const [newItem, setNewItem] = createSignal("");
  const [sessions, setSessions] = createSignal<SessionRow[]>([]);
  const [session, setSession] = createSignal("main");
  const [sending, setSending] = createSignal(false);
  const s = () => props.meeting.summary ?? null;
  const hasTranscript = () => props.meeting.segments.length > 0;

  createEffect(
    () => props.meeting.id,
    () => {
      gw.call<{ sessions?: { key: string; label?: string | null; displayName?: string }[] }>("sessions.list", {
        excludeSubagents: true,
        limit: 60,
      })
        .then((res) =>
          setSessions(
            (res.sessions ?? [])
              .filter((r) => r.key && !/:main$/u.test(r.key))
              .map((r) => ({ key: r.key, title: plainTitle(r.label || r.displayName) || r.key })),
          ),
        )
        .catch(() => setSessions([]));
    },
  );

  async function generate() {
    setBusy(true);
    setFailure(null);
    try {
      const res = await gw.call<{ meeting: Meeting }>("polymind.meetings.summarize", {
        id: props.meeting.id,
        model: model() || undefined,
        language: language(),
      });
      props.onChange(res.meeting);
    } catch (e) {
      setFailure(pm("summary.failed", { message: serverError(e) }));
    } finally {
      setBusy(false);
    }
  }
  const items = () => s()?.actionItems ?? [];
  // Each change sends the whole list, built from the list on screen. Two quick clicks before the first answer would
  // build the second list from the stale one and undo the first change, so the list is locked while a save runs.
  const [itemsBusy, setItemsBusy] = createSignal(false);
  async function saveItems(next: Array<ActionItem | { text: string }>): Promise<boolean> {
    if (itemsBusy()) {
      return false;
    }
    setItemsBusy(true);
    try {
      return await props.patch({ summary: { actionItems: next } });
    } finally {
      setItemsBusy(false);
    }
  }
  const toggle = (id: string) => void saveItems(items().map((a) => (a.id === id ? { ...a, done: !a.done } : a)));
  const removeItem = (id: string) => void saveItems(items().filter((a) => a.id !== id));
  async function addItem() {
    const text = newItem().trim();
    if (!text) {
      return;
    }
    if (await saveItems([...items(), { text }])) {
      setNewItem("");
    }
  }
  async function send() {
    setSending(true);
    try {
      const res = await gw.call<{ sent: number; sessionKey: string }>("polymind.meetings.sendActionItems", {
        id: props.meeting.id,
        sessionKey: session(),
      });
      showToast({
        message: pm("actions.sent", { n: res.sent }),
        severity: "success",
        actionLabel: pm("actions.openChat"),
        onAction: () => openChatSession(gw.app, res.sessionKey),
      });
    } catch (e) {
      props.fail(e);
    } finally {
      setSending(false);
    }
  }
  const openItems = () => items().filter((a) => !a.done).length;

  return (
    <>
      <SettingsSection title={pm("summary.title")} description={pm("summary.hint")}>
        <div class="meetings-pad">
          <div class="meetings-toolbar">
            <label class="meetings-inline">
              <span>{pm("summary.model")}</span>
              <select class="settings-select settings-input" value={model()} onChange={(e) => setModel(e.currentTarget.value)}>
                <option value="">{pm("summary.modelAuto")}</option>
                <For each={props.models}>{(o) => <option value={o.ref}>{`${o.providerName} · ${o.name}`}</option>}</For>
              </select>
            </label>
            <label class="meetings-inline">
              <span>{pm("summary.language")}</span>
              <select class="settings-select settings-input" value={language()} onChange={(e) => setLanguage(e.currentTarget.value)}>
                <option value="en">English</option>
                <option value="tr">Türkçe</option>
                <option value="de">Deutsch</option>
                <option value="fr">Français</option>
                <option value="es">Español</option>
              </select>
            </label>
            <button
              type="button"
              class="btn primary"
              disabled={busy() || !hasTranscript()}
              title={hasTranscript() ? undefined : pm("summary.needTranscript")}
              onClick={() => void generate()}
            >
              <Icon name="wandSparkles" />
              {busy() ? pm("summary.generating") : s() ? pm("summary.regenerate") : pm("summary.generate")}
            </button>
            <Show when={s()}>
              <button type="button" class="btn btn--sm" onClick={() => setEditing(true)}>
                <Icon name="pencil" />
                {pm("summary.editSummary")}
              </button>
            </Show>
          </div>
          <ErrorNote message={failure()} />
          <Show when={s()} fallback={<p class="studio-note">{hasTranscript() ? pm("summary.empty") : pm("summary.needTranscript")}</p>}>
            {(sum) => (
              <div class="meetings-summary">
                <Show when={sum().source === "heuristic"}>
                  <p class="studio-note" role="note">
                    {pm("summary.heuristic")}
                  </p>
                </Show>
                <h3 class="meetings-h3">{pm("summary.overview")}</h3>
                <p class="meetings-overview">{sum().overview}</p>
                <h3 class="meetings-h3">{pm("summary.decisions")}</h3>
                <Show when={sum().decisions.length > 0} fallback={<p class="studio-note">{pm("summary.noDecisions")}</p>}>
                  <ul class="meetings-bullets">
                    <For each={sum().decisions}>{(d) => <li>{d}</li>}</For>
                  </ul>
                </Show>
                <h3 class="meetings-h3">{pm("summary.risks")}</h3>
                <Show when={sum().risks.length > 0} fallback={<p class="studio-note">{pm("summary.noRisks")}</p>}>
                  <ul class="meetings-bullets">
                    <For each={sum().risks}>{(d) => <li>{d}</li>}</For>
                  </ul>
                </Show>
                <Show when={sum().model}>
                  {(name) => {
                    // POLYMIND: the catalog name ("Claude Code · Haiku"), not the raw ref
                    const known = () => props.models.find((o) => o.ref === name());
                    return <p class="studio-note">{pm("summary.byModel", { model: known() ? `${known()!.providerName} · ${known()!.name}` : name() })}</p>;
                  }}
                </Show>
              </div>
            )}
          </Show>
        </div>
      </SettingsSection>

      <SettingsSection title={pm("actions.title")} count={items().length}>
        <div class="meetings-pad">
          <Show when={items().length > 0} fallback={<p class="studio-note">{pm("actions.empty")}</p>}>
            <ul class="meetings-actions">
              <For each={items()} keyed={(a) => a.id}>
                {(a) => (
                  <li class="meetings-action">
                    <label class="meetings-action__main">
                      <input type="checkbox" checked={a().done} disabled={itemsBusy()} onChange={() => toggle(a().id)} />
                      <span class={{ "meetings-action__done": a().done }}>{a().text}</span>
                    </label>
                    <span class="meetings-action__chips">
                      <Show when={a().owner}>
                        <Badge>{pm("actions.owner", { name: a().owner ?? "" })}</Badge>
                      </Show>
                      <Show when={a().due}>
                        <Badge>{pm("actions.due", { date: a().due ?? "" })}</Badge>
                      </Show>
                    </span>
                    <button
                      type="button"
                      class="btn btn--sm btn--ghost"
                      title={pm("actions.remove")}
                      aria-label={pm("actions.remove")}
                      disabled={itemsBusy()}
                      onClick={() => removeItem(a().id)}
                    >
                      <Icon name="x" />
                    </button>
                  </li>
                )}
              </For>
            </ul>
          </Show>
          <form
            class="meetings-add"
            onSubmit={(e) => {
              e.preventDefault();
              void addItem();
            }}
          >
            <input
              class="settings-input"
              type="text"
              placeholder={pm("actions.addPlaceholder")}
              aria-label={pm("actions.addPlaceholder")}
              value={newItem()}
              onInput={(e) => setNewItem(e.currentTarget.value)}
            />
            <button type="submit" class="btn btn--sm" disabled={!newItem().trim() || itemsBusy()}>
              <Icon name="plus" />
              {pm("actions.add")}
            </button>
          </form>
          <Show when={items().length > 0}>
            <div class="meetings-send">
              <div>
                <strong>{pm("actions.sendTitle")}</strong>
                <p class="studio-note">{pm("actions.sendHint")}</p>
              </div>
              <label class="meetings-inline">
                <span>{pm("actions.session")}</span>
                <select class="settings-select settings-input" value={session()} onChange={(e) => setSession(e.currentTarget.value)}>
                  <option value="main">{pm("actions.sessionMain")}</option>
                  <For each={sessions()}>{(r) => <option value={r.key}>{r.title}</option>}</For>
                </select>
              </label>
              <button type="button" class="btn" disabled={sending() || openItems() === 0} onClick={() => void send()}>
                <Icon name="send" />
                {pm("actions.send")}
              </button>
            </div>
          </Show>
        </div>
      </SettingsSection>
      <Show when={editing() && s()}>
        {(sum) => (
          <SummaryEditDialog
            overview={sum().overview}
            decisions={sum().decisions}
            risks={sum().risks}
            onClose={() => setEditing(false)}
            onSave={async (v) => {
              if (await props.patch({ summary: v })) {
                setEditing(false);
              }
            }}
          />
        )}
      </Show>
    </>
  );
}

function SummaryEditDialog(props: {
  overview: string;
  decisions: string[];
  risks: string[];
  onClose: () => void;
  onSave: (v: { overview: string; decisions: string[]; risks: string[] }) => Promise<void>;
}) {
  const [overview, setOverview] = createSignal(props.overview);
  const [decisions, setDecisions] = createSignal(props.decisions.join("\n"));
  const [risks, setRisks] = createSignal(props.risks.join("\n"));
  const [busy, setBusy] = createSignal(false);
  return (
    <StudioDialog
      label={pm("summary.editTitle")}
      width={600}
      busy={busy()}
      onClose={props.onClose}
      footer={
        <>
          <button type="button" class="btn" disabled={busy()} onClick={props.onClose}>
            {pm("common.cancel")}
          </button>
          <button
            type="button"
            class="btn primary"
            disabled={busy()}
            onClick={async () => {
              setBusy(true);
              await props.onSave({ overview: overview(), decisions: linesOf(decisions()), risks: linesOf(risks()) });
              setBusy(false);
            }}
          >
            {pm("common.save")}
          </button>
        </>
      }
    >
      <Field label={pm("summary.overviewField")}>
        <textarea class="settings-input studio-textarea" rows={4} value={overview()} onInput={(e) => setOverview(e.currentTarget.value)} />
      </Field>
      <Field label={pm("summary.decisionsField")}>
        <textarea class="settings-input studio-textarea" rows={4} value={decisions()} onInput={(e) => setDecisions(e.currentTarget.value)} />
      </Field>
      <Field label={pm("summary.risksField")}>
        <textarea class="settings-input studio-textarea" rows={3} value={risks()} onInput={(e) => setRisks(e.currentTarget.value)} />
      </Field>
    </StudioDialog>
  );
}

// ------------------------------------------------------------------ transcript + audio

function TranscriptSection(props: {
  gateway: StudioGateway;
  meeting: Meeting;
  caps: Capabilities | null;
  onChange: (m: Meeting) => void;
  fail: (e: unknown) => void;
  patch: (params: Record<string, unknown>) => Promise<boolean>;
}) {
  const gw = props.gateway;
  const [txModel, setTxModel] = createSignal("");
  const [spoken, setSpoken] = createSignal("");
  const [find, setFind] = createSignal("");
  const [editing, setEditing] = createSignal(false);
  const [recording, setRecording] = createSignal(false);
  const [elapsed, setElapsed] = createSignal(0);
  const [micError, setMicError] = createSignal<string | null>(null);
  const [starting, setStarting] = createSignal(false);
  let fileInput: HTMLInputElement | undefined;
  let recorder: MediaRecorder | null = null;
  let stream: MediaStream | null = null;
  let chunks: Blob[] = [];
  let timer: ReturnType<typeof setInterval> | undefined;

  const txModels = createMemo(() => props.caps?.transcription.models ?? []);
  const usable = createMemo(() => txModels().filter((x) => !x.needsKey));
  // Default: a model that can run now (free first).
  createEffect(
    () => usable(),
    (list) => {
      if (!txModel() || !list.some((x) => x.ref === txModel())) {
        setTxModel(list[0]?.ref ?? "");
      }
    },
  );
  const m = () => props.meeting;
  const transcribing = () => m().status === "transcribing";
  const visible = createMemo(() => {
    const q = foldText(find().trim());
    return q ? m().segments.filter((s) => foldText(s.text).includes(q) || foldText(speakerLabel(s.speaker)).includes(q)) : m().segments;
  });

  async function transcribeBlob(file: Blob, name: string) {
    if (!txModel()) {
      showToast({ message: pm("audio.pickModelFirst"), severity: "error" });
      return;
    }
    if (file.size > MAX_UPLOAD) {
      showToast({ message: pm("audio.tooBig"), severity: "error" });
      return;
    }
    if (m().segments.length > 0) {
      const ok = await showConfirmDialog({
        title: pm("audio.replaceTitle"),
        message: pm("audio.replaceMessage"),
        confirmLabel: pm("audio.replaceConfirm"),
      });
      if (!ok) {
        return;
      }
    }
    try {
      const audioBase64 = await readAsBase64(file);
      const res = await gw.call<{ meeting: Meeting }>("polymind.meetings.transcribe", {
        id: m().id,
        models: [txModel()],
        audioBase64,
        fileName: name,
        language: spoken() || undefined,
      });
      props.onChange(res.meeting);
      showToast({ message: pm("audio.started"), severity: "success" });
    } catch (e) {
      props.fail(e);
    }
  }
  async function cancel() {
    try {
      const res = await gw.call<{ meeting: Meeting }>("polymind.meetings.cancelTranscription", { id: m().id });
      props.onChange(res.meeting);
    } catch (e) {
      props.fail(e);
    }
  }

  async function startRecording() {
    setMicError(null);
    if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === "undefined") {
      setMicError(pm("record.unsupported"));
      return;
    }
    setStarting(true);
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    } catch {
      setMicError(pm("record.denied"));
      setStarting(false);
      return;
    }
    setStarting(false);
    chunks = [];
    const mime = recorderMime();
    try {
      recorder = mime ? new MediaRecorder(stream, { mimeType: mime }) : new MediaRecorder(stream);
    } catch {
      // The webview offers the API but cannot record this stream: release the microphone again.
      stream.getTracks().forEach((t) => t.stop());
      stream = null;
      recorder = null;
      setMicError(pm("record.unsupported"));
      return;
    }
    recorder.ondataavailable = (e) => {
      if (e.data.size > 0) {
        chunks.push(e.data);
      }
    };
    recorder.onstop = () => {
      const type = recorder?.mimeType || mime || "audio/webm";
      const blob = new Blob(chunks, { type });
      stream?.getTracks().forEach((t) => t.stop());
      stream = null;
      clearInterval(timer);
      setRecording(false);
      if (blob.size > 0) {
        void transcribeBlob(blob, `recording-${Date.now()}.${extensionForMime(type)}`);
      }
    };
    recorder.start(1000);
    setElapsed(0);
    setRecording(true);
    timer = setInterval(() => setElapsed((v) => v + 1), 1000);
  }
  function stopRecording() {
    if (recorder && recorder.state !== "inactive") {
      recorder.stop();
    }
  }
  // Leaving the meeting (another one opened, page closed) while recording: release the microphone and drop the
  // half-finished take instead of leaving the mic on with nobody to stop it.
  onCleanup(() => {
    clearInterval(timer);
    if (recorder) {
      recorder.ondataavailable = null;
      recorder.onstop = null;
      if (recorder.state !== "inactive") {
        try {
          recorder.stop();
        } catch {
          // already stopped
        }
      }
      recorder = null;
    }
    stream?.getTracks().forEach((t) => t.stop());
    stream = null;
  });

  return (
    <>
      <SettingsSection title={pm("audio.title")}>
        <div class="meetings-pad">
          <Show
            when={usable().length > 0}
            fallback={<p class="studio-note">{props.caps ? pm("audio.noModels") : pm("common.loading")}</p>}
          >
            <div class="meetings-toolbar">
              <label class="meetings-inline">
                <span>{pm("audio.model")}</span>
                <select class="settings-select settings-input" value={txModel()} onChange={(e) => setTxModel(e.currentTarget.value)}>
                  <For each={usable()}>
                    {(x) => (
                      <option value={x.ref}>
                        {`${x.name}${x.local ? ` · ${pm("audio.local")}` : ""}`}
                      </option>
                    )}
                  </For>
                </select>
              </label>
              <label class="meetings-inline">
                <span>{pm("audio.language")}</span>
                <select class="settings-select settings-input" value={spoken()} onChange={(e) => setSpoken(e.currentTarget.value)}>
                  <option value="">{pm("audio.languageAuto")}</option>
                  <option value="en">English</option>
                  <option value="tr">Türkçe</option>
                  <option value="de">Deutsch</option>
                  <option value="fr">Français</option>
                  <option value="es">Español</option>
                </select>
              </label>
            </div>
          </Show>
          <Show when={transcribing()}>
            <div class="meetings-progress" role="status">
              <span class="meetings-spinner" aria-hidden="true" />
              <div class="meetings-progress__text">
                <strong>{pm("audio.transcribing", { name: m().audio?.name ?? "" })}</strong>
                <span class="studio-note">{pm("audio.transcribingHint")}</span>
              </div>
              <button type="button" class="btn btn--sm" onClick={() => void cancel()}>
                {pm("audio.cancel")}
              </button>
            </div>
          </Show>
          <Show when={m().status === "failed" && m().error}>
            <ErrorNote message={pm("audio.failed", { message: serverText(m().error) })} />
          </Show>
          <Show when={transcribing() ? null : m().audio}>
            {(a) => <p class="studio-note">{pm("audio.file", { name: a().name, size: formatBytes(a().size) })}</p>}
          </Show>
          <div class="meetings-toolbar">
            <input
              ref={fileInput}
              type="file"
              hidden
              accept="audio/*,video/*,.mp3,.m4a,.wav,.webm,.ogg,.mp4,.mov,.mkv,.flac,.aac"
              onChange={(e) => {
                const f = e.currentTarget.files?.[0];
                e.currentTarget.value = "";
                if (f) {
                  void transcribeBlob(f, f.name);
                }
              }}
            />
            <button
              type="button"
              class="btn"
              disabled={transcribing() || usable().length === 0 || recording() || m().status === "recording"}
              onClick={() => fileInput?.click()}
            >
              <Icon name="plus" />
              {pm("audio.add")}
            </button>
            <Show
              when={recording()}
              fallback={
                <button
                  type="button"
                  class="btn"
                  disabled={transcribing() || usable().length === 0 || starting() || m().status === "recording"}
                  onClick={() => void startRecording()}
                >
                  <Icon name="mic" />
                  {pm("record.start")}
                </button>
              }
            >
              <button type="button" class="btn danger" onClick={stopRecording}>
                <Icon name="square" />
                {pm("record.stop")}
              </button>
              <span class="meetings-rec" role="status">
                <span class="meetings-rec__dot" aria-hidden="true" />
                {pm("record.recording", { time: clock(elapsed() * 1000) })}
              </span>
            </Show>
          </div>
          <Show when={micError()}>
            <ErrorNote message={micError()} />
          </Show>
          <RecordPanel meeting={m()} blocked={transcribing() || recording()} onChange={props.onChange} />
        </div>
      </SettingsSection>

      <SettingsSection
        title={pm("transcript.title")}
        description={pm("transcript.hint")}
        count={m().segments.length || undefined}
        actions={
          <button type="button" class="btn btn--sm" disabled={transcribing()} onClick={() => setEditing(true)}>
            <Icon name="pencil" />
            {pm("transcript.editText")}
          </button>
        }
      >
        <div class="meetings-pad">
          <Show when={m().segments.length > 0} fallback={<p class="studio-note">{pm("transcript.empty")}</p>}>
            <input
              class="settings-input"
              type="search"
              placeholder={pm("transcript.searchPlaceholder")}
              aria-label={pm("transcript.searchPlaceholder")}
              value={find()}
              onInput={(e) => setFind(e.currentTarget.value)}
            />
            <ol class="meetings-timeline">
              <For each={visible()} keyed={(s) => s.seq}>
                {(s) => (
                  <li class="meetings-seg">
                    <span class="meetings-seg__time">{s().startMs == null ? `#${s().seq + 1}` : clock(s().startMs ?? 0)}</span>
                    <span class="meetings-seg__body">
                      <Show when={s().speaker}>
                        <strong class="meetings-seg__who">{speakerLabel(s().speaker)}</strong>{" "}
                      </Show>
                      {s().text}
                    </span>
                  </li>
                )}
              </For>
            </ol>
          </Show>
        </div>
      </SettingsSection>
      <Show when={editing()}>
        <TranscriptEditDialog
          text={segmentsToText(m().segments)}
          onClose={() => setEditing(false)}
          onSave={async (text) => {
            if (await props.patch({ transcript: text })) {
              setEditing(false);
              showToast({ message: pm("transcript.saved"), severity: "success" });
            }
          }}
        />
      </Show>
    </>
  );
}

function TranscriptEditDialog(props: { text: string; onClose: () => void; onSave: (text: string) => Promise<void> }) {
  const [text, setText] = createSignal(props.text);
  const [busy, setBusy] = createSignal(false);
  let fileInput: HTMLInputElement | undefined;
  return (
    <StudioDialog
      label={pm("transcript.editTitle")}
      width={720}
      busy={busy()}
      onClose={props.onClose}
      footer={
        <>
          <button type="button" class="btn" disabled={busy()} onClick={props.onClose}>
            {pm("common.cancel")}
          </button>
          <button
            type="button"
            class="btn primary"
            disabled={busy()}
            onClick={async () => {
              setBusy(true);
              await props.onSave(text());
              setBusy(false);
            }}
          >
            {pm("common.save")}
          </button>
        </>
      }
    >
      <Field label={pm("transcript.editTitle")} hint={pm("transcript.editHint")}>
        <textarea
          class="settings-input studio-textarea meetings-bigtext"
          rows={14}
          value={text()}
          onInput={(e) => setText(e.currentTarget.value)}
        />
      </Field>
      <div>
        <input
          ref={fileInput}
          type="file"
          hidden
          accept=".txt,.md,.vtt,.srt,.text,text/plain"
          onChange={async (e) => {
            const f = e.currentTarget.files?.[0];
            e.currentTarget.value = "";
            if (f) {
              setText(await f.text());
            }
          }}
        />
        <button type="button" class="btn btn--sm" onClick={() => fileInput?.click()}>
          <Icon name="download" />
          {pm("form.importFile")}
        </button>
      </div>
    </StudioDialog>
  );
}

// ------------------------------------------------------------------ notes

function NotesSection(props: { meeting: Meeting; patch: (params: Record<string, unknown>) => Promise<boolean> }) {
  const [text, setText] = createSignal(props.meeting.notes);
  const [saving, setSaving] = createSignal(false);
  // Another meeting was opened: show its notes.
  createEffect(
    () => props.meeting.id,
    () => {
      setText(props.meeting.notes);
    },
  );
  const dirty = () => text() !== props.meeting.notes;
  async function save() {
    // Clicking Save also blurs the text box: without the saving check both would send the same notes.
    if (!dirty() || saving()) {
      return;
    }
    setSaving(true);
    try {
      if (await props.patch({ notes: text() })) {
        showToast({ message: pm("notes.saved"), severity: "success" });
      }
    } finally {
      setSaving(false);
    }
  }
  return (
    <SettingsSection
      title={pm("notes.title")}
      description={pm("notes.hint")}
      actions={
        <button type="button" class="btn btn--sm" disabled={!dirty() || saving()} onClick={() => void save()}>
          {pm("common.save")}
        </button>
      }
    >
      <div class="meetings-pad">
        <textarea
          class="settings-input studio-textarea"
          rows={5}
          aria-label={pm("notes.title")}
          placeholder={pm("notes.placeholder")}
          value={text()}
          onInput={(e) => setText(e.currentTarget.value)}
          onBlur={() => void save()}
        />
      </div>
    </SettingsSection>
  );
}
