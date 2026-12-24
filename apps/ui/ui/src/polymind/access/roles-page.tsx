// POLYMIND: Roles. Permission presets (read-only, coder, full) and custom roles, each a matrix of what an agent may do
// without asking plus a tool allowlist, given to agents, projects or everything.
import { createMemo, createSignal, For, Show } from "solid-js";
import { SettingsSelect } from "../../components/solid/settings-select.tsx";
import { SettingsRow, SettingsSection, SettingsStatus } from "../../components/solid/settings-ui.tsx";
import { showToast } from "../../lib/toast.ts";
import { visibleText } from "../common/visible-text.ts";
import { MATRIX_KEYS, presetKey, setMatrixKey, toolChoices, type MatrixKey } from "./logic.ts";
import { call, createNotice, loadOnce } from "./rpc.ts";
import { ta, type AccessStringKey } from "./strings.ts";
import { ConfirmButton, PageShell } from "./ui.tsx";

type Matrix = Record<string, boolean>;
type Role = { id: string; name: string; description: string; builtin: boolean; autoApprove: Matrix; tools: string[]; allTools: boolean };
type AgentRow = { id: string; handle: string; name: string; builtin: boolean; toolCount: number; allTools: boolean; roleId: string | null };
type ProjectRow = { id: string; name: string; path: string; roleId: string | null };
type Overview = {
  roles: Role[];
  agents: AgentRow[];
  projects: ProjectRow[];
  globalRoleId: string | null;
  tools: { name: string; mcp: boolean }[];
};
type Draft = { id: string | null; name: string; description: string; aa: Matrix; allTools: boolean; tools: string[] };

const MATRIX_LABEL: Record<MatrixKey, AccessStringKey> = {
  readProject: "rolAa_readProject",
  readAll: "rolAa_readAll",
  editProject: "rolAa_editProject",
  editAll: "rolAa_editAll",
  executeSafe: "rolAa_executeSafe",
  executeAll: "rolAa_executeAll",
  browser: "rolAa_browser",
  network: "rolAa_network",
  mcp: "rolAa_mcp",
};

export function roleName(r: Role): string {
  return r.builtin ? ta(presetKey(r.id, "name") as AccessStringKey) : r.name;
}
export function roleDesc(r: Role): string {
  return r.builtin ? ta(presetKey(r.id, "desc") as AccessStringKey) : r.description;
}

/**
 * A role was saved, deleted or taken off. What the server adds (YOLO stayed off, a tool list stayed) is also a toast: the notice of the page is at
 * the top, far above the list the user is in.
 */
export function sayRoleGone(say: (tone: "success", text: string) => void, done: string, notice?: string) {
  say("success", [done, notice].filter(Boolean).join(" "));
  if (notice) {
    showToast({ message: notice, severity: "warning" });
  }
}

type Assigned = {
  sessionsUpdated: number;
  sessionsKept?: number;
  /** The first of the kept chats by name (newer servers). */
  keptSessions?: { key: string; title: string; archived?: boolean }[];
  /** Chats whose folder did not answer: they get the role before they run next (newer servers). */
  sessionsLate?: number;
};

const NAMED_CHATS = 3;

/**
 * What is said after a role was given: how many chats follow it now, and how many keep the mode the user chose for them
 * (a chat set to Full stays Full under a read-only role), with the names of the first ones, and how many get the role
 * later. An older server does not send these fields: nothing is added.
 */
export function roleGivenText(r: Assigned): string {
  const out = [ta("rolApplied", { n: r.sessionsUpdated })];
  const kept = r.sessionsKept;
  if (typeof kept === "number" && kept > 0) {
    out.push(ta(kept === 1 ? "rolKeptOne" : "rolKept", { n: kept }));
    const names = (r.keptSessions ?? []).slice(0, NAMED_CHATS).map((s) => `“${visibleText(s.title)}”`);
    if (names.length > 0) {
      const more = kept - names.length;
      out.push(ta(more > 0 ? "rolKeptNamesMore" : "rolKeptNames", { names: names.join(", "), n: more }));
    }
  }
  const late = r.sessionsLate;
  if (typeof late === "number" && late > 0) {
    out.push(ta(late === 1 ? "rolLateOne" : "rolLate", { n: late }));
  }
  return out.join(" ");
}

