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
import { classifyError } from "./errors.ts";
import {
  formatHistoryTimestamp,
  memberDisplayName,
  memberIssue,
  parseAgentWriteDetail,
  roleKeyFromTitle,
  sameFolder,
  stripVendorPrefix,
  synthesisExists,
  versionIsError,
} from "./logic.ts";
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
/** A saved role (key, or a title in either language) in the language of the UI. */
const rowRole = (role: string) => {
  const key = roleKeyFromTitle(role);
  return key ? roleTitle(key) : role;
};
/** Friendly member name (picker label for models, no vendor prefix); ids stay untouched everywhere else. */
const dn = (agentId: string, name: string) => memberDisplayName(S.members(), agentId, name);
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
    case "denied":
      return <Chip kind="warn" label={tc("denied")} />;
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

/** A member that did not answer: one short line (the raw text, stack traces included, is folded away). */
function FailureNote(props: { response: AgentResponse }) {
  const raw = () => (props.response.error || (!props.response.success ? props.response.content : "") || "").trim();
  const info = () => classifyError(raw());
  const text = () => {
    // The server words this in its own run language: a refused write permission is worded here, in the UI language.
    if (props.response.status === "denied") {
      return tc("errDenied");
    }
    const i = info();
    switch (i.kind) {
      case "notFound":
        return tc("errNotFound");
      case "auth":
        return tc("errAuth");
      case "timeout":
        return tc("errTimeout");
      case "cancelled":
        return tc("errCancelled");
      default:
        return i.short || (raw() ? tc("errUnknown") : tc("noOutput"));
    }
  };
  const showRaw = () => raw() !== "" && raw() !== text();
  return (
    <div
      class={["council-fail", { "council-fail--limited": props.response.isLimited }]}
      role="note"
    >
      <span>{text()}</span>
      <Show when={showRaw() && (info().kind !== "other" || raw().length > text().length)}>
        <details class="council-fail__more">
          <summary>{tc("techDetails")}</summary>
          <pre class="council-pre">{raw().slice(0, 1500)}</pre>
        </details>
      </Show>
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
          fallback={<FailureNote response={r()} />}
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
      aria-label={`${props.stage.roleTitle} · ${dn(props.stage.agentId, props.stage.agentName)}`}
    >
      <header class="council-card__head">
        <span class="council-card__icon" aria-hidden="true">
          <Icon name={ROLE_ICON[props.stage.role] ?? "bot"} />
        </span>
        <div class="council-card__title">
          <span class="council-card__role">{ROLE_KEYS.includes(props.stage.role as RoleKey) ? roleTitle(props.stage.role) : props.stage.roleTitle || props.stage.role}</span>
          <span class="council-card__agent">
            {dn(props.stage.agentId, props.stage.agentName)}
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
  // a stopped stage is "stopped", not "failed": the server counts it with the failures
  const rows = () =>
    (props.run.summary?.rows ?? []).map((row) => {
      const stage = props.run.stages.find((s) => s.agentId === row.agentId && (s.role === row.role || s.roleTitle === row.role));
      const status: StageView["status"] =
        stage?.status === "cancelled" || row.status === "cancelled" ? "cancelled" : row.isLimited ? "limited" : row.success ? "done" : "failed";
      return { row, status };
    });
  const counts = () => {
    const rs = rows();
    return {
      ok: rs.filter((r) => r.status === "done").length,
      bad: rs.filter((r) => r.status === "failed").length,
      lim: rs.filter((r) => r.status === "limited").length,
      stopped: rs.filter((r) => r.status === "cancelled").length,
    };
  };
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
              <For each={rows()} keyed={(x) => `${x.row.agentId}:${x.row.role}`}>
                {(x) => (
                  <tr>
                    <td>{dn(x().row.agentId, x().row.name)}</td>
                    <td class="council-table__muted">{rowRole(x().row.role)}</td>
                    <td>{stageChip(x().status)}</td>
                    <td class="council-table__num">{secs(x().row.seconds)}</td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
          <p class="council-summary__total">
            {tc("totalTimeBase", { n: Math.round(s().totalSeconds), ok: counts().ok, bad: counts().bad })}
            {counts().lim > 0 ? tc("limitedPart", { n: counts().lim }) : ""}
            {counts().stopped > 0 ? ` · ${tc("stoppedSummary", { n: counts().stopped })}` : ""}
          </p>
        </section>
      )}
    </Show>
  );
}

