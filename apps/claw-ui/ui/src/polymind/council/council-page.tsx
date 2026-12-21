// POLYMIND: Council ("Konsey") page: AgentCouncil port. Project + roles + task composer, live stage cards,
// summary, Execute Plan (code -> review -> tests -> UI build -> deploy) and saved history.
import { createEffect, createSignal, For, Show } from "solid-js";
import { HubPageHeader } from "../../components/solid/hub-page-header.tsx";
import { Icon, type IconName } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { MarkdownHtml } from "../../components/solid/markdown-html.tsx";
import { SettingsDisclosure } from "../../components/solid/settings-disclosure.tsx";
import {
  SettingsEmpty,
  SettingsPage,
  SettingsRow,
  SettingsSection,
  SettingsSegmented,
  SettingsStatus,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { Switch } from "../../components/solid/switch.tsx";
import { copyToClipboard } from "../../lib/clipboard.ts";
import { projectGateway } from "../../lib/reactive/application.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import {
  ROLE_KEYS,
  phaseState,
  type AgentAvailability,
  type AgentResponse,
  type AttemptView,
  type CouncilLang,
  type PendingApproval,
  type PhaseState,
  type RoleKey,
  type RunView,
  type StageView,
} from "./model.ts";
import * as S from "./store.ts";
import { tc, type CouncilStringKey } from "./strings.ts";
import "./council.css";

const ROLE_ICON: Record<string, IconName> = {
  analyst: "search",
  coder: "terminal",
  reviewer: "badgeCheck",
  security: "shieldCheck",
  tester: "flaskConical",
};

function uiLang(): CouncilLang {
  return getLocale() === "tr" ? "tr" : "en";
}
function effectiveLang(): CouncilLang {
  return S.lang() ?? uiLang();
}
const secs = (n: number) => tc("seconds", { n: n < 10 ? n.toFixed(1) : Math.round(n) });
const roleTitle = (role: string) => {
  const key = `roleTitle_${role}` as CouncilStringKey;
  return ROLE_KEYS.includes(role as RoleKey) ? tc(key) : role;
};

// ---------------------------------------------------------------- building blocks

type ChipKind = "ok" | "warn" | "danger" | "accent" | "running" | "muted";
function Chip(props: { kind: ChipKind; label: string }) {
  return <SettingsStatus kind={props.kind} label={props.label} />;
}

function stageChip(status: StageView["status"]) {
  switch (status) {
    case "running":
      return <Chip kind="running" label={tc("running")} />;
    case "done":
      return <Chip kind="ok" label={tc("done")} />;
    case "limited":
      return <Chip kind="warn" label={tc("limited")} />;
    case "cancelled":
      return <Chip kind="muted" label={tc("cancelled")} />;
    default:
      return <Chip kind="danger" label={tc("failed")} />;
  }
}

function Working(props: { label: string }) {
  return (
    <div class="council-working" role="status">
      <span class="council-working__dots" aria-hidden="true">
        <i />
        <i />
        <i />
      </span>
      {props.label}
    </div>
  );
}

function ResponseBody(props: { response?: AgentResponse; running?: boolean }) {
  return (
    <Show
      when={props.response}
      fallback={
        <Show when={props.running}>
          <Working label={tc("running")} />
        </Show>
      }
    >
      {(r) => (
        <Show
          when={r().success && r().content}
          fallback={
            <div class={["council-fail", { "council-fail--limited": r().isLimited }]} role="note">
              {r().error || tc("noOutput")}
            </div>
          }
        >
          <MarkdownHtml class="chat-text council-md" markdown={r().content} />
        </Show>
      )}
    </Show>
  );
}