function MatrixView(props: { aa: Matrix }) {
  return (
    <div class="pm-acc-meta">
      <For each={MATRIX_KEYS.filter((k) => props.aa[k])} keyed={(k) => k}>
        {(k) => <span class="pm-acc-chip">{ta(MATRIX_LABEL[k()])}</span>}
      </For>
    </div>
  );
}

export function RolesPage() {
  const o = loadOnce<Overview>("polymind.roles.list");
  const n = createNotice();
  const [draft, setDraft] = createSignal<Draft | null>(null);
  const [busy, setBusy] = createSignal(false);
  const roles = () => o.data()?.roles ?? [];
  const roleOptions = createMemo(() => [
    { value: "", label: ta("rolNoRole") },
    ...roles().map((r) => ({ value: r.id, label: roleName(r) })),
  ]);
  const nameOf = (id: string | null) => {
    const r = roles().find((x) => x.id === id);
    return r ? roleName(r) : ta("rolNoRole");
  };

  const edit = (r: Role | null, copy = false) =>
    setDraft({
      id: r && !copy ? r.id : null,
      name: r ? (copy ? `${roleName(r)} 2` : r.name) : "",
      description: r ? roleDesc(r) : "",
      aa: { ...(r?.autoApprove ?? { readProject: true }) },
      allTools: r ? r.allTools : false,
      tools: r?.tools ? [...r.tools] : [],
    });

  // Plain flag, not the signal: two clicks in one tick must save one role, not two copies.
  let saving = false;
  const save = async () => {
    const d = draft();
    if (!d || !d.name.trim() || saving) {
      return;
    }
    saving = true;
    setBusy(true);
    try {
      const r = await call<{ notice?: string }>("polymind.roles.save", {
        id: d.id ?? undefined,
        name: d.name.trim(),
        description: d.description.trim(),
        autoApprove: { ...d.aa, yolo: false },
        tools: d.allTools ? [] : d.tools,
      });
      setDraft(null);
      // the server says when an agent kept a tool list the user changed
      sayRoleGone(n.say, d.id ? ta("rolSavedReapplied") : ta("rolSaved"), r?.notice);
      await o.reload(true);
    } catch (e) {
      n.fail(e);
    } finally {
      saving = false;
      setBusy(false);
    }
  };

  const del = async (id: string) => {
    try {
      const r = await call<{ notice?: string }>("polymind.roles.delete", { id });
      sayRoleGone(n.say, ta("rolDeleted"), r?.notice);
      await o.reload(true);
    } catch (e) {
      n.fail(e);
    }
  };

  const assign = async (kind: "agent" | "project" | "global", target: string, roleId: string) => {
    try {
      if (roleId) {
        const r = await call<Assigned>("polymind.roles.assign", { roleId, kind, target });
        n.say("success", roleGivenText(r));
      } else {
        // the server says when YOLO stayed off after the role went
        const r = await call<{ notice?: string }>("polymind.roles.unassign", { kind, target });
        sayRoleGone(n.say, ta("rolRemoved"), r?.notice);
      }
    } catch (e) {
      n.fail(e);
    }
    await o.reload(true);
  };

  /** Selecting a role asks first: it rewrites tool lists and the sessions that exist. */
  const [pending, setPending] = createSignal<{ kind: "agent" | "project" | "global"; target: string; roleId: string; name: string } | null>(null);

  /** The select snaps back to the current role until the user confirms the change. */
  const choose = (e: Event & { currentTarget: HTMLSelectElement }, kind: "agent" | "project" | "global", target: string, current: string | null, name: string) => {
    const v = e.currentTarget.value;
    e.currentTarget.value = current ?? "";
    if (v === (current ?? "")) {
      return;
    }
    if (v) {
      setPending({ kind, target, roleId: v, name });
    } else {
      void assign(kind, target, "");
    }
  };

  return (
    <PageShell
      name="roles"
      method="polymind.roles.list"
      intro={ta("rolIntro")}
      notice={n.notice()}
      onClearNotice={n.clear}
      error={o.error()}
      onRetry={() => void o.reload()}
      ready={o.data() !== null}
      actions={
        <button type="button" class="btn btn--sm primary" onClick={() => edit(null)}>
          {ta("rolNew")}
        </button>
      }
    >
      <Show when={o.data()}>
        {(d) => (
          <>
            <SettingsSection title={ta("rolRoles")} description={ta("rolRolesDesc")}>
              <For each={roles()} keyed={(r) => r.id}>
                {(r) => (
                  <div class="pm-acc-item">
                    <SettingsRow
                      title={
                        <span class="pm-acc-title">
                          {roleName(r())}
                          <Show when={r().builtin}>
                            <SettingsStatus kind="muted" dot={false} label={ta("rolBuiltin")} />
                          </Show>
                        </span>
                      }
                      description={roleDesc(r())}
                      stacked
                      control={
                        <div class="pm-acc-stack">
                          <MatrixView aa={r().autoApprove} />
                          <span class="pm-acc-hint">{r().allTools ? ta("rolToolsAll") : ta("rolToolsN", { n: r().tools.length })}</span>
                          <span class="pm-acc-actions">
                            <Show
                              when={!r().builtin}
                              fallback={
                                <button type="button" class="btn btn--sm btn--ghost" onClick={() => edit(r(), true)}>
                                  {ta("rolCopy")}
                                </button>
                              }
                            >
                              <button type="button" class="btn btn--sm" onClick={() => edit(r())}>
                                {ta("edit")}
                              </button>
                              <ConfirmButton label={ta("delete")} message={ta("rolDeleteConfirm")} danger onConfirm={() => del(r().id)} />
                            </Show>
                          </span>
                        </div>
                      }
                    />
                  </div>
                )}
              </For>
            </SettingsSection>

            <Show when={draft()}>
              {(dr) => (
                <SettingsSection title={dr().id ? ta("edit") : ta("rolNew")}>
                  <div
                    class="pm-acc-panel"
                    onKeyDown={(e) => {
                      // Esc closes the editor without saving, like Cancel.
                      if (e.key === "Escape" && !busy()) {
                        e.preventDefault();
                        e.stopPropagation();
                        setDraft(null);
                      }
                    }}
                  >
                    <div class="pm-acc-field">
                      <label for="pm-role-name">{ta("rolName")}</label>
                      {/* The editor opens below the list: it takes the focus, which also scrolls it into view. */}
                      <input
                        id="pm-role-name"
                        class="pm-acc-input"
                        type="text"
                        maxlength="60"
                        ref={(el) => queueMicrotask(() => el.isConnected && el.focus())}
                        value={dr().name}
                        onInput={(e) => setDraft({ ...dr(), name: e.currentTarget.value })}
                      />
                    </div>
                    <div class="pm-acc-field">
                      <label for="pm-role-desc">{ta("rolDesc")}</label>
                      <input id="pm-role-desc" class="pm-acc-input" type="text" maxlength="300" value={dr().description} onInput={(e) => setDraft({ ...dr(), description: e.currentTarget.value })} />
                    </div>
                    <div class="pm-acc-field">
                      <span class="pm-acc-label">{ta("rolMatrix")}</span>
                      <div class="pm-acc-matrix">
                        <For each={[...MATRIX_KEYS]} keyed={(k) => k}>
                          {(k) => (
                            <label class="pm-acc-check">
                              <input type="checkbox" checked={dr().aa[k()] === true} onChange={(e) => setDraft({ ...dr(), aa: setMatrixKey(dr().aa, k(), e.currentTarget.checked) })} />
                              {ta(MATRIX_LABEL[k()])}
                            </label>
                          )}
                        </For>
                      </div>
                      <span class="pm-acc-hint">{ta("rolNoYolo")}</span>
                    </div>
                    <div class="pm-acc-field">
                      <span class="pm-acc-label">{ta("rolTools")}</span>
                      <label class="pm-acc-check">
                        <input type="checkbox" checked={dr().allTools} onChange={(e) => setDraft({ ...dr(), allTools: e.currentTarget.checked })} />
                        {ta("rolToolsAllLabel")}
                      </label>
                      <Show when={!dr().allTools}>
                        <div class="pm-acc-tools" role="group" aria-label={ta("rolToolsOnly")}>
                          <For each={toolChoices(d().tools, dr().tools)} keyed={(t) => t.name}>
                            {(t) => (
                              <label class="pm-acc-check">
                                <input
                                  type="checkbox"
                                  checked={dr().tools.includes(t().name)}
                                  onChange={(e) =>
                                    setDraft({
                                      ...dr(),
                                      tools: e.currentTarget.checked ? [...dr().tools, t().name] : dr().tools.filter((x) => x !== t().name),
                                    })
                                  }
                                />
                                <span class="pm-acc-mono">{t().name}</span>
                                <Show when={!t().known}>
                                  <span class="pm-acc-hint">({ta("rolToolGone")})</span>
                                </Show>
                              </label>
                            )}
                          </For>
                        </div>
                      </Show>
                    </div>
                    <div class="pm-acc-actions">
                      <button type="button" class="btn btn--sm primary" disabled={busy() || !dr().name.trim() || (!dr().allTools && dr().tools.length === 0)} onClick={() => void save()}>
                        {ta("save")}
                      </button>
                      <button type="button" class="btn btn--sm btn--ghost" onClick={() => setDraft(null)}>
                        {ta("cancel")}
                      </button>
                    </div>
                  </div>
                </SettingsSection>
              )}
            </Show>

            <SettingsSection title={ta("rolAssign")} description={ta("rolAssignDesc")}>
              <Show when={pending()}>
                {(p) => (
                  <div class="pm-acc-panel">
                    <span class="pm-acc-hint">
                      {p().kind === "global"
                        ? ta("rolGlobalChange", { role: nameOf(p().roleId) })
                        : ta("rolAssignConfirm", { role: nameOf(p().roleId), name: p().name })}
                    </span>
                    <div class="pm-acc-actions">
                      <button
                        type="button"
                        class="btn btn--sm primary"
                        onClick={() => {
                          const x = p();
                          setPending(null);
                          void assign(x.kind, x.target, x.roleId);
                        }}
                      >
                        {ta("confirm")}
                      </button>
                      <button type="button" class="btn btn--sm btn--ghost" onClick={() => setPending(null)}>
                        {ta("cancel")}
                      </button>
                    </div>
                  </div>
                )}
              </Show>
              <SettingsRow
                title={ta("rolGlobal")}
                description={ta("rolGlobalDesc")}
                control={
                  <SettingsSelect
                    value={d().globalRoleId ?? ""}
                    options={roleOptions()}
                    aria-label={ta("rolGlobal")}
                    onChange={(e) => choose(e, "global", "", d().globalRoleId, "")}
                  />
                }
              />
              <For each={d().agents} keyed={(a) => a.id}>
                {(a) => (
                  <SettingsRow
                    title={a().name || a().handle}
                    description={`@${a().handle} · ${a().allTools ? ta("rolAgentAllTools") : ta("rolAgentToolsNote", { n: a().toolCount })}`}
                    control={
                      <SettingsSelect
                        value={a().roleId ?? ""}
                        options={roleOptions()}
                        aria-label={ta("rolPickFor", { name: a().name || a().handle })}
                        onChange={(e) => choose(e, "agent", a().id, a().roleId, a().name || a().handle)}
                      />
                    }
                  />
                )}
              </For>
              <Show when={d().agents.length === 0}>
                <SettingsRow title={ta("rolNoAgents")} />
              </Show>
              <For each={d().projects} keyed={(p) => p.id}>
                {(p) => (
                  <SettingsRow
                    title={p().name}
                    description={<span class="pm-acc-mono">{p().path}</span>}
                    control={
                      <SettingsSelect
                        value={p().roleId ?? ""}
                        options={roleOptions()}
                        aria-label={ta("rolPickFor", { name: p().name })}
                        onChange={(e) => choose(e, "project", p().id, p().roleId, p().name)}
                      />
                    }
                  />
                )}
              </For>
              <Show when={d().projects.length === 0}>
                <SettingsRow title={ta("rolNoProjects")} />
              </Show>
            </SettingsSection>
          </>
        )}
      </Show>
    </PageShell>
  );
}