function approvalText(a: PendingApproval): { title: string; lead: string; detail: string } {
  const title = tc(`act_${a.action}` as CouncilStringKey);
  if (a.action === "agent_write") {
    const w = parseAgentWriteDetail(a.detail);
    if (w) {
      return { title, lead: tc("approvalWrite", { name: memberDisplayName(S.members(), w.id, w.name) }), detail: w.folder };
    }
  }
  return { title, lead: "", detail: a.detail };
}

function StopButton(props: { compact?: boolean }) {
  return (
    <button
      class={["btn danger", { "btn--sm": props.compact }]}
      type="button"
      disabled={S.stopping() !== null && S.stopping() === S.activeRunId()}
      onClick={() => void S.abortRun()}
    >
      <Icon name="square" />
      {tc("stop")}
    </button>
  );
}

function ApprovalNotice(props: { approvals: PendingApproval[] }) {
  return (
    <Show when={props.approvals.length > 0}>
      <InlineAlert tone="warning" role="status" title={tc("awaitingApproval")}>
        <For each={props.approvals} keyed={(a) => a.id}>
          {(a) => {
            const text = () => approvalText(a());
            return (
              <div class="council-approval">
                <strong>{text().title}</strong>
                <Show when={text().lead}>
                  <span class="council-approval__lead">{text().lead}</span>
                </Show>
                <code class="council-approval__detail">{text().detail}</code>
                <div class="council-approval__actions">
                  <button class="btn btn--sm primary" type="button" onClick={() => void S.resolveApproval(a().id, "allow-once")}>
                    {tc("approveAction")}
                  </button>
                  <button class="btn btn--sm" type="button" onClick={() => void S.resolveApproval(a().id, "deny")}>
                    {tc("denyAction")}
                  </button>
                  <StopButton compact />
                </div>
              </div>
            );
          }}
        </For>
        <div class="council-approval__hint">{tc("approvalSafe")}</div>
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
    case "skipped": {
      const attempts = run.phases.find((p) => p.phase === phase)?.attempts ?? [];
      const unavailable = phase === 2 && attempts[attempts.length - 1]?.review?.unavailable;
      return <Chip kind={unavailable ? "warn" : "muted"} label={unavailable ? tc("reviewerUnavailable") : tc("skipped")} />;
    }
    case "denied":
      return <Chip kind="warn" label={tc("denied")} />;
    case "cancelled":
      return <Chip kind="muted" label={tc("cancelled")} />;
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
          <span class="council-attempt__agent">{dn(a().agentId, a().agentName)}</span>
        </Show>
      </div>
      <For each={a().swaps}>
        {(swap) => (
          <div class="council-swap" role="note">
            <Icon name="users" />
            <span>{tc("coderSwapped", { from: memberDisplayName(S.members(), "", swap.from), to: memberDisplayName(S.members(), "", swap.to) })}</span>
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
              <span>{dn(out.agentId, out.name)}</span>
              <span class="council-time">{secs(out.executionTimeSecs)}</span>
              {out.success ? (
                <Chip kind="ok" label={tc("done")} />
              ) : out.status === "denied" ? (
                <Chip kind="warn" label={tc("denied")} />
              ) : out.status === "cancelled" ? (
                <Chip kind="muted" label={tc("cancelled")} />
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
          <div class={["council-verdict", r().approved && !r().unavailable ? "council-verdict--ok" : "council-verdict--no"]}>
            <div class="council-verdict__head">
              <Icon name={r().approved && !r().unavailable ? "badgeCheck" : "circleAlert"} />
              <strong>
                <Show when={r().unavailable} fallback={<>{tc("reviewVerdict")}: {r().approved ? tc("approved") : tc("changesRequested")}</>}>
                  {tc("reviewerUnavailable")}
                </Show>
              </strong>
              <Show when={r().reviewerName}>
                <span class="council-attempt__agent">{tc("reviewedBy", { name: memberDisplayName(S.members(), "", r().reviewerName) })}</span>
              </Show>
            </div>
            <Show when={r().unavailable}>
              <p class="council-approval__hint">{tc("reviewerUnavailableText")}</p>
            </Show>
            <Show when={r().feedback && !r().unavailable}>
              <MarkdownHtml class="chat-text council-md" markdown={r().feedback} />
            </Show>
          </div>
        )}
      </Show>
      <Show when={a().result}>
        {(res) => (
          <div class="council-result">
            <Show when={res().notAvailable}>
              <p class="council-approval__hint">{tc("notAvailable")}</p>
            </Show>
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
      <Show when={!props.run.finished && props.run.approvals.length === 0}>
        <div class="council-plan council-plan--again">
          <StopButton compact />
        </div>
      </Show>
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
        {(f) => {
          const stateWord = (phase: number) => {
            const st = phaseState(props.run, phase);
            return st === "passed" ? tc("stPassed") : st === "failed" ? tc("stFailed") : st === "cancelled" ? tc("stStopped") : tc("stNotRun");
          };
          // the verdict comes from what really happened, not from the success text of the run
          const anyFailed = () => PHASES.some((p) => phaseState(props.run, p) === "failed");
          const outcomeStatus = () => {
            const o = props.run.outcome as { status?: unknown; outcome?: { status?: unknown } } | undefined;
            return String(o?.status ?? o?.outcome?.status ?? "");
          };
          const ok = () =>
            f().success &&
            !f().cancelled &&
            !anyFailed() &&
            (!f().status || f().status === "completed") &&
            (!outcomeStatus() || outcomeStatus() === "completed");
          return (
            <InlineAlert tone={ok() ? "success" : "warning"} role="status">
              <strong>{ok() ? tc("finishedOk") : f().cancelled ? tc("cancelled") : tc("finishedFail")}</strong>
              <Show when={f().message && (ok() || Boolean(f().status))}>
                <span> {f().message}</span>
              </Show>
              <Show when={!ok()}>
                <div class="council-approval__hint">
                  {tc("outcomeLine", { tests: stateWord(3), build: stateWord(4), deploy: stateWord(5) })}
                </div>
              </Show>
            </InlineAlert>
          );
        }}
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
                if (e.key === "Enter" && !e.isComposing) {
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
          <select
            class="settings-select council-select"
            aria-label={tc("pickProject")}
            disabled={S.activeRunId() !== null}
            title={S.activeRunId() !== null ? tc("projectBusy") : undefined}
            onChange={(e) => onPick(e.currentTarget.value)}
          >
            <option value="" selected={!S.projectPath()}>
              {projects().length === 0 && registered().length === 0
                ? S.scanning() || !S.loaded()
                  ? tc("scanning")
                  : tc("noProjects")
                : tc("pickProject")}
            </option>
            <Show when={projects().length > 0}>
              <optgroup label={tc("scanned")}>
                <For each={projects()} keyed={(p) => p.path}>
                  {(p) => (
                    <option value={p().path} selected={sameFolder(p().path, S.projectPath())}>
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
                    <option value={p().path} selected={sameFolder(p().path, S.projectPath())}>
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
            disabled={S.activeRunId() !== null}
            title={S.activeRunId() !== null ? tc("projectBusy") : undefined}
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
  // a member that cannot run here stays visible when it is the current value, but cannot be picked
  const blocked = (id: string) => memberIssue(m(), S.brokenAgentIds(), id) !== null && props.value !== id;
  return (
    <select class="settings-select council-select" aria-label={roleTitle(props.role)} onChange={(e) => props.onChange(e.currentTarget.value)}>
      <Show when={!known()}>
        <option value={props.value} selected>
          {stripVendorPrefix(props.value)}
        </option>
      </Show>
      <optgroup label={tc("memberCli")}>
        <For each={m()?.cli ?? []} keyed={(c) => c.id}>
          {(c) => {
            const issue = () => memberIssue(m(), S.brokenAgentIds(), c().id);
            return (
              <option
                value={c().id}
                selected={props.value === c().id}
                disabled={blocked(c().id)}
                title={blocked(c().id) ? tc("unusableOption") : undefined}
              >
                {c().name}
                {issue() === "notInstalled" ? ` (${tc("notInstalled")})` : issue() === "broken" ? ` (${tc("notWorking")})` : ""}
              </option>
            );
          }}
        </For>
      </optgroup>
      <Show when={(m()?.models.length ?? 0) > 0}>
        <optgroup label={tc("memberModels")}>
          <For each={m()?.models ?? []} keyed={(x) => x.id}>
            {(x) => (
              <option
                value={x().id}
                selected={props.value === x().id}
                disabled={blocked(x().id)}
                title={blocked(x().id) ? tc("unusableOption") : undefined}
              >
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
  switch (memberIssue(S.members(), S.brokenAgentIds(), id)) {
    case "notInstalled":
      return <Chip kind="warn" label={tc("notInstalled")} />;
    case "broken":
      return <Chip kind="danger" label={tc("notWorking")} />;
    case "noKey":
      return <Chip kind="warn" label={tc("unavailableModel")} />;
    default:
      return S.members()?.cli.some((c) => c.id === id) ? <Chip kind="ok" label={tc("installed")} /> : null;
  }
}

function memberLabel(id: string): string {
  const cli = S.members()?.cli.find((c) => c.id === id);
  return cli ? cli.name : memberDisplayName(S.members(), id, id);
}

/** Active roles whose member cannot run here (the Convene button waits until they are changed). */
function blockedRoles(): RoleKey[] {
  const d = S.rolesDraft();
  if (!d) {
    return [];
  }
  return ROLE_KEYS.filter((r) => d.activeSteps.includes(r) && memberIssue(S.members(), S.brokenAgentIds(), d[r]) !== null);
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
      S.setRoleSwaps(S.roleSwaps().filter((x) => x.role !== role));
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
          <button class="btn btn--sm" type="button" disabled={!dirty()} onClick={() => {
              const base = S.roles()?.roles;
              if (base) {
                S.applyRoleDraft(base);
              }
            }}>
            {tc("resetRoles")}
          </button>
          <button class="btn btn--sm primary" type="button" disabled={!dirty() || S.savingRoles()} onClick={() => void S.saveRoles(uiLang())}>
            {tc("saveRoles")}
          </button>
        </>
      }
    >
      <Show when={draft()} fallback={<SettingsEmpty message={S.loaded() ? tc("rolesLoadFailed") : tc("loading")} />}>
        <For each={S.roleSwaps()}>
          {(sw) => (
            <p class="council-note" role="status">
              {tc("roleSwapped", {
                role: roleTitle(sw.role),
                from: memberLabel(sw.from),
                to: memberLabel(sw.to),
              })}
            </p>
          )}
        </For>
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
                  <span class="council-role__state">{active() ? tc("roleActive") : tc("roleSkipped")}</span>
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
  const broken = () => props.agent.installed && versionIsError(props.agent.version);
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
          {!props.agent.installed
            ? tc("missing")
            : broken()
              ? tc("versionUnreadable")
              : props.agent.version
                ? `${tc("version")}: ${props.agent.version}`
                : tc("installed")}
        </span>
      </div>
      <div class="settings-row__control council-agent__controls">
        {broken() ? (
          <Chip kind="danger" label={tc("failed")} />
        ) : props.agent.installed ? (
          <Chip kind="ok" label={tc("installed")} />
        ) : (
          <Chip kind="muted" label={tc("missing")} />
        )}
        <input
          class="settings-input council-pin"
          type="text"
          aria-label={`${props.agent.name} ${tc("modelPin")}`}
          placeholder={tc("modelPinPlaceholder")}
          value={pin()}
          disabled={!props.agent.installed || broken()}
          onInput={(e) => setPin(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.isComposing && pin() !== (props.agent.modelPin ?? "")) {
              void S.savePin(props.agent.id, pin());
            }
          }}
        />
        <button
          class="btn btn--sm"
          type="button"
          disabled={!props.agent.installed || broken() || pin() === (props.agent.modelPin ?? "")}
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
  const blocked = () => !S.projectPath().trim() || !S.prompt().trim() || running() || blockedRoles().length > 0;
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
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && !e.isComposing) {
              e.preventDefault();
              submit();
            }
          }}
        />
        <div class="council-composer__bar">
          <span class="council-composer__hint">
            <Show when={blockedRoles().length > 0}>
              <span class="council-composer__warn">
                {tc("roleBlocked", { roles: blockedRoles().map((r) => roleTitle(r)).join(", ") })}
              </span>
            </Show>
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
              <StopButton />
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
  const done = () => Boolean(last()?.run.finished);
  const hasSynthesis = () => {
    const r = last()?.run;
    // newer servers say whether the plan can run; older ones are judged by the last stage
    const ready = r?.planReady ?? synthesisExists(r?.stages ?? []);
    return ready && Boolean(r?.plan);
  };
  const cancelled = () => Boolean(last()?.run.finished?.cancelled) || last()?.run.stages.some((s) => s.status === "cancelled") === true;
  const showBar = () => Boolean(S.exec()) || (done() && (last()?.run.stages.length ?? 0) > 0);
  return (
    <Show when={showBar()}>
      <SettingsSection title={tc("plan")}>
        <Show when={!S.exec()}>
          <div class="council-plan">
            <p class="council-plan__text">
              {hasSynthesis()
                ? tc("planReady")
                : cancelled()
                  ? tc("planStopped")
                  : last()?.run.planMessage || tc("planNoSynthesis")}
            </p>
            <button class="btn primary" type="button" disabled={running() || !hasSynthesis()} onClick={() => void S.executePlan(uiLang())}>
              <Icon name="play" />
              {tc("execute")}
            </button>
          </div>
        </Show>
        <Show when={S.exec()}>{(run) => <ExecutionView run={run()} />}</Show>
        <Show when={S.exec()?.finished && !running()}>
          <div class="council-plan council-plan--again">
            <button class="btn btn--sm" type="button" disabled={!last()?.run.plan} onClick={() => void S.executePlan(uiLang())}>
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
  let wanted: string | null = null;
  const toggle = async (file: string) => {
    if (openFile() === file) {
      wanted = null;
      setOpenFile(null);
      return;
    }
    wanted = file;
    const h = await S.openHistory(file);
    // only the report clicked last opens (a slower, earlier answer must not show under another session)
    if (h && wanted === file) {
      setText(h.markdown);
      setOpenFile(file);
    }
  };
  const when = (ts: string) => formatHistoryTimestamp(ts, getLocale() === "tr" ? "tr-TR" : "en-US");
  const title = (h: { fileName: string; title?: string }) => h.title || S.historyTitles()[h.fileName] || "";
  return (
    <SettingsDisclosure
      title={tc("history")}
      description={tc("historyDesc")}
      onToggle={(e) => {
        if ((e.currentTarget as HTMLDetailsElement).open) {
          void S.loadHistoryTitles(S.history());
        }
      }}
    >
      <Show when={S.history().length > 0} fallback={<SettingsEmpty message={S.loaded() ? tc("historyEmpty") : tc("loading")} />}>
        <For each={S.history()} keyed={(h) => h.fileName}>
          {(h) => (
            <div class="council-history">
              <div class="settings-row">
                <div class="settings-row__text">
                  <span class="settings-row__title">{title(h()) || tc("historyUntitled")}</span>
                  <span class="settings-row__desc">
                    {h().project} · {when(h().timestamp)}
                  </span>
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
                    {openFile() === h().fileName ? tc("hideReport") : tc("showReport")}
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
  // after a new question or a loaded session the result is below the composer: bring it into view
  createEffect(
    () => S.scrollTick(),
    (tick) => {
      if (tick > 0) {
        requestAnimationFrame(() => {
          const rounds = document.querySelectorAll(".council-round");
          rounds[rounds.length - 1]?.scrollIntoView({ block: "start", behavior: "smooth" });
        });
      }
    },
  );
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
                  <InlineAlert
                    tone="danger"
                    role="alert"
                    onDismiss={() => S.setError(null)}
                    action={
                      // the first load left something out (members, roles or projects): offer to load again
                      S.loaded() && (!S.members() || !S.rolesDraft() || !S.scan()) ? (
                        <button
                          class="btn btn--sm"
                          type="button"
                          aria-label={`${tc("retry")}: ${tc("loadFailed")}`}
                          onClick={() => void S.bootstrap(app, uiLang())}
                        >
                          <Icon name="refresh" />
                          {tc("retry")}
                        </button>
                      ) : undefined
                    }
                  >
                    {err()}
                  </InlineAlert>
                )}
              </Show>
              <Show when={S.startProblem()}>
                {(p) => (
                  <InlineAlert tone="warning" role="alert" onDismiss={() => S.setStartProblem(null)}>
                    <span>{p().text}</span>
                    <div class="council-approval__actions">
                      <Show when={p().kind === "busy"}>
                        <button class="btn btn--sm" type="button" onClick={() => void S.stopBusyRun()}>
                          {tc("stopIt")}
                        </button>
                        <button class="btn btn--sm primary" type="button" onClick={() => void S.retryWithTakeover(uiLang())}>
                          {tc("replaceIt")}
                        </button>
                      </Show>
                      <Show when={p().kind === "roles" && p().suggested}>
                        <button class="btn btn--sm primary" type="button" onClick={() => S.useSuggestedRoles()}>
                          {tc("useSuggested")}
                        </button>
                      </Show>
                    </div>
                  </InlineAlert>
                )}
              </Show>
              <Show when={S.notice()}>
                {(msg) => (
                  <InlineAlert tone="info" role="status" onDismiss={() => S.setNotice(null)}>
                    {msg()}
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
