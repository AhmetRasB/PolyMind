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
import { helloMaxPayload } from "../common/frame-limit.ts";
import { openChatSession } from "../common/open-session.ts";
import { errorMessage, formatBytes, useStudioGateway, type StudioGateway } from "../studio/api.ts";
import { Badge, ErrorNote, Field, SearchField, StudioDialog } from "../studio/ui.tsx";
import { CalendarPanel } from "./calendar-panel.tsx";
import { RecordPanel } from "./record-panel.tsx";
import { pm } from "./i18n.ts";
import { recordingStatus } from "./record-global.tsx";
import { pmr } from "./record-i18n.ts";
import { isThisMeeting } from "./record-logic.ts";
import { meetingErrorText, serverCode, serverError, serverText } from "./server-i18n.ts";
import { plainTitle } from "../chat/titles.ts";
import {
  audioUploadLimit,
  summaryPartShown,
  summaryProgressOf,
  type SummaryProgress,
  clock,
  downloadText,
  extensionForMime,
  foldText,
  fromLocalInput,
  isDuplicateItem,
  linesOf,
  meetingDateText,
  modelOptions,
  parseParticipants,
  readAsBase64,
  recorderMime,
  segmentsToText,
  speakerKey,
  statusKey,
  summaryIsStale,
  toLocalInput,
  type ActionItem,
  type Meeting,
  type MeetingRow,
  type ModelOption,
  changedMeetingOf,
  savedAudioChoices,
} from "./logic.ts";
import "../../styles/config.css";
import "../../styles/sessions.css";
import "../studio/studio.css";
import "./meetings.css";

const MAX_TRANSCRIPT_CHARS = 2_000_000;

/** Language and time zone for exports and messages the server writes: the UI language and this computer's date. */
function exportLocale(): { language: string; tzOffsetMinutes: number } {
  return { language: getLocale() === "tr" ? "tr" : "en", tzOffsetMinutes: -new Date().getTimezoneOffset() };
}

/** Whether a recording of this meeting runs right now (the recorder's own state, read on every page). */
function recordingNow(m: Meeting): boolean {
  return m.status === "recording" || isThisMeeting(recordingStatus(), m.id);
}