function StageCard(props: { stage: StageView; collapsedDefault?: boolean }) {
  const [collapsed, setCollapsed] = createSignal(props.collapsedDefault ?? false);
  const resp = () => props.stage.response;
  return (
    <article
      class={["council-card", `council-card--${props.stage.status}`]}
      aria-label={`${props.stage.roleTitle} · ${props.stage.agentName}`}
    >
      <header class="council-card__head">
        <span class="council-card__icon" aria-hidden="true">
          <Icon name={ROLE_ICON[props.stage.role] ?? "bot"} />
        </span>
        <div class="council-card__title">
          <span class="council-card__role">{ROLE_KEYS.includes(props.stage.role as RoleKey) ? roleTitle(props.stage.role) : props.stage.roleTitle || props.stage.role}</span>
          <span class="council-card__agent">
            {props.stage.agentName}
            <Show when={props.stage.total > 0 && props.stage.stage > 0}>
              <span class="council-card__step">
                {" "}
                · {tc("stage", { n: props.stage.stage, total: props.stage.total })}
              </span>
            </Show>
          </span>
        </div>
        <div class="council-card__meta">
          <Show when={resp()}>{(r) => <span class="council-time">{secs(r().executionTimeSecs)}</span>}</Show>
          {stageChip(props.stage.status)}
          <Show when={resp()?.success && resp()?.content}>
            <button
              class="council-iconbtn"
              type="button"
              aria-label={collapsed() ? tc("expand") : tc("collapse")}
              aria-expanded={collapsed() ? "false" : "true"}
              onClick={() => setCollapsed(!collapsed())}
            >
              <Icon name={collapsed() ? "chevronRight" : "chevronDown"} />
            </button>
          </Show>
        </div>
      </header>
      <Show when={!collapsed()}>
        <div class="council-card__body">
          <ResponseBody response={resp()} running={props.stage.status === "running"} />
        </div>
      </Show>
    </article>
  );
}

