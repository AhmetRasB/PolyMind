// POLYMIND: Worktrees. Real `git worktree` for the projects you added: list, create (new or existing branch), start a session
// inside one, remove with confirmation. Folders that are not git repositories get a clear message instead.
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { HubPageHeader } from "../../components/solid/hub-page-header.tsx";
import { Icon } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import {
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsPage,
  SettingsSection,
  SettingsStatus,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { copyToClipboard } from "../../lib/clipboard.ts";
import { formatRelativeTimestamp } from "../../lib/format.ts";
import { CodingDialog } from "../coding/dialog.tsx";
import { openChatSession } from "../common/open-session.ts";
import { WORKTREES_CHANGED } from "../coding/change-events.ts";
import { createLoader, errText, refreshOnEvents, useHubGateway } from "../common/rpc.ts";
import { sessionHubTabs, type SessionHubTab } from "../../pages/sessions/session-hub-tabs.ts";
import "../common/hub.css";
import {
  badBranchName,
  branchKeptError,
  isUnbornHead,
  branchSlug,
  defaultStartBranch,
  existingBranchFolder,
  selectableBranches,
  validFolderName,
  worktreeError,
  type BranchRow,
} from "./logic.ts";
import { tw } from "./strings.ts";

type Session = { key: string; title: string; updatedAt: number; running: boolean };
type Worktree = {
  id: string;
  name: string;
  repoRoot: string;
  path: string;
  branch: string;
  detached: boolean;
  head: string;
  headSubject: string | null;
  isMain: boolean;
  missing: boolean;
  locked: boolean;
  lockReason: string | null;
  prunable: boolean;
  dirtyCount: number | null;
  projectId: string | null;
  projectName: string | null;
  sessions: Session[];
};
type ProjectRow = { id: string; name: string; path: string; repoRoot?: string; status: "git" | "not_git" | "unavailable"; code?: string; message?: string; worktreeCount?: number; sharedWith?: boolean };

/** The explanation under a folder that cannot be listed: worded here from the server's code, in the UI language. */
function projectHint(p: ProjectRow): string | undefined {
  switch (p.code) {
    case "not_git":
      return tw("notGitHint");
    case "git_missing":
      return tw("gitMissingHint");
    default: {
      // the server's other reasons are fixed English sentences: show the known ones in the UI language
      const known = p.message ? worktreeError(p.message, p.code) : null;
      return known ? tw(known.key, known.params) : p.message;
    }
  }
}
type Listing = { worktrees: Worktree[]; projects: ProjectRow[]; gitAvailable: boolean };
type Branches = { branches: BranchRow[]; defaultBranch?: string; headBranch?: string; repositoryStatus: string };

const METHOD = "worktrees.list";

/** An error from a worktree call, in the UI language when the server's text is one of its fixed messages. */
function wtErrorText(e: unknown): string {
  const code = (e as { details?: { code?: string } })?.details?.code;
  const message = errText(e);
  const known = worktreeError(message, code);
  return known ? tw(known.key, known.params) : message;
}

/** The row's title: the branch, or "Detached at abc123" (the server sends the English "(detached)"). */
function branchLabel(w: { branch: string; detached: boolean; head: string }): string {
  return w.detached ? tw("detachedAt", { head: w.head || "HEAD" }) : w.branch;
}

type CreateForm = { projectId: string; kind: "new" | "existing"; newBranch: string; base: string; existing: string; folder: string; folderTouched: boolean };

export function WorktreesPage() {
  const { app, gw, advertised } = useHubGateway();
  const connected = () => app.gateway.snapshot.phase === "connected";
  const L = createLoader(() => gw.call<Listing>(METHOD, {}));
  createEffect(
    () => advertised(METHOD) && connected(),
    (ok) => {
      if (ok) {
        void L.load();
      }
    },
  );
  // A worktree created, removed or pruned in another window: the server says so (S2-10), re-read quietly.
  refreshOnEvents(
    gw,
    [WORKTREES_CHANGED],
    () => {
      if (advertised(METHOD) && connected()) {
        void L.load(true);
      }
    },
    250,
  );
  const [notice, setNotice] = createSignal<{ tone: "success" | "danger" | "info"; text: string } | null>(null);
  // timers that clear a notice or the "Copied" label: stopped when the page goes away
  const timers = new Set<ReturnType<typeof setTimeout>>();
  const later = (fn: () => void, ms: number) => {
    const id = setTimeout(() => {
      timers.delete(id);
      fn();
    }, ms);
    timers.add(id);
  };
  onCleanup(() => {
    for (const id of timers) {
      clearTimeout(id);
    }
    timers.clear();
  });
  const say = (tone: "success" | "danger" | "info", text: string) => {
    setNotice({ tone, text });
    if (tone !== "danger") {
      later(() => setNotice((n) => (n?.text === text ? null : n)), 5000);
    }
  };
  const [copied, setCopied] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal<string | null>(null);

  const gitProjects = createMemo(() => (L.data()?.projects ?? []).filter((p) => p.status === "git" && !p.sharedWith));
  /** Projects inside a repository another project already shows: listed under that project, not hidden. */
  const sharedProjects = (owner: ProjectRow) =>
    (L.data()?.projects ?? []).filter((p) => p.status === "git" && p.sharedWith && p.id !== owner.id && p.repoRoot != null && p.repoRoot === owner.repoRoot);
  const otherProjects = createMemo(() => (L.data()?.projects ?? []).filter((p) => p.status !== "git"));
  const byProject = (id: string) => (L.data()?.worktrees ?? []).filter((w) => w.projectId === id);

  // -------------------------------------------------------------- session
  async function startSession(w: Worktree) {
    setBusy(w.id);
    try {
      const r = await gw.call<{ key: string; entry?: { agentId?: string } }>("sessions.create", {
        cwd: w.path,
        ...(w.projectId ? { projectId: w.projectId } : {}),
        label: w.isMain ? `${w.projectName ?? w.name}` : `${w.projectName ?? ""} · ${branchLabel(w)}`.replace(/^ · /, ""),
      });
      openChatSession(app, r.key, { agentId: r.entry?.agentId });
    } catch (e) {
      say("danger", tw("sessionFailed", { e: wtErrorText(e) }));
    } finally {
      setBusy(null);
    }
  }

  async function copyPath(w: Worktree) {
    if (await copyToClipboard(w.path)) {
      setCopied(w.id);
      later(() => setCopied((c) => (c === w.id ? null : c)), 1600);
    }
  }

  async function prune(p: ProjectRow) {
    setBusy(`prune:${p.id}`);
    try {
      const r = await gw.call<{ pruned: number }>("worktrees.prune", { projectId: p.id });
      say("info", r.pruned > 0 ? tw("pruned", { n: r.pruned }) : tw("prunedNone"));
      await L.load(true);
    } catch (e) {
      say("danger", tw("actionFailed", { e: wtErrorText(e) }));
    } finally {
      setBusy(null);
    }
  }

  // --------------------------------------------------------------- create
  const [form, setForm] = createSignal<CreateForm | null>(null);
  const [branches, setBranches] = createSignal<Branches | null>(null);
  const [branchesLoading, setBranchesLoading] = createSignal(false);
  const [creating, setCreating] = createSignal(false);
  const [formError, setFormError] = createSignal<string | null>(null);

  let branchesSeq = 0;
  async function loadBranches(projectId: string) {
    const seq = ++branchesSeq;
    setBranches(null);
    setFormError(null);
    if (!projectId) {
      setBranchesLoading(false);
      return;
    }
    setBranchesLoading(true);
    try {
      const b = await gw.call<Branches>("worktrees.branches", { projectId });
      if (seq === branchesSeq && form()?.projectId === projectId) {
        setBranches(b);
        const f = form();
        if (f) {
          setForm({ ...f, base: defaultStartBranch(b), existing: "" });
        }
      }
    } catch (e) {
      if (seq === branchesSeq) {
        setFormError(wtErrorText(e));
      }
    } finally {
      if (seq === branchesSeq) {
        setBranchesLoading(false);
      }
    }
  }

  // bumped whenever the create dialog opens or closes, so a late answer only touches the dialog it was sent from
  let formGeneration = 0;
  function closeCreate() {
    formGeneration += 1;
    setForm(null);
  }
  function openCreate(projectId?: string) {
    formGeneration += 1;
    const id = projectId ?? gitProjects()[0]?.id ?? "";
    setFormError(null);
    setForm({ projectId: id, kind: "new", newBranch: "", base: "", existing: "", folder: "", folderTouched: false });
    void loadBranches(id);
  }

  const folderFor = (f: CreateForm) => (f.kind === "new" ? branchSlug(f.newBranch) : existingBranchFolder(f.existing, branches()?.branches ?? []));
  // an emptied folder field goes back to the suggestion (instead of switching it off for good)
  const effectiveFolder = (f: CreateForm) => (f.folderTouched && f.folder.trim() ? f.folder : folderFor(f));
  const project = (id: string) => (L.data()?.projects ?? []).find((p) => p.id === id);
  const previewPath = (f: CreateForm) => {
    const p = project(f.projectId);
    const root = p?.repoRoot ?? p?.path ?? "";
    const cut = Math.max(root.lastIndexOf("/"), root.lastIndexOf("\\"));
    const sep = root.includes("\\") ? "\\" : "/";
    return root ? `${root.slice(0, cut)}${sep}${root.slice(cut + 1)}-worktrees${sep}${effectiveFolder(f) || "…"}` : "";
  };
  const folderProblem = (f: CreateForm) => {
    const name = effectiveFolder(f).trim();
    return name !== "" && !validFolderName(name);
  };
  const branchProblem = (f: CreateForm) => f.kind === "new" && badBranchName(f.newBranch);
  const canCreate = (f: CreateForm) =>
    Boolean(f.projectId) &&
    Boolean(effectiveFolder(f)) &&
    !folderProblem(f) &&
    !branchProblem(f) &&
    (f.kind === "new" ? Boolean(f.newBranch.trim()) : Boolean(f.existing));

  /** A create call is running (a plain flag: a signal read in the same tick would still show the old value). */
  let createBusy = false;
  async function create() {
    const f = form();
    if (!f || createBusy || !canCreate(f)) {
      return;
    }
    createBusy = true;
    const generation = formGeneration;
    setCreating(true);
    setFormError(null);
    try {
      const r = await gw.call<{ path: string }>("worktrees.create", {
        projectId: f.projectId,
        name: effectiveFolder(f).trim(),
        ...(f.kind === "new" ? { newBranch: f.newBranch.trim(), ...(f.base ? { baseRef: f.base } : {}) } : { branch: f.existing }),
      });
      // the dialog may have been closed (or another one opened) while git was working: only close this one
      if (formGeneration === generation) {
        closeCreate();
      }
      // the buttons are free again while the list reloads (the reload can take seconds)
      createBusy = false;
      setCreating(false);
      await L.load(true);
      say("success", tw("created", { path: r.path }));
    } catch (e) {
      if (formGeneration === generation && form()) {
        setFormError(wtErrorText(e));
      } else {
        say("danger", tw("actionFailed", { e: wtErrorText(e) }));
      }
    } finally {
      createBusy = false;
      setCreating(false);
    }
  }

  // --------------------------------------------------------------- remove
  const [rm, setRm] = createSignal<{ w: Worktree; force: boolean; deleteBranch: boolean; needForce: boolean } | null>(null);
  const [removing, setRemoving] = createSignal(false);
  const [rmError, setRmError] = createSignal<string | null>(null);

  /** git refuses without --force for changed or locked worktrees (a missing folder is only pruned). */
  const rmNeedsForce = (d: { w: Worktree; needForce: boolean }) => !d.w.missing && ((d.w.dirtyCount ?? 0) > 0 || d.w.locked || d.needForce);

  /** A remove call is running (plain flag, see createBusy). */
  let removeBusy = false;
  async function confirmRemove() {
    const d = rm();
    if (!d || removeBusy) {
      return;
    }
    removeBusy = true;
    setRemoving(true);
    setRmError(null);
    try {
      const r = await gw.call<{ branchError?: string; branchErrorCode?: string }>("worktrees.remove", {
        projectId: d.w.projectId,
        path: d.w.path,
        force: d.force,
        deleteBranch: d.deleteBranch,
      });
      if (rm()?.w.id === d.w.id) {
        setRm(null);
      }
      const kept = r.branchError ? branchKeptError(r.branchError, r.branchErrorCode) : null;
      say(r.branchError ? "info" : "success", r.branchError ? tw("removedBranchKept", { e: kept ? tw(kept.key, kept.params) : r.branchError }) : tw("removed"));
      // another Remove can start while the list reloads
      removeBusy = false;
      setRemoving(false);
      await L.load(true);
    } catch (e) {
      const code = (e as { details?: { code?: string } })?.details?.code;
      const known = worktreeError(errText(e), code);
      if (known?.key === "errNotWorktree") {
        // removed elsewhere (another window): the list is out of date, so refresh it and close the dialog
        if (rm()?.w.id === d.w.id) {
          setRm(null);
        }
        say("info", tw("errNotWorktree"));
        void L.load(true);
      } else if (rm()?.w.id !== d.w.id) {
        // the dialog was closed while git was working: report here instead of reopening it
        say("danger", tw("actionFailed", { e: wtErrorText(e) }));
      } else if (code === "DIRTY") {
        setRm({ ...(rm() ?? d), needForce: true });
        setRmError(tw("needForce"));
      } else if (code === "LOCKED") {
        setRm({ ...(rm() ?? d), needForce: true });
        setRmError(tw("errLocked"));
      } else {
        setRmError(wtErrorText(e));
      }
    } finally {
      removeBusy = false;
      setRemoving(false);
    }
  }

  return (
    <div class="pm-wt-page">
      <HubPageHeader<SessionHubTab>
        active="worktrees"
        wide
        tabs={sessionHubTabs("worktrees", (tab) => app.navigate(tab))}
        title={tw("title")}
        subtitle={tw("subtitle")}
        actions={
          <span class="pm-hub-actions">
            <button class="btn btn--sm" type="button" disabled={L.loading() || !connected()} onClick={() => void L.load()}>
              <Icon name="repeat" /> {tw("refresh")}
            </button>
            <button
              class="btn btn--sm primary"
              type="button"
              disabled={gitProjects().length === 0}
              title={gitProjects().length === 0 ? (L.loading() && !L.data() ? tw("loading") : tw("newWorktreeDisabled")) : undefined}
              onClick={() => openCreate()}
            >
              <Icon name="folder" /> {tw("newWorktree")}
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
                connected() ? <SettingsEmpty message={tw("unavailable")} /> : <InlineAlert tone="warning" role="status">{tw("offline")}</InlineAlert>
              }
            >
              <Show when={notice()}>
                {(n) => (
                  <InlineAlert tone={n().tone} onDismiss={() => setNotice(null)} dismissLabel={tw("close")}>
                    {n().text}
                  </InlineAlert>
                )}
              </Show>
              <Show when={L.error()}>
                {(e) => (
                  <InlineAlert tone="danger" role="alert" action={<button class="btn btn--sm" type="button" onClick={() => void L.load()}>{tw("retry")}</button>}>
                    {tw("loadFailed", { e: e() })}
                  </InlineAlert>
                )}
              </Show>
              <Show when={!connected() && !L.data() && !L.error()}>
                <InlineAlert tone="warning" role="status">{tw("offline")}</InlineAlert>
              </Show>
              <Show
                when={L.data()}
                fallback={
                  <Show when={!L.error() && connected()}>
                    <SettingsLoadingSkeleton label={tw("loading")} rows={4} />
                  </Show>
                }
              >
                {(d) => (
                  <>
                    <Show when={!d().gitAvailable}>
                      <InlineAlert tone="warning" role="alert">{tw("noGit")}</InlineAlert>
                    </Show>
                    <Show when={d().projects.length === 0}>
                      <SettingsEmpty message={tw("noProjects")} />
                    </Show>
                    <Show when={d().projects.length > 0 && gitProjects().length === 0 && d().gitAvailable}>
                      <SettingsEmpty message={tw("noGitProjects")} />
                    </Show>

                    <For each={gitProjects()}>
                      {(p) => (
                        <SettingsSection
                          title={p.name}
                          description={<span class="pm-hub-mono">{p.repoRoot ?? p.path}</span>}
                          actions={
                            <span class="pm-hub-actions">
                              <Show when={byProject(p.id).some((w) => w.prunable)}>
                                <button class="btn btn--sm" type="button" disabled={busy() !== null} onClick={() => void prune(p)}>
                                  {tw("prune")}
                                </button>
                              </Show>
                              <button class="btn btn--sm" type="button" onClick={() => openCreate(p.id)}>
                                {tw("newWorktree")}
                              </button>
                            </span>
                          }
                        >
                          <For each={sharedProjects(p)}>
                            {(s) => (
                              <div class="pm-hub-item" data-pm-wt-shared={s.id}>
                                <span class="pm-hub-item__main">
                                  <span class="pm-hub-item__title">{s.name}</span>
                                  <span class="pm-hub-item__meta">
                                    <span class="pm-hub-mono">{s.path}</span>
                                  </span>
                                  <span class="pm-hub-item__meta">{tw("sharedNote", { name: p.name })}</span>
                                </span>
                              </div>
                            )}
                          </For>
                          <For each={byProject(p.id)}>
                            {(w) => (
                              <div class="pm-hub-item">
                                <span class="pm-hub-item__main">
                                  <span class="pm-hub-item__title">
                                    <strong>{branchLabel(w)}</strong>
                                  </span>
                                  <span class="pm-hub-item__meta">
                                    <span class="pm-hub-mono">{w.path}</span>
                                  </span>
                                  <span class="pm-hub-item__meta">
                                    <Show when={w.head}>
                                      <Show when={!isUnbornHead(w.head)} fallback={<span>{tw("noCommitsYet")}</span>}>
                                        <span class="pm-hub-mono">{w.head}</span>
                                      </Show>
                                    </Show>
                                    <Show when={w.headSubject}>
                                      <span>{w.headSubject}</span>
                                    </Show>
                                    <Show when={w.dirtyCount != null}>
                                      <span>{w.dirtyCount && w.dirtyCount > 0 ? (w.dirtyCount === 1 ? tw("dirtyOne") : tw("dirtyN", { n: w.dirtyCount })) : tw("clean")}</span>
                                    </Show>
                                    <Show when={w.sessions.length > 0}>
                                      <span>{w.sessions.length === 1 ? tw("sessionOne") : tw("sessionsN", { n: w.sessions.length })}</span>
                                    </Show>
                                  </span>
                                  <Show when={w.sessions.length > 0}>
                                    <span class="pm-hub-item__meta">
                                      <For each={w.sessions.slice(0, 3)}>
                                        {(s) => (
                                          <button class="btn btn--sm" type="button" onClick={() => openChatSession(app, s.key)} title={formatRelativeTimestamp(s.updatedAt)}>
                                            {tw("openSession")}: {s.title}
                                            {s.running ? ` (${tw("running")})` : ""}
                                          </button>
                                        )}
                                      </For>
                                    </span>
                                  </Show>
                                </span>
                                <span class="pm-hub-item__side">
                                  <Show when={w.isMain}>
                                    <span class="pm-hub-badge pm-hub-badge--ok">{tw("main")}</span>
                                  </Show>
                                  <Show when={w.detached}>
                                    <span class="pm-hub-badge">{tw("detached")}</span>
                                  </Show>
                                  <Show when={w.locked}>
                                    <span class="pm-hub-badge pm-hub-badge--warn" title={w.lockReason ?? undefined}>{tw("locked")}</span>
                                  </Show>
                                  <Show when={w.missing}>
                                    <span class="pm-hub-badge pm-hub-badge--danger">{tw("missing")}</span>
                                  </Show>
                                  <Show when={!w.missing}>
                                    <button class="btn btn--sm" type="button" disabled={busy() === w.id} onClick={() => void startSession(w)}>
                                      {tw("newSession")}
                                    </button>
                                  </Show>
                                  <button class="btn btn--sm" type="button" onClick={() => void copyPath(w)}>
                                    {copied() === w.id ? tw("copied") : tw("copyPath")}
                                  </button>
                                  <Show when={!w.isMain}>
                                    <button class="btn btn--sm danger" type="button" onClick={() => { setRmError(null); setRm({ w, force: false, deleteBranch: false, needForce: false }); }}>
                                      {tw("remove")}
                                    </button>
                                  </Show>
                                </span>
                              </div>
                            )}
                          </For>
                        </SettingsSection>
                      )}
                    </For>

                    <Show when={otherProjects().length > 0}>
                      <SettingsSection
                        title={otherProjects().every((p) => p.status === "not_git") ? tw("notGitTitle") : tw("otherTitle")}
                        description={otherProjects().every((p) => p.status === "not_git") ? tw("notGitDesc") : tw("otherDesc")}
                      >
                        <For each={otherProjects()}>
                          {(p) => (
                            <div class="pm-hub-item">
                              <span class="pm-hub-item__main">
                                <span class="pm-hub-item__title">{p.name}</span>
                                <span class="pm-hub-item__meta">
                                  <span class="pm-hub-mono">{p.path}</span>
                                </span>
                                <Show when={projectHint(p)}>
                                  <span class="pm-hub-item__meta">{projectHint(p)}</span>
                                </Show>
                              </span>
                              <span class="pm-hub-item__side">
                                <SettingsStatus kind={p.status === "not_git" ? "muted" : "warn"} label={p.status === "not_git" ? tw("notGitBadge") : tw("unavailableBadge")} />
                              </span>
                            </div>
                          )}
                        </For>
                      </SettingsSection>
                    </Show>
                  </>
                )}
              </Show>
            </Show>
          </div>
        </SettingsPage>
      </SettingsWorkspace>

      <Show when={form()}>
        {(f) => (
          <CodingDialog
            title={tw("dlgTitle")}
            description={tw("dlgDesc")}
            width="560px"
            onClose={closeCreate}
            footer={
              <>
                <button class="btn" type="button" onClick={closeCreate}>{tw("cancel")}</button>
                <button class="btn primary" type="button" disabled={creating() || !canCreate(f())} onClick={() => void create()}>
                  {creating() ? tw("dlgCreating") : tw("dlgCreate")}
                </button>
              </>
            }
          >
            <form
              class="pm-hub-form"
              onSubmit={(e) => { e.preventDefault(); void create(); }}
              onKeyDown={(e) => {
                // the Create button sits in the dialog footer, outside this form: Enter in a text field creates
                if (e.key === "Enter" && !e.isComposing && e.target instanceof HTMLInputElement && e.target.type === "text") {
                  e.preventDefault();
                  void create();
                }
              }}
            >
              <Show when={formError()}>
                {(e) => <InlineAlert tone="danger" role="alert">{e()}</InlineAlert>}
              </Show>
              <label class="pm-hub-field">
                <span>{tw("dlgProject")}</span>
                <select
                  class="settings-input"
                  value={f().projectId}
                  onChange={(e) => {
                    const id = e.currentTarget.value;
                    setForm({ ...f(), projectId: id });
                    void loadBranches(id);
                  }}
                >
                  <For each={gitProjects()}>{(p) => <option value={p.id} selected={p.id === f().projectId}>{p.name}</option>}</For>
                </select>
              </label>
              <div class="pm-hub-actions" role="radiogroup">
                <button class={["btn btn--sm", { primary: f().kind === "new" }]} type="button" role="radio" aria-checked={f().kind === "new" ? "true" : "false"} onClick={() => setForm({ ...f(), kind: "new" })}>
                  {tw("dlgKindNew")}
                </button>
                <button class={["btn btn--sm", { primary: f().kind === "existing" }]} type="button" role="radio" aria-checked={f().kind === "existing" ? "true" : "false"} onClick={() => setForm({ ...f(), kind: "existing" })}>
                  {tw("dlgKindExisting")}
                </button>
              </div>
              <Show when={branchesLoading()}>
                <p class="pm-hub-muted">{tw("dlgBranchesLoading")}</p>
              </Show>
              <Show when={f().kind === "new"}>
                <div class="pm-hub-two">
                  <label class="pm-hub-field">
                    <span>{tw("dlgBranchName")}</span>
                    <input
                      class="settings-input"
                      type="text"
                      maxlength="100"
                      autocomplete="off"
                      spellcheck={false}
                      aria-invalid={branchProblem(f()) ? "true" : undefined}
                      value={f().newBranch}
                      onInput={(e) => setForm({ ...f(), newBranch: e.currentTarget.value })}
                    />
                  </label>
                  <label class="pm-hub-field">
                    <span>{tw("dlgBase")}</span>
                    <select class="settings-input" value={f().base} onChange={(e) => setForm({ ...f(), base: e.currentTarget.value })}>
                      <option value="" selected={!f().base}>HEAD</option>
                      <For each={branches()?.branches ?? []}>{(b) => <option value={b.name} selected={b.name === f().base}>{b.name}</option>}</For>
                    </select>
                  </label>
                </div>
              </Show>
              <Show when={f().kind === "existing"}>
                <label class="pm-hub-field">
                  <span>{tw("dlgExisting")}</span>
                  <select class="settings-input" value={f().existing} onChange={(e) => setForm({ ...f(), existing: e.currentTarget.value })}>
                    <option value="" selected={!f().existing}>{tw("dlgPick")}</option>
                    <For each={selectableBranches(branches()?.branches ?? [])}>
                      {(b) => (
                        <option value={b.name} disabled={Boolean(b.checkedOutAt)} selected={b.name === f().existing}>
                          {b.name} {b.checkedOutAt ? tw("dlgInUse") : ""}
                        </option>
                      )}
                    </For>
                  </select>
                </label>
                <Show when={branches() && selectableBranches(branches()!.branches).length > 0 && selectableBranches(branches()!.branches).every((b) => Boolean(b.checkedOutAt))}>
                  <p class="pm-hub-muted">{tw("noBranchesFree")}</p>
                </Show>
              </Show>
              <Show when={branchProblem(f())}>
                <p class="pm-hub-muted" role="alert">{tw("errBadBranch", { branch: f().newBranch.trim() })}</p>
              </Show>
              <label class="pm-hub-field">
                <span>{tw("dlgFolder")}</span>
                <input
                  class="settings-input"
                  type="text"
                  maxlength="64"
                  autocomplete="off"
                  spellcheck={false}
                  aria-invalid={folderProblem(f()) ? "true" : undefined}
                  value={effectiveFolder(f())}
                  onInput={(e) => {
                    const v = e.currentTarget.value;
                    setForm({ ...f(), folder: v, folderTouched: v.trim() !== "" });
                  }}
                />
              </label>
              <Show when={folderProblem(f())}>
                <p class="pm-hub-muted" role="alert">{tw("errBadFolder")}</p>
              </Show>
              <Show when={previewPath(f())}>
                <p class="pm-hub-muted">{tw("dlgWhere")}: <span class="pm-hub-mono">{previewPath(f())}</span></p>
              </Show>
            </form>
          </CodingDialog>
        )}
      </Show>

      <Show when={rm()}>
        {(d) => (
          <CodingDialog
            title={tw("rmTitle")}
            width="520px"
            onClose={() => setRm(null)}
            footer={
              <>
                <button class="btn" type="button" onClick={() => setRm(null)}>{tw("cancel")}</button>
                <button class="btn danger" type="button" disabled={removing() || (rmNeedsForce(d()) && !d().force)} onClick={() => void confirmRemove()}>
                  {removing() ? tw("rmRemoving") : tw("rmConfirm")}
                </button>
              </>
            }
          >
            <div class="pm-hub-form">
              <Show when={rmError()}>
                {(e) => <InlineAlert tone="warning" role="alert">{e()}</InlineAlert>}
              </Show>
              <p style={{ "overflow-wrap": "anywhere" }}>
                {d().w.missing
                  ? tw("rmTextMissing", { path: d().w.path, branch: d().w.branch })
                  : d().w.detached
                    ? tw("rmTextDetached", { path: d().w.path, head: d().w.head || "HEAD" })
                    : tw("rmText", { path: d().w.path, branch: d().w.branch })}
              </p>
              <Show when={d().w.locked}>
                <InlineAlert tone="warning">{tw("rmLocked", { reason: d().w.lockReason ? ` (${d().w.lockReason})` : "" })}</InlineAlert>
              </Show>
              <Show when={(d().w.dirtyCount ?? 0) > 0}>
                <InlineAlert tone="warning">{(d().w.dirtyCount ?? 0) === 1 ? tw("rmDirtyOne") : tw("rmDirty", { n: d().w.dirtyCount ?? 0 })}</InlineAlert>
              </Show>
              <Show when={d().w.sessions.length > 0}>
                <InlineAlert tone="info">{d().w.sessions.length === 1 ? tw("rmSessionOne") : tw("rmSessions", { n: d().w.sessions.length })}</InlineAlert>
              </Show>
              <Show when={rmNeedsForce(d())}>
                <label class="pm-hub-actions">
                  <input type="checkbox" checked={d().force} onChange={(e) => setRm({ ...d(), force: e.currentTarget.checked })} />
                  <span style={{ "overflow-wrap": "anywhere" }}>{d().w.locked && !((d().w.dirtyCount ?? 0) > 0) ? tw("rmForceLocked") : tw("rmForce")}</span>
                </label>
              </Show>
              <Show when={!d().w.detached}>
                <label class="pm-hub-actions">
                  <input type="checkbox" checked={d().deleteBranch} onChange={(e) => setRm({ ...d(), deleteBranch: e.currentTarget.checked })} />
                  <span style={{ "overflow-wrap": "anywhere" }}>{tw("rmDeleteBranch", { branch: d().w.branch })}</span>
                </label>
              </Show>
            </div>
          </CodingDialog>
        )}
      </Show>
    </div>
  );
}