/** Whether any meeting is being recorded. */
function anyRecording(): boolean {
  const st = recordingStatus();
  return !!st && st.state !== "idle";
}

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
  // Once shown, the page stays mounted through a dropped connection (an open form, notes being typed and the selected
  // meeting survive a reconnect); a status line says what is going on.
  let seenConnected = false;
  const mounted = createMemo(() => {
    if (gw.connected()) {
      seenConnected = true;
    }
    return seenConnected;
  });
  const [rows, setRows] = createSignal<MeetingRow[] | null>(null);
  const [query, setQuery] = createSignal("");
  const [selected, setSelected] = createSignal(initialId());
  const [detail, setDetail] = createSignal<Meeting | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  // "This meeting no longer exists": kept apart from `error`, which every list refresh clears.
  const [gone, setGone] = createSignal(false);
  const [projects, setProjects] = createSignal<Project[]>([]);
  const [caps, setCaps] = createSignal<Capabilities | null>(null);
  const [models, setModels] = createSignal<ModelOption[]>([]);
  const [form, setForm] = createSignal<"new" | "edit" | null>(null);

  const fail = (e: unknown) => {
    // Deleted in another window: leave it instead of failing every action on a record that is gone.
    if (serverCode(e) === "MEETING_NOT_FOUND") {
      select("");
      setGone(true);
      void loadList();
      return;
    }
    // Cancelled while the file was still being saved: the user (maybe in another window) asked for it.
    if (serverCode(e) === "TRANSCRIPTION_CANCELLED") {
      showToast({ message: serverError(e), severity: "info" });
      return;
    }
    showToast({ message: pm("common.failed", { message: serverError(e) }), severity: "error" });
  };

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
      const missing = serverCode(e) === "MEETING_NOT_FOUND";
      if (selected() === id) {
        setDetail(null);
        if (!quiet || missing) {
          select("");
        }
      }
      if (missing) {
        setGone(true);
        void loadList();
      } else if (!quiet) {
        setError(serverError(e));
      }
    }
  }
  function select(id: string) {
    setSelected(id);
    setDetail(null);
    if (id) {
      setGone(false);
    }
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

  const loadProjects = () => {
    gw.call<{ projects?: { id: string; displayName?: string; name?: string }[] }>("projects.list")
      .then((res) => setProjects((res.projects ?? []).map((p) => ({ id: p.id, name: p.displayName ?? p.name ?? p.id }))))
      .catch(() => setProjects([]));
  };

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
      loadProjects();
      gw.call<Parameters<typeof modelOptions>[0]>("models.list")
        .then((res) => setModels(modelOptions(res)))
        .catch(() => setModels([]));
    },
  );
  // Another window created, edited or deleted a meeting, or a project was renamed. Several changes in a row (a summary
  // that also renames) are read once.
  let changeTimer: ReturnType<typeof setTimeout> | undefined;
  gw.onEvent((event, payload) => {
    if (event === "sessions.changed" && payload?.reason === "projects") {
      loadProjects();
      return;
    }
    const change = event === "polymind.meetings.event" ? changedMeetingOf(payload) : null;
    if (!change) {
      return;
    }
    clearTimeout(changeTimer);
    changeTimer = setTimeout(() => {
      if (!gw.connected()) {
        return;
      }
      void loadList();
      if (selected()) {
        void loadDetail(selected(), true);
      }
    }, 200);
  });
  onCleanup(() => clearTimeout(changeTimer));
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

  // Back to this tab or window: what another tab changed meanwhile is shown (the server merges each change, so
  // nothing is overwritten, but the screen would be stale).
  createEffect(
    () => true,
    () => {
      const onVisible = () => {
        if (document.visibilityState === "visible" && gw.connected()) {
          void loadList();
          if (selected()) {
            void loadDetail(selected(), true);
          }
        }
      };
      document.addEventListener("visibilitychange", onVisible);
      window.addEventListener("focus", onVisible);
      return () => {
        document.removeEventListener("visibilitychange", onVisible);
        window.removeEventListener("focus", onVisible);
      };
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
          <Show when={!gw.connected()}>
            <div class="settings-empty" role="status" data-testid="meetings-connection">
              {mounted() ? pm("common.reconnecting") : pm("common.disconnected")}
            </div>
          </Show>
          <Show when={mounted()}>
            <ErrorNote message={error()} onRetry={() => void loadList()} />
            <Show when={gone()}>
              <p class="studio-note meetings-gone" role="status">
                {pm("detail.notFound")}
              </p>
            </Show>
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
                                  onClick={() => {
                                    select(r().id);
                                    // Narrow screens stack the list above the detail: show the meeting that opened.
                                    if (window.matchMedia?.("(max-width: 960px)").matches) {
                                      requestAnimationFrame(() => document.querySelector(".meetings-detail")?.scrollIntoView({ block: "start", behavior: "smooth" }));
                                    }
                                  }}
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
  let titleInput: HTMLInputElement | undefined;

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
  // A plain flag: Enter and a click in the same tick would both see the busy signal still false.
  let submitting = false;
  async function submit() {
    if (submitting) {
      return;
    }
    if (!title().trim()) {
      setErr(pm("form.needTitle"));
      return;
    }
    if (!editing && transcript().length > MAX_TRANSCRIPT_CHARS) {
      setErr(serverText("the transcript is too long"));
      return;
    }
    submitting = true;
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
      submitting = false;
      setBusy(false);
    }
  }
  // Escape or Cancel on a new meeting with typed text asks first: the text would be lost.
  async function close() {
    const typed = !editing && (title().trim() !== "" || transcript().trim() !== "" || people().trim() !== "");
    if (typed) {
      const ok = await showConfirmDialog({
        title: pm("form.confirmDiscard"),
        message: pm("form.confirmDiscardMessage"),
        confirmLabel: pm("form.discard"),
        cancelLabel: pm("common.cancel"),
        danger: true,
      });
      if (!ok) {
        return;
      }
    }
    props.onClose();
  }
  return (
    <StudioDialog
      label={editing ? pm("form.editTitle") : pm("form.newTitle")}
      width={560}
      initialFocus={() => titleInput ?? null}
      busy={busy()}
      onClose={() => void close()}
      footer={
        <>
          <button type="button" class="btn" disabled={busy()} onClick={() => void close()}>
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
          ref={titleInput}
          placeholder={pm("form.titlePlaceholder")}
          value={title()}
          onInput={(e) => setTitle(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.isComposing) {
              e.preventDefault();
              void submit();
            }
          }}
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
            <Icon name="fileText" />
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
        ...exportLocale(),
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
      cancelLabel: pm("common.cancel"),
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
          <button
            type="button"
            class="btn btn--sm btn--ghost danger"
            disabled={recordingNow(m())}
            title={recordingNow(m()) ? pm("detail.deleteRecording") : undefined}
            onClick={() => void remove()}
          >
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
  // S2-112: "part 3/9" of a summary made in pieces, from the server's progress events
  const [progress, setProgress] = createSignal<SummaryProgress | null>(null);
  const s = () => props.meeting.summary ?? null;

  gw.onEvent((event, payload) => {
    if (event !== "polymind.meetings.event") {
      return;
    }
    const p = summaryProgressOf(payload, props.meeting.id);
    if (p) {
      setProgress(p.state === "running" ? p : null);
    }
  });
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

  // Plain flags guard the actions: a double click lands twice in one tick, before a signal read would see the change.
  let generating = false;
  async function generate() {
    if (generating) {
      return;
    }
    generating = true;
    setBusy(true);
    setFailure(null);
    setProgress(null);
    try {
      const res = await gw.call<{ meeting: Meeting }>("polymind.meetings.summarize", {
        id: props.meeting.id,
        model: model() || undefined,
        language: language(),
      });
      props.onChange(res.meeting);
    } catch (e) {
      const code = serverCode(e);
      if (code === "MEETING_NOT_FOUND") {
        props.fail(e);
      } else if (code === "SUMMARY_CANCELLED") {
        showToast({ message: pm("summary.cancelled"), severity: "info" });
      } else {
        setFailure(pm("summary.failed", { message: serverError(e) }));
      }
    } finally {
      generating = false;
      setBusy(false);
      setProgress(null);
    }
  }
  let cancelling = false;
  async function cancelSummary() {
    if (cancelling) {
      return;
    }
    cancelling = true;
    try {
      await gw.call("polymind.meetings.cancelSummary", { id: props.meeting.id });
    } catch (e) {
      props.fail(e);
    } finally {
      cancelling = false;
    }
  }
  const generatingLabel = () => {
    const p = progress();
    return summaryPartShown(p) ? pm("summary.part", { part: p.part, parts: p.parts }) : pm("summary.generating");
  };
  const items = () => s()?.actionItems ?? [];
  // Each change is one operation on one item, applied by the server to the list as stored now: quick clicks and other
  // tabs change their own item and never undo each other (a whole list built from the screen would).
  const [adding, setAdding] = createSignal(false);
  let addInFlight = false;
  const itemOp = (op: Record<string, unknown>) => props.patch({ actionItem: op });
  const toggle = (a: ActionItem) => void itemOp({ op: "set", id: a.id, done: !a.done });
  const removeItem = (id: string) => void itemOp({ op: "remove", id });
  const [itemError, setItemError] = createSignal<string | null>(null);
  async function addItem() {
    const text = newItem().trim();
    if (!text || addInFlight) {
      return;
    }
    if (isDuplicateItem(items(), text)) {
      setItemError(pm("actions.duplicate"));
      return;
    }
    addInFlight = true;
    setAdding(true);
    setItemError(null);
    try {
      if (await itemOp({ op: "add", text })) {
        setNewItem("");
      }
    } finally {
      addInFlight = false;
      setAdding(false);
    }
  }
  let sendInFlight = false;
  async function send() {
    if (sendInFlight) {
      return;
    }
    sendInFlight = true;
    setSending(true);
    try {
      const res = await gw.call<{ sent: number; sessionKey: string }>("polymind.meetings.sendActionItems", {
        id: props.meeting.id,
        sessionKey: session(),
        ...exportLocale(),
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
      sendInFlight = false;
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
                <For each={props.models}>
                  {(o) => <option value={o.ref}>{`${o.providerName} · ${o.name}${o.free ? ` · ${pm("summary.free")}` : ""}`}</option>}
                </For>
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
              {busy() ? generatingLabel() : s() ? pm("summary.regenerate") : pm("summary.generate")}
            </button>
            <Show when={busy()}>
              <button type="button" class="btn btn--sm" onClick={() => void cancelSummary()}>
                {pm("summary.cancel")}
              </button>
            </Show>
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
                <Show when={summaryIsStale(props.meeting)}>
                  <p class="studio-note meetings-stale" role="note">
                    {pm("summary.stale")}
                  </p>
                </Show>
                <h3 class="meetings-h3">{pm("summary.overview")}</h3>
                <p class="meetings-overview">{sum().overview}</p>
                <h3 class="meetings-h3">{pm("summary.decisions")}</h3>
                <Show when={sum().decisions.length > 0} fallback={<p class="studio-note">{pm("summary.noDecisions")}</p>}>
                  <ul class="meetings-bullets">
                    <For each={sum().decisions}>{(d) => <li dir="auto">{d}</li>}</For>
                  </ul>
                </Show>
                <h3 class="meetings-h3">{pm("summary.risks")}</h3>
                <Show when={sum().risks.length > 0} fallback={<p class="studio-note">{pm("summary.noRisks")}</p>}>
                  <ul class="meetings-bullets">
                    <For each={sum().risks}>{(d) => <li dir="auto">{d}</li>}</For>
                  </ul>
                </Show>
                <Show when={sum().model} fallback={<Show when={sum().edited}><p class="studio-note">{pm("summary.edited")}</p></Show>}>
                  {(name) => {
                    // POLYMIND: the catalog name ("Claude Code · Haiku"), not the raw ref
                    const known = () => props.models.find((o) => o.ref === name());
                    const label = () => (known() ? `${known()!.providerName} · ${known()!.name}` : name());
                    return <p class="studio-note">{pm(sum().edited ? "summary.editedBy" : "summary.byModel", { model: label() })}</p>;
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
                      <input type="checkbox" checked={a().done} onChange={() => toggle(a())} />
                      <span class={["meetings-action__text", { "meetings-action__done": a().done }]} dir="auto">
                        {a().text}
                      </span>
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
              maxlength={500}
              value={newItem()}
              onInput={(e) => {
                setNewItem(e.currentTarget.value);
                setItemError(null);
              }}
            />
            <button type="submit" class="btn btn--sm" disabled={!newItem().trim() || adding()}>
              <Icon name="plus" />
              {pm("actions.add")}
            </button>
          </form>
          <Show when={itemError()}>
            <p class="studio-note meetings-warn" role="alert">
              {itemError()}
            </p>
          </Show>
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
  const [err, setErr] = createSignal<string | null>(null);
  let saving = false;
  let overviewInput: HTMLTextAreaElement | undefined;
  async function save() {
    if (saving) {
      return;
    }
    if (!overview().trim()) {
      setErr(pm("summary.needOverview"));
      return;
    }
    saving = true;
    setBusy(true);
    try {
      await props.onSave({ overview: overview(), decisions: linesOf(decisions()), risks: linesOf(risks()) });
    } finally {
      saving = false;
      setBusy(false);
    }
  }
  return (
    <StudioDialog
      label={pm("summary.editTitle")}
      width={600}
      initialFocus={() => overviewInput ?? null}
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
            onClick={() => void save()}
          >
            {pm("common.save")}
          </button>
        </>
      }
    >
      <ErrorNote message={err()} />
      <Field label={pm("summary.overviewField")}>
        <textarea
          ref={overviewInput}
          class="settings-input studio-textarea"
          rows={4}
          value={overview()}
          onInput={(e) => {
            setOverview(e.currentTarget.value);
            setErr(null);
          }}
        />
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
    // the frame limit of the connection, not only the server's 64 MB: a bigger frame closes the socket (S2-80)
    const limit = audioUploadLimit(helloMaxPayload(gw.app.gateway.snapshot.hello));
    if (file.size > limit) {
      showToast({ message: pm("audio.tooBig", { max: formatBytes(limit) }), severity: "error" });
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
  // The audio Polymind kept (a recording cut short by a crash, or one whose live transcript failed). With several, the
  // user picks one; nothing picked (or a pick that is gone) means the newest.
  const savedAudios = createMemo(() => savedAudioChoices(m()));
  const [pickedAudio, setPickedAudio] = createSignal("");
  const savedAudio = () => savedAudios().find((a) => a.id === pickedAudio()) ?? savedAudios()[0];
  let savedInFlight = false;
  async function transcribeSaved() {
    if (savedInFlight || !txModel()) {
      if (!txModel()) {
        showToast({ message: pm("audio.pickModelFirst"), severity: "error" });
      }
      return;
    }
    savedInFlight = true;
    try {
      const audioId = savedAudio()?.id;
      // Edits to the lines of this recording would be gone without a word. (Unlike a new file, the rest stays.)
      if (m().segments.length > 0) {
        const ok = await showConfirmDialog({
          title: pm("audio.redoTitle"),
          message: pm("audio.redoMessage"),
          confirmLabel: pm("audio.redoConfirm"),
        });
        if (!ok) {
          return;
        }
      }
      const res = await gw.call<{ meeting: Meeting }>("polymind.meetings.transcribe", {
        id: m().id,
        models: [txModel()],
        existingAudio: true,
        ...(audioId ? { audioId } : {}),
        language: spoken() || undefined,
      });
      props.onChange(res.meeting);
      showToast({ message: pm("audio.started"), severity: "success" });
    } catch (e) {
      props.fail(e);
    } finally {
      savedInFlight = false;
    }
  }
  const savedAudioNote = () => {
    const code = m().errorCode ?? "";
    return !!m().audio && !!m().error && m().status !== "failed" && (code === "RECORDING_INTERRUPTED" || code === "LIVE_TRANSCRIPTION_FAILED");
  };
  async function cancel() {
    try {
      const res = await gw.call<{ meeting: Meeting; cancelled?: boolean }>("polymind.meetings.cancelTranscription", { id: m().id });
      props.onChange(res.meeting);
      if (res.cancelled === false) {
        showToast({ message: pm("audio.cancelNothing"), severity: "info" });
      }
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
            <ErrorNote message={pm("audio.failed", { message: meetingErrorText(m(), getLocale() === "tr" ? "tr" : "en") })} />
          </Show>
          <Show when={savedAudioNote()}>
            <div class="meetings-progress" role="note">
              <div class="meetings-progress__text">
                <span class="studio-note">{meetingErrorText(m(), getLocale() === "tr" ? "tr" : "en")}</span>
              </div>
              <Show when={savedAudios().length === 0}>
                <button type="button" class="btn btn--sm" disabled={transcribing() || usable().length === 0 || recordingNow(m())} onClick={() => void transcribeSaved()}>
                  {pm("audio.transcribeSaved")}
                </button>
              </Show>
            </div>
          </Show>
          <Show when={savedAudios().length > 0}>
            <div class="meetings-toolbar">
              <label class="meetings-inline">
                <span>{pm("audio.saved")}</span>
                <select class="settings-select settings-input" value={savedAudio()?.id ?? ""} onChange={(e) => setPickedAudio(e.currentTarget.value)}>
                  <For each={savedAudios()}>
                    {(a) => (
                      <option value={a.id}>
                        {typeof a.offsetMs === "number"
                          ? pm("audio.savedItemAt", { n: a.n, name: a.name, at: clock(a.offsetMs), size: formatBytes(a.size) })
                          : pm("audio.savedItem", { n: a.n, name: a.name, size: formatBytes(a.size) })}
                      </option>
                    )}
                  </For>
                </select>
              </label>
              <button type="button" class="btn btn--sm" disabled={transcribing() || usable().length === 0 || recordingNow(m())} onClick={() => void transcribeSaved()}>
                {pm("audio.transcribeSaved")}
              </button>
            </div>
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
                  disabled={transcribing() || usable().length === 0 || starting() || anyRecording()}
                  title={anyRecording() ? pm("record.otherRunning") : undefined}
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
          <button
            type="button"
            class="btn btn--sm"
            disabled={transcribing() || recordingNow(m())}
            title={recordingNow(m()) ? pm("transcript.recordingLocked") : undefined}
            onClick={() => setEditing(true)}
          >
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
            <Show when={find().trim() && visible().length === 0}>
              <p class="studio-note" role="status">
                {pm("transcript.noMatch")}
              </p>
            </Show>
            <ol class="meetings-timeline">
              <For each={visible()} keyed={(s) => s.seq}>
                {(s) => (
                  <li class="meetings-seg">
                    <span class="meetings-seg__time">{s().startMs == null ? `#${s().seq + 1}` : clock(s().startMs ?? 0)}</span>
                    <span class="meetings-seg__body" dir="auto">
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
  let saving = false;
  let fileInput: HTMLInputElement | undefined;
  let textInput: HTMLTextAreaElement | undefined;
  return (
    <StudioDialog
      label={pm("transcript.editTitle")}
      width={720}
      initialFocus={() => textInput ?? null}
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
              if (saving) {
                return;
              }
              saving = true;
              setBusy(true);
              try {
                await props.onSave(text());
              } finally {
                saving = false;
                setBusy(false);
              }
            }}
          >
            {pm("common.save")}
          </button>
        </>
      }
    >
      <Field label={pm("transcript.field")} hint={pm("transcript.editHint")}>
        <textarea
          ref={textInput}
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
          <Icon name="fileText" />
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
  // The text last sent for this meeting: a plain value, so a blur and a timer in the same tick do not both send it.
  let sentFor = { id: props.meeting.id, text: props.meeting.notes };
  let timer: ReturnType<typeof setTimeout> | undefined;
  // Another meeting was opened: show its notes.
  createEffect(
    () => props.meeting.id,
    () => {
      clearTimeout(timer);
      sentFor = { id: props.meeting.id, text: props.meeting.notes };
      setText(props.meeting.notes);
    },
  );
  const dirty = () => text() !== props.meeting.notes;
  async function save(quiet = false) {
    clearTimeout(timer);
    const id = props.meeting.id;
    const value = text();
    if (value === props.meeting.notes || (sentFor.id === id && sentFor.text === value)) {
      return;
    }
    sentFor = { id, text: value };
    setSaving(true);
    try {
      if ((await props.patch({ notes: value })) && !quiet) {
        showToast({ message: pm("notes.saved"), severity: "success" });
      }
    } finally {
      setSaving(false);
    }
  }
  // Typing saves on its own after a short pause, so a reload or a closed window loses nothing.
  function typed(value: string) {
    setText(value);
    clearTimeout(timer);
    timer = setTimeout(() => void save(true), 1500);
  }
  createEffect(
    () => true,
    () => {
      const warn = (e: BeforeUnloadEvent) => {
        if (dirty()) {
          void save(true);
          e.preventDefault();
        }
      };
      window.addEventListener("beforeunload", warn);
      return () => {
        window.removeEventListener("beforeunload", warn);
        // Leaving the meeting: the blur of the text box already sent the notes; a timer must not fire for a meeting
        // that is no longer shown.
        clearTimeout(timer);
      };
    },
  );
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
          onInput={(e) => typed(e.currentTarget.value)}
          onBlur={() => void save()}
        />
      </div>
    </SettingsSection>
  );
}