function SummaryCard(props: { run: RunView }) {
  return (
    <Show when={props.run.summary}>
      {(s) => (
        <section class="council-summary" aria-label={tc("summary")}>
          <h3 class="council-summary__title">{tc("summary")}</h3>
          <table class="council-table">
            <thead>
              <tr>
                <th>{tc("colMember")}</th>
                <th>{tc("colRole")}</th>
                <th>{tc("colStatus")}</th>
                <th class="council-table__num">{tc("colTime")}</th>
              </tr>
            </thead>
            <tbody>
              <For each={s().rows} keyed={(row) => `${row.agentId}:${row.role}`}>
                {(row) => (
                  <tr>
                    <td>{row().name}</td>
                    <td class="council-table__muted">{row().role}</td>
                    <td>
                      <Chip
                        kind={row().isLimited ? "warn" : row().success ? "ok" : "danger"}
                        label={row().isLimited ? tc("limited") : row().success ? tc("done") : tc("failed")}
                      />
                    </td>
                    <td class="council-table__num">{secs(row().seconds)}</td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
          <p class="council-summary__total">
            {tc("totalTime", {
              n: Math.round(s().totalSeconds),
              ok: s().succeeded,
              bad: s().failed,
              lim: s().limited,
            })}
          </p>
        </section>
      )}
    </Show>
  );
}

function ApprovalNotice(props: { approvals: PendingApproval[] }) {
  return (
    <Show when={props.approvals.length > 0}>
      <InlineAlert tone="warning" role="status" title={tc("awaitingApproval")}>
        <For each={props.approvals} keyed={(a) => a.id}>
          {(a) => (
            <div class="council-approval">
              <strong>{tc(`act_${a().action}` as CouncilStringKey)}</strong>
              <code class="council-approval__detail">{a().detail}</code>
            </div>
          )}
        </For>
        <div class="council-approval__hint">{tc("approvalHint")}</div>
      </InlineAlert>
    </Show>
  );
}

// ----------------------------------------------------------------- execute view

const PHASES = [1, 2, 3, 4, 5] as const;

function phaseChip(state: PhaseState, phase: number, run: RunView) {
  switch (state) {
    case "running":
      return <Chip kind="running" label={tc("running")} />;
    case "passed":
      return <Chip kind="ok" label={phase === 2 ? tc("approved") : tc("passed")} />;
    case "skipped":
      return <Chip kind="muted" label={tc("skipped")} />;
    case "failed":
      return <Chip kind="danger" label={phase === 2 ? tc("changesRequested") : tc("failed")} />;
    default:
      return <Chip kind="muted" label={run.finished ? tc("skipped") : tc("pending")} />;
  }
}

function AttemptBlock(props: { phase: number; attempt: AttemptView }) {
  const a = () => props.attempt;
  return (
    <div class="council-attempt">
      <div class="council-attempt__head">
        <span class="council-attempt__label">{tc("attempt", { n: a().attempt, max: a().maxAttempts })}</span>
        <Show when={a().agentName}>
          <span class="council-attempt__agent">{a().agentName}</span>
        </Show>
      </div>
      <For each={a().swaps}>
        {(swap) => (
          <div class="council-swap" role="note">
            <Icon name="users" />
            <span>{tc("coderSwapped", { from: swap.from, to: swap.to })}</span>
            <Show when={swap.reason}>
              <span class="council-swap__reason"> — {swap.reason}</span>
            </Show>
          </div>
        )}
      </For>
      <For each={a().outputs}>
        {(out) => (
          <details class="council-output">
            <summary>
              <span>{out.name}</span>
              <span class="council-time">{secs(out.executionTimeSecs)}</span>
              {out.success ? (
                <Chip kind="ok" label={tc("done")} />
              ) : (
                <Chip kind={out.isLimited ? "warn" : "danger"} label={out.isLimited ? tc("limited") : tc("failed")} />
              )}
            </summary>
            <ResponseBody response={out} />
          </details>
        )}
      </For>
      <Show when={a().modified}>
        {(m) => (
          <details class="council-output">
            <summary>
              <span>{tc("modifiedFiles")}</span>
            </summary>
            <pre class="council-pre">{m()}</pre>
          </details>
        )}
      </Show>
      <Show when={a().review}>
        {(r) => (
          <div class={["council-verdict", r().approved ? "council-verdict--ok" : "council-verdict--no"]}>
            <div class="council-verdict__head">
              <Icon name={r().approved ? "badgeCheck" : "circleAlert"} />
              <strong>
                {tc("reviewVerdict")}: {r().approved ? tc("approved") : tc("changesRequested")}
              </strong>
              <Show when={r().reviewerName}>
                <span class="council-attempt__agent">{tc("reviewedBy", { name: r().reviewerName })}</span>
              </Show>
            </div>
            <Show when={r().feedback}>
              <MarkdownHtml class="chat-text council-md" markdown={r().feedback} />
            </Show>
          </div>
        )}
      </Show>
      <Show when={a().result}>
        {(res) => (
          <div class="council-result">
            <div class="council-result__head">
              <code class="council-result__cmd">{res().command || tc("noCommand")}</code>
              <Show when={res().exitCode !== null && res().exitCode !== undefined && !res().skipped}>
                <span class="council-time">{tc("exitCode", { n: String(res().exitCode) })}</span>
              </Show>
              <Show when={props.phase === 5 && res().passed && !res().skipped}>
                <Chip kind="ok" label={tc("deployed")} />
              </Show>
              <Show when={props.phase === 5 && res().skipped}>
                <Chip kind="muted" label={tc("deploySkipped")} />
              </Show>
            </div>
            <Show when={res().outputTail}>
              <details class="council-output" open={!res().passed}>
                <summary>
                  <span>{tc("outputTail")}</span>
                </summary>
                <pre class="council-pre council-pre--tail">{res().outputTail}</pre>
              </details>
            </Show>
          </div>
        )}
      </Show>
    </div>
  );
}

function ExecutionView(props: { run: RunView }) {
  return (
    <section class="council-exec" aria-label={tc("executeTitle")}>
      <ApprovalNotice approvals={props.run.approvals} />
      <ol class="council-phases">
        <For each={PHASES}>
          {(phase) => {
            const view = () => props.run.phases.find((p) => p.phase === phase);
            const state = () => phaseState(props.run, phase);
            return (
              <li class={["council-phase", `council-phase--${state()}`]}>
                <div class="council-phase__rail" aria-hidden="true">
                  <span class="council-phase__dot">{phase}</span>
                </div>
                <div class="council-phase__main">
                  <header class="council-phase__head">
                    <div class="council-phase__title">
                      <span>{tc(`phase${phase}` as CouncilStringKey)}</span>
                      <span class="council-phase__desc">{tc(`phaseDesc${phase}` as CouncilStringKey)}</span>
                    </div>
                    {phaseChip(state(), phase, props.run)}
                  </header>
                  <Show when={(view()?.attempts.length ?? 0) > 0}>
                    <For each={view()?.attempts ?? []} keyed={(x) => x.attempt}>
                      {(attempt) => <AttemptBlock phase={phase} attempt={attempt()} />}
                    </For>
                  </Show>
                </div>
              </li>
            );
          }}
        </For>
      </ol>
      <Show when={props.run.log.length > 0}>
        <details class="council-output council-log">
          <summary>
            <span>{tc("log")}</span>
          </summary>
          <ul class="council-log__list">
            <For each={props.run.log}>
              {(line) => <li class={`council-log__line council-log__line--${line.level}`}>{line.text}</li>}
            </For>
          </ul>
        </details>
      </Show>
      <Show when={props.run.finished}>
        {(f) => (
          <InlineAlert tone={f().success ? "success" : "warning"} role="status">
            <strong>{f().success ? tc("finishedOk") : tc("finishedFail")}</strong>
            <Show when={f().message}>
              <span> {f().message}</span>
            </Show>
          </InlineAlert>
        )}
      </Show>
    </section>
  );
}

// ------------------------------------------------------------------- sections

function ProjectSection() {
  const projects = () => S.scan()?.projects ?? [];
  const registered = () => S.scan()?.registered ?? [];
  const onPick = (value: string) => {
    if (!value) {
      return;
    }
    const all = [...projects().map((p) => ({ name: p.name, path: p.path })), ...registered()];
    const hit = all.find((p) => p.path === value);
    void S.chooseProject(value, hit?.name ?? "", uiLang());
  };
  return (
    <SettingsSection title={tc("project")} description={tc("projectDesc")}>
      <SettingsRow
        stacked
        title={tc("sourceDir")}
        description={tc("sourceDirDesc")}
        control={
          <div class="council-inline">
            <input
              class="settings-input council-input"
              type="text"
              aria-label={tc("sourceDir")}
              placeholder={tc("sourceDirPlaceholder")}
              value={S.sourceDir()}
              onInput={(e) => S.setSourceDir(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  void S.runScan();
                }
              }}
            />
            <button class="btn btn--sm" type="button" disabled={S.scanning()} onClick={() => void S.runScan()}>
              {S.scanning() ? tc("scanning") : tc("scan")}
            </button>
          </div>
        }
      />
      <SettingsRow
        stacked
        title={tc("pickProject")}
        control={
          <select class="settings-select council-select" aria-label={tc("pickProject")} onChange={(e) => onPick(e.currentTarget.value)}>
            <option value="" selected={!S.projectPath()}>
              {projects().length === 0 && registered().length === 0 ? tc("noProjects") : tc("pickProject")}
            </option>
            <Show when={projects().length > 0}>
              <optgroup label={tc("scanned")}>
                <For each={projects()} keyed={(p) => p.path}>
                  {(p) => (
                    <option value={p().path} selected={p().path === S.projectPath()}>
                      {p().name}
                      {p().hasGit ? ` (${tc("gitRepo")})` : ""} · {p().modified}
                    </option>
                  )}
                </For>
              </optgroup>
            </Show>
            <Show when={registered().length > 0}>
              <optgroup label={tc("registered")}>
                <For each={registered()} keyed={(p) => p.path}>
                  {(p) => (
                    <option value={p().path} selected={p().path === S.projectPath()}>
                      {p().name}
                    </option>
                  )}
                </For>
              </optgroup>
            </Show>
          </select>
        }
      />
      <SettingsRow
        stacked
        title={tc("projectPath")}
        control={
          <input
            class="settings-input council-input"
            type="text"
            aria-label={tc("projectPath")}
            placeholder={tc("projectPathPlaceholder")}
            value={S.projectPath()}
            onChange={(e) => S.setManualPath(e.currentTarget.value, uiLang())}
          />
        }
      />
      <SettingsRow
        title={tc("language")}
        description={tc("languageDesc")}
        control={
          <SettingsSegmented<CouncilLang>
            ariaLabel={tc("language")}
            value={effectiveLang()}
            options={[
              { value: "en", label: "EN" },
              { value: "tr", label: "TR" },
            ]}
            onChange={(value) => S.setLang(value)}
          />
        }
      />
    </SettingsSection>
  );
}

function MemberSelect(props: { role: RoleKey; value: string; onChange: (id: string) => void }) {
  const m = () => S.members();
  const known = () => {
    const mm = m();
    if (!mm) {
      return true;
    }
    return (
      mm.cli.some((c) => c.id === props.value) ||
      mm.models.some((x) => x.id === props.value) ||
      mm.aliases.some((x) => x.id === props.value)
    );
  };
  return (
    <select class="settings-select council-select" aria-label={roleTitle(props.role)} onChange={(e) => props.onChange(e.currentTarget.value)}>
      <Show when={!known()}>
        <option value={props.value} selected>
          {props.value}
        </option>
      </Show>
      <optgroup label={tc("memberCli")}>
        <For each={m()?.cli ?? []} keyed={(c) => c.id}>
          {(c) => (
            <option value={c().id} selected={props.value === c().id}>
              {c().name}
              {c().installed ? "" : ` (${tc("notInstalled")})`}
            </option>
          )}
        </For>
      </optgroup>
      <Show when={(m()?.models.length ?? 0) > 0}>
        <optgroup label={tc("memberModels")}>
          <For each={m()?.models ?? []} keyed={(x) => x.id}>
            {(x) => (
              <option value={x().id} selected={props.value === x().id}>
                {x().providerName ?? x().provider} · {x().name}
                {x().available ? "" : ` (${tc("unavailableModel")})`}
              </option>
            )}
          </For>
        </optgroup>
      </Show>
      <Show when={(m()?.aliases.length ?? 0) > 0}>
        <optgroup label={tc("memberAliases")}>
          <For each={m()?.aliases ?? []} keyed={(x) => x.id}>
            {(x) => (
              <option value={x().id} selected={props.value === x().id}>
                {x().name}
              </option>
            )}
          </For>
        </optgroup>
      </Show>
    </select>
  );
}

function memberBadge(id: string) {
  const m = S.members();
  const cli = m?.cli.find((c) => c.id === id);
  if (cli) {
    return cli.installed ? <Chip kind="ok" label={tc("installed")} /> : <Chip kind="warn" label={tc("notInstalled")} />;
  }
  const model = m?.models.find((x) => x.id === id);
  if (model && !model.available) {
    return <Chip kind="warn" label={tc("unavailableModel")} />;
  }
  return null;
}

function RolesSection() {
  const draft = () => S.rolesDraft();
  const table = () => S.roles()?.table ?? [];
  const dirty = () => JSON.stringify(S.roles()?.roles) !== JSON.stringify(draft());
  const scopeLabel = () => {
    const sc = S.roles()?.scope;
    return sc === "project" ? tc("scopeProject") : sc === "default" ? tc("scopeDefault") : tc("scopeBuiltin");
  };
  const setMember = (role: RoleKey, id: string) => {
    const d = draft();
    if (d) {
      S.setRolesDraft({ ...d, [role]: id });
    }
  };
  const toggle = (role: RoleKey, on: boolean) => {
    const d = draft();
    if (!d) {
      return;
    }
    const set = new Set(d.activeSteps);
    if (on) {
      set.add(role);
    } else {
      set.delete(role);
    }
    S.setRolesDraft({ ...d, activeSteps: ROLE_KEYS.filter((k) => set.has(k)) });
  };
  return (
    <SettingsSection
      title={tc("roles")}
      description={tc("rolesDesc")}
      actions={
        <>
          <span class="council-scope">{scopeLabel()}</span>
          <button class="btn btn--sm" type="button" disabled={!dirty()} onClick={() => S.setRolesDraft(S.roles()?.roles ?? null)}>
            {tc("resetRoles")}
          </button>
          <button class="btn btn--sm primary" type="button" disabled={!dirty()} onClick={() => void S.saveRoles(uiLang())}>
            {tc("saveRoles")}
          </button>
        </>
      }
    >
      <Show when={draft()} fallback={<SettingsEmpty message={tc("loading")} />}>
        <For each={ROLE_KEYS}>
          {(role) => {
            const row = () => table().find((r) => r.role === role);
            const active = () => draft()?.activeSteps.includes(role) ?? true;
            const member = () => draft()?.[role] ?? "";
            return (
              <div class={["settings-row council-role", { "council-role--off": !active() }]}>
                <div class="council-role__text">
                  <span class="council-role__step" aria-hidden="true">
                    {ROLE_KEYS.indexOf(role) + 1}
                  </span>
                  <div class="settings-row__text">
                    <span class="settings-row__title">{roleTitle(role)}</span>
                    <span class="settings-row__desc">{row()?.description ?? ""}</span>
                  </div>
                </div>
                <div class="council-role__controls">
                  {memberBadge(member())}
                  <MemberSelect role={role} value={member()} onChange={(id) => setMember(role, id)} />
                  <Switch
                    checked={active()}
                    ariaLabel={`${roleTitle(role)}: ${active() ? tc("roleActive") : tc("roleSkipped")}`}
                    size="sm"
                    onChange={(on) => toggle(role, on)}
                  />
                </div>
              </div>
            );
          }}
        </For>
      </Show>
    </SettingsSection>
  );
}

function AgentRow(props: { agent: AgentAvailability }) {
  const [pin, setPin] = createSignal(props.agent.modelPin ?? "");
  createEffect(
    () => props.agent.modelPin,
    (v) => {
      setPin(v ?? "");
    },
  );
  return (
    <div class="settings-row council-agent">
      <div class="settings-row__text">
        <span class="settings-row__title">
          {props.agent.name}
          <span class="council-agent__provider"> · {props.agent.provider}</span>
        </span>
        <span class="settings-row__desc">
          {props.agent.installed
            ? props.agent.version
              ? `${tc("version")}: ${props.agent.version}`
              : tc("installed")
            : tc("missing")}
        </span>
      </div>
      <div class="settings-row__control council-agent__controls">
        {props.agent.installed ? <Chip kind="ok" label={tc("installed")} /> : <Chip kind="muted" label={tc("missing")} />}
        <input
          class="settings-input council-pin"
          type="text"
          aria-label={`${props.agent.name} ${tc("modelPin")}`}
          placeholder={tc("modelPinPlaceholder")}
          value={pin()}
          disabled={!props.agent.installed}
          onInput={(e) => setPin(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              void S.savePin(props.agent.id, pin());
            }
          }}
        />
        <button
          class="btn btn--sm"
          type="button"
          disabled={!props.agent.installed || pin() === (props.agent.modelPin ?? "")}
          onClick={() => void S.savePin(props.agent.id, pin())}
        >
          {tc("pinSave")}
        </button>
      </div>
    </div>
  );
}

function AgentsSection() {
  return (
    <SettingsDisclosure
      title={tc("agents")}
      description={tc("agentsDesc")}
      onToggle={(e) => {
        if ((e.currentTarget as HTMLDetailsElement).open && !S.agents()) {
          void S.loadAgents();
        }
      }}
    >
      <Show when={S.agents()} fallback={<SettingsEmpty message={tc("detecting")} />}>
        <For each={S.agents() ?? []} keyed={(a) => a.id}>
          {(a) => <AgentRow agent={a()} />}
        </For>
      </Show>
      <div class="settings-row settings-row--actions">
        <div class="settings-row__control">
          <button class="btn btn--sm" type="button" disabled={S.agentsLoading()} onClick={() => void S.loadAgents()}>
            <Icon name="refresh" />
            {tc("refresh")}
          </button>
        </div>
      </div>
    </SettingsDisclosure>
  );
}

function Composer() {
  const running = () => S.activeRunId() !== null;
  const followUp = () => S.rounds().length > 0;
  const blocked = () => !S.projectPath().trim() || !S.prompt().trim() || running();
  const submit = () => {
    if (!blocked()) {
      void S.discuss(uiLang());
    }
  };
  return (
    <SettingsSection title={tc("task")}>
      <div class="council-composer">
        <textarea
          class="council-composer__input"
          aria-label={tc("task")}
          rows={4}
          placeholder={followUp() ? tc("taskPlaceholderFollowUp") : tc("taskPlaceholder")}
          value={S.prompt()}
          disabled={running()}
          onInput={(e) => S.setPrompt(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
              e.preventDefault();
              submit();
            }
          }}
        />
        <div class="council-composer__bar">
          <span class="council-composer__hint">
            <Show when={!S.projectPath().trim()} fallback={<code>{S.projectPath()}</code>}>
              {tc("needProject")}
            </Show>
          </span>
          <div class="council-composer__actions">
            <Show when={followUp() && !running()}>
              <button class="btn btn--sm" type="button" onClick={() => S.newSession()}>
                <Icon name="plus" />
                {tc("newSession")}
              </button>
            </Show>
            <Show
              when={running()}
              fallback={
                <button class="btn primary" type="button" disabled={blocked()} onClick={submit}>
                  <Icon name="send" />
                  {followUp() ? tc("followUp") : tc("convene")}
                </button>
              }
            >
              <button class="btn danger" type="button" onClick={() => void S.abortRun()}>
                <Icon name="square" />
                {tc("stop")}
              </button>
            </Show>
          </div>
        </div>
      </div>
    </SettingsSection>
  );
}

function RoundView(props: { round: S.Round; index: number; total: number }) {
  return (
    <section class="council-round" aria-label={tc("roundHeading", { n: props.index + 1 })}>
      <header class="council-round__head">
        <span class="council-round__badge">{tc("turn", { n: props.index + 1 })}</span>
        <Show when={props.round.prompt}>
          <p class="council-round__prompt">{props.round.prompt}</p>
        </Show>
      </header>
      <Show when={props.round.run.stages.length === 0 && !props.round.run.finished}>
        <Working label={props.round.run.message || tc("running")} />
      </Show>
      <div class="council-stages">
        <For each={props.round.run.stages} keyed={(s) => s.stage}>
          {(stage) => <StageCard stage={stage()} collapsedDefault={props.index < props.total - 1} />}
        </For>
      </div>
      <SummaryCard run={props.round.run} />
      <For each={props.round.run.log.filter((l) => l.level === "error").slice(-2)}>
        {(l) => (
          <InlineAlert tone="danger" compact>
            {l.text}
          </InlineAlert>
        )}
      </For>
    </section>
  );
}

function PlanBar() {
  const last = () => S.rounds()[S.rounds().length - 1];
  const running = () => S.activeRunId() !== null;
  const ready = () => Boolean(last()?.run.plan) && Boolean(last()?.run.finished);
  return (
    <Show when={ready() || S.exec()}>
      <SettingsSection title={tc("plan")}>
        <Show when={!S.exec()}>
          <div class="council-plan">
            <p class="council-plan__text">{tc("planReady")}</p>
            <button class="btn primary" type="button" disabled={running()} onClick={() => void S.executePlan(uiLang())}>
              <Icon name="play" />
              {tc("execute")}
            </button>
          </div>
        </Show>
        <Show when={S.exec()}>{(run) => <ExecutionView run={run()} />}</Show>
        <Show when={S.exec()?.finished && !running()}>
          <div class="council-plan council-plan--again">
            <button class="btn btn--sm" type="button" onClick={() => void S.executePlan(uiLang())}>
              <Icon name="refresh" />
              {tc("execute")}
            </button>
          </div>
        </Show>
      </SettingsSection>
    </Show>
  );
}

function HistorySection() {
  const [openFile, setOpenFile] = createSignal<string | null>(null);
  const [text, setText] = createSignal("");
  const toggle = async (file: string) => {
    if (openFile() === file) {
      setOpenFile(null);
      return;
    }
    const h = await S.openHistory(file);
    if (h) {
      setText(h.markdown);
      setOpenFile(file);
    }
  };
  const fmt = (ts: string) => ts.replace("_", " ").replace(/-(\d\d)-(\d\d)$/u, ":$1:$2").replace(/-(\d\d)(?=:)/u, ":$1");
  return (
    <SettingsDisclosure title={tc("history")} description={tc("historyDesc")}>
      <Show when={S.history().length > 0} fallback={<SettingsEmpty message={tc("historyEmpty")} />}>
        <For each={S.history()} keyed={(h) => h.fileName}>
          {(h) => (
            <div class="council-history">
              <div class="settings-row">
                <div class="settings-row__text">
                  <span class="settings-row__title">{h().project}</span>
                  <span class="settings-row__desc">{fmt(h().timestamp)}</span>
                </div>
                <div class="settings-row__control">
                  <button class="btn btn--sm" type="button" onClick={() => void S.resumeHistory(h().fileName, uiLang())}>
                    {tc("loadHistory")}
                  </button>
                  <button
                    class="btn btn--sm"
                    type="button"
                    aria-expanded={openFile() === h().fileName ? "true" : "false"}
                    onClick={() => void toggle(h().fileName)}
                  >
                    {openFile() === h().fileName ? tc("close") : tc("open")}
                  </button>
                </div>
              </div>
              <Show when={openFile() === h().fileName}>
                <div class="council-history__body">
                  <button class="btn btn--sm btn--ghost" type="button" onClick={() => void copyToClipboard(text())}>
                    <Icon name="copy" />
                    {tc("copy")}
                  </button>
                  <MarkdownHtml class="chat-text council-md" markdown={text()} />
                </div>
              </Show>
            </div>
          )}
        </For>
      </Show>
    </SettingsDisclosure>
  );
}

// ------------------------------------------------------------------------ page

export function CouncilPage() {
  const app = useApplication();
  const gateway = projectGateway(app.gateway);
  const connected = () => gateway.read().snapshot.phase === "connected" && Boolean(gateway.read().snapshot.client);
  const supported = () => {
    gateway.read();
    return S.isSupported(app);
  };
  S.attach(app);
  createEffect(
    () => `${connected()}:${supported()}`,
    () => {
      if (connected() && supported()) {
        void S.bootstrap(app, uiLang());
      }
    },
  );
  return (
    <div class="council-page">
      <HubPageHeader active="council" wide subtitle={tc("intro")} />
      <SettingsWorkspace>
        <SettingsPage wide>
          <div class="council">
            <Show
              when={connected() && supported()}
              fallback={<SettingsEmpty message={connected() ? tc("unavailable") : tc("loading")} />}
            >
              <Show when={S.error()}>
                {(err) => (
                  <InlineAlert tone="danger" role="alert" onDismiss={() => S.setError(null)}>
                    {err()}
                  </InlineAlert>
                )}
              </Show>
              <ProjectSection />
              <RolesSection />
              <AgentsSection />
              <Composer />
              <For each={S.rounds()} keyed={(r) => r.runId}>
                {(round) => (
                  <RoundView
                    round={round()}
                    index={S.rounds().findIndex((r) => r.runId === round().runId)}
                    total={S.rounds().length}
                  />
                )}
              </For>
              <PlanBar />
              <HistorySection />
            </Show>
          </div>
        </SettingsPage>
      </SettingsWorkspace>
    </div>
  );
}
