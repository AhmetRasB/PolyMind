// POLYMIND: Settings > Local models. Hardware, runtimes (Ollama / LM Studio), recommendations that fit this machine,
// downloads with progress, installed models, a custom OpenAI-compatible server, and the opt-in "uncensored" category.
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { CapacityMeter } from "../../components/solid/capacity-meter.tsx";
import { HubTabs } from "../../components/solid/hub-tabs.tsx";
import { Icon } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { SettingsSelect } from "../../components/solid/settings-select.tsx";
import {
  RetryAction,
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsPageHeader,
  SettingsRow,
  SettingsSecretInput,
  SettingsSection,
  SettingsStatus,
  SettingsToggleRow,
  SettingsUnavailable,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { EXTERNAL_LINK_TARGET, buildExternalLinkRel } from "../../lib/external-link.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { registerRouteSubtitlesEnglish } from "../../i18n/locales/en-route-subtitles.ts";
import { registerEnglishCatalog, t } from "../../lib/reactive/i18n.ts";
import { gatewayRevision } from "../shell/gateway-revision.ts";
import {
  advertised,
  bindApp,
  cancelJob,
  data,
  deleteModel,
  dismissJob,
  fail,
  formatBytes,
  formatCtx,
  formatEta,
  gb,
  installed,
  installRuntime,
  jobs,
  load,
  loadError,
  loading,
  METHOD,
  notice,
  pullModel,
  runtimes,
  saveCustomEndpoint,
  say,
  setNotice,
  setShowUncensored,
  startRuntime,
  tuneModel,
  type InstalledModel,
  type JobView,
  type RecModel,
  type RuntimeId,
  type RuntimeView,
  type UseCaseId,
} from "./store.ts";
import { downloadBlock, installReasonKey, mergeTiers, phaseKey } from "./logic.ts";
import { localError, tl, type LocalStringKey } from "./strings.ts";
import "./local.css";

const PANEL_ID = "pm-local-panel";
const USE_CASE_LABEL: Record<UseCaseId, LocalStringKey> = {
  chat: "ucChat",
  coding: "ucCoding",
  vision: "ucVision",
  embedding: "ucEmbedding",
  small: "ucSmall",
  uncensored: "ucUncensored",
};

function ExternalLink(props: { href: string; class?: string; children: string }) {
  return (
    <a class={props.class} href={props.href} target={EXTERNAL_LINK_TARGET} rel={buildExternalLinkRel()}>
      {props.children}
    </a>
  );
}

export function LocalModelsPage() {
  registerEnglishCatalog(registerRouteSubtitlesEnglish);
  const app = useApplication();
  bindApp(app);
  // The snapshot is a plain value: read the revision so this re-evaluates when the connection changes.
  const connected = () => (gatewayRevision(), app.gateway.snapshot.phase === "connected");
  // Load when the gateway `hello` lands (a deep link / reload renders before it arrives) and again after a reconnect,
  // which also clears downloads whose final event was lost. The memo stops reloads on every other snapshot change:
  // an effect's apply runs each time its compute runs, even for an equal value.
  const ready = createMemo(() => advertised(METHOD.recommend) && connected());
  createEffect(ready, (ok) => {
    if (ok) {
      void load();
    }
  });
  return (
    <div class="pm-local-page">
      <SettingsPageHeader title={t("tabs.localModels")} subtitle={t("subtitles.localModels")} />
      <SettingsWorkspace>
        <Show when={advertised(METHOD.recommend)} fallback={<SettingsUnavailable message={tl("unavailable")} />}>
          <div class="pm-local-stack">
            <p class="pm-local-hint">{tl("intro")}</p>
            <Show when={notice()}>
              {(n) => (
                <InlineAlert tone={n().tone} onDismiss={() => setNotice(null)} dismissLabel={tl("close")}>
                  {n().text}
                </InlineAlert>
              )}
            </Show>
            <Show when={loadError()}>
              {(e) => (
                <InlineAlert tone="danger" action={<RetryAction onRetry={() => void load()} label={tl("retry")} />}>
                  {e()}
                </InlineAlert>
              )}
            </Show>
            <Show
              when={data() !== null && runtimes() !== null}
              fallback={
                <Show when={!loadError() && connected()} fallback={<SettingsEmpty message={tl("loading")} />}>
                  <SettingsLoadingSkeleton rows={5} />
                </Show>
              }
            >
              <HardwareSection />
              <RuntimesSection />
              <Show when={jobs().length > 0}>
                <JobsSection />
              </Show>
              <RecommendSection />
              <InstalledSection />
              <CustomSection />
              <AdvancedSection />
            </Show>
          </div>
        </Show>
      </SettingsWorkspace>
    </div>
  );
}

// ------------------------------------------------------------------ hardware

function HardwareSection() {
  const d = () => data();
  const hw = () => d()?.hardware;
  const ramUsedPct = () => {
    const r = hw()?.ram;
    return r && r.totalMb > 0 ? Math.round(((r.totalMb - r.freeMb) / r.totalMb) * 100) : 0;
  };
  const budgetText = () => {
    const b = d()?.budget;
    if (!b) {
      return "";
    }
    if (d()?.class === "cpu") {
      return tl("budgetCpu", { c: gb(b.cpuMb) });
    }
    return tl(b.unified ? "budgetUnified" : "budgetGpu", { g: gb(b.gpuMb), c: gb(b.cpuMb) });
  };
  const classLabel = () => (d()?.class === "gpu" ? tl("classGpu") : d()?.class === "unified" ? tl("classUnified") : tl("classCpu"));
  return (
    <SettingsSection
      title={tl("hwTitle")}
      description={tl("hwDesc")}
      actions={
        <button type="button" class="btn btn--sm" disabled={loading()} onClick={() => void load(false, true)}>
          {tl("refresh")}
        </button>
      }
    >
      <Show when={hw()}>
        {(h) => (
          <>
            <SettingsRow
              title={tl("hwCpu")}
              description={tl("hwCores", { p: h().cpu.physicalCores, l: h().cpu.logicalCores })}
              control={<span class="pm-local-value">{h().cpu.brand || h().cpu.arch}</span>}
            />
            <SettingsRow
              title={tl("hwRam")}
              control={
                <span class="pm-local-meter">
                  <span class="pm-local-value">{tl("hwRamValue", { total: gb(h().ram.totalMb), free: gb(h().ram.freeMb) })}</span>
                  <CapacityMeter mode="continuous" percent={ramUsedPct()} tone={ramUsedPct() > 85 ? "warn" : "accent"} label={`${ramUsedPct()}%`} />
                </span>
              }
            />
            <Show when={h().gpus.length > 0} fallback={<SettingsRow title={tl("hwGpu")} description={tl("hwNoGpu")} />}>
              <For each={h().gpus} keyed={false}>
                {(g) => (
                  <SettingsRow
                    title={tl("hwGpu")}
                    description={g().vramMb > 0 ? (g().unified ? tl("hwUnified", { gb: gb(g().vramMb) }) : tl("hwVram", { gb: gb(g().vramMb) })) : tl("hwVramUnknown")}
                    control={<span class="pm-local-value">{g().name}</span>}
                  />
                )}
              </For>
            </Show>
            <SettingsRow
              title={tl("hwDisk")}
              control={<span class="pm-local-value">{tl("hwDiskValue", { free: Math.round(h().disk.freeGb), total: Math.round(h().disk.totalGb) })}</span>}
            />
            <SettingsRow title={tl("hwBudget")} description={budgetText()} control={<span class="pm-local-badge pm-local-badge--accent">{classLabel()}</span>} />
          </>
        )}
      </Show>
    </SettingsSection>
  );
}

// ------------------------------------------------------------------ runtimes

function RuntimesSection() {
  return (
    <SettingsSection title={tl("rtTitle")} description={tl("rtDesc")}>
      <div role="list">
        <For each={runtimes() ?? []} keyed={(r) => r.id}>
          {(r) => <RuntimeRow r={r()} />}
        </For>
      </div>
    </SettingsSection>
  );
}

function RuntimeRow(props: { r: RuntimeView }) {
  const [open, setOpen] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const installJob = createMemo(() => jobs().find((j) => j.kind === "install" && j.runtime === props.r.id && (j.status === "awaiting_approval" || j.status === "running")));
  const status = () =>
    props.r.running
      ? { kind: "ok" as const, label: tl("rtRunning") }
      : props.r.installed
        ? { kind: "warn" as const, label: tl("rtStopped") }
        : { kind: "muted" as const, label: tl("rtMissing") };
  const manualReason = () => {
    const key = installReasonKey(props.r.install.reason);
    return key ? tl(key) : (props.r.install.reason ?? tl("rtManual"));
  };
  const start = async () => {
    setBusy(true);
    try {
      await startRuntime(props.r.id);
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };
  const install = async () => {
    setBusy(true);
    try {
      await installRuntime(props.r.id);
      setOpen(false);
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="pm-local-item" role="listitem">
      <div class="settings-row">
        <div class="settings-row__text">
          <span class="settings-row__title pm-local-title">
            {props.r.name}
            <SettingsStatus kind={status().kind} label={status().label} />
          </span>
          <span class="settings-row__desc">{props.r.id === "ollama" ? tl("ollamaDesc") : tl("lmstudioDesc")}</span>
          <Show when={props.r.installed}>
            <span class="settings-row__desc pm-local-meta">
              <Show when={props.r.version}>{(v) => <span>{tl("rtVersion", { v: v() })}</span>}</Show>
              <Show when={props.r.running}>
                <span>{tl("rtModels", { n: props.r.modelCount })}</span>
              </Show>
              <span class="pm-local-mono">{props.r.baseUrl}</span>
            </span>
          </Show>
          <Show when={props.r.note}>
            <span class="settings-row__desc pm-local-meta--warn">{tl("rtLmsHint")}</span>
          </Show>
        </div>
        <div class="settings-row__control">
          <Show when={installJob()}>
            <span class="pm-local-hint pm-local-log">{installJob()?.status === "awaiting_approval" ? tl("rtWaiting") : installJob()?.message}</span>
          </Show>
          <Show when={props.r.installed && !props.r.running && props.r.canStart}>
            <button type="button" class="btn btn--sm primary" disabled={busy()} onClick={() => void start()}>
              {busy() ? tl("rtStarting") : tl("rtStart")}
            </button>
          </Show>
          <Show when={!props.r.installed && !installJob()}>
            <ExternalLink class="btn btn--sm btn--ghost" href={props.r.install.url}>
              {tl("rtOfficial")}
            </ExternalLink>
            <Show when={props.r.install.available}>
              <button type="button" class="btn btn--sm primary" aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(!open())}>
                {tl("rtInstall")}
              </button>
            </Show>
          </Show>
        </div>
      </div>
      <Show when={!props.r.installed && !props.r.install.available}>
        <div class="pm-local-panel">
          <p class="pm-local-hint">{manualReason()}</p>
        </div>
      </Show>
      <Show when={open() && props.r.install.command}>
        {(cmd) => (
          <div class="pm-local-panel" onKeyDown={(e) => { if (e.key === "Escape") { e.stopPropagation(); setOpen(false); } }}>
            <p class="pm-local-hint">{tl("rtCommand")}</p>
            <div class="pm-local-code">
              <code>{cmd()}</code>
            </div>
            <div class="pm-local-actions">
              <button type="button" class="btn primary" disabled={busy()} onClick={() => void install()}>
                {tl("rtRunCommand")}
              </button>
              <button type="button" class="btn btn--ghost" onClick={() => setOpen(false)}>
                {tl("close")}
              </button>
            </div>
          </div>
        )}
      </Show>
    </div>
  );
}

// ------------------------------------------------------------------ downloads

function jobTitle(j: JobView): string {
  if (j.kind === "install") {
    return tl("dlInstalling", { name: j.runtime === "ollama" ? "Ollama" : "LM Studio" });
  }
  return tl("dlPulling", { name: j.model ?? "" });
}

function JobsSection() {
  return (
    <SettingsSection title={tl("dlTitle")} count={jobs().length}>
      <div role="list">
        <For each={jobs()} keyed={(j) => j.id}>
          {(j) => <JobRow j={j()} />}
        </For>
      </div>
    </SettingsSection>
  );
}

function JobRow(props: { j: JobView }) {
  const active = () => props.j.status === "running" || props.j.status === "awaiting_approval";
  const stateLabel = () => {
    switch (props.j.status) {
      case "done":
        return { kind: "ok" as const, label: tl("dlDone") };
      case "error":
        return { kind: "danger" as const, label: tl("dlFailed") };
      case "cancelled":
        return { kind: "muted" as const, label: tl("dlCancelled") };
      case "denied":
        return { kind: "muted" as const, label: tl("dlDenied") };
      case "awaiting_approval":
        return { kind: "warn" as const, label: tl("dlAwaiting") };
      default:
        return null;
    }
  };
  const pct = () => Math.max(0, Math.min(100, props.j.percent ?? 0));
  const phaseText = () => {
    const key = phaseKey(props.j.phase);
    return key ? tl(key) : null;
  };
  const errorText = () => localError(props.j.error || props.j.message || "");
  return (
    <div class="pm-local-item" role="listitem">
      <div class="settings-row">
        <div class="settings-row__text">
          <span class="settings-row__title pm-local-title">
            {jobTitle(props.j)}
            <Show when={stateLabel()}>{(s) => <SettingsStatus kind={s().kind} label={s().label} />}</Show>
          </span>
          <Show when={props.j.status === "running" && props.j.kind === "pull"}>
            <span class="pm-local-progress">
              <CapacityMeter mode="continuous" percent={pct()} tone="accent" label={`${Math.round(pct())}%`} />
              <span class="pm-local-value">{props.j.percent === null ? (phaseText() ?? props.j.message) : `${Math.round(pct())}%`}</span>
            </span>
            <span class="settings-row__desc pm-local-meta">
              <Show when={props.j.total > 0}>
                <span>
                  {formatBytes(props.j.completed)} / {formatBytes(props.j.total)}
                </span>
              </Show>
              <Show when={props.j.speedBps}>{(s) => <span>{tl("perSec", { v: formatBytes(s()) })}</span>}</Show>
              <Show when={props.j.etaSecs !== null && props.j.etaSecs !== undefined}>
                <span>{formatEta(props.j.etaSecs ?? 0)}</span>
              </Show>
              <Show when={props.j.percent !== null && phaseText()}>{(ph) => <span>{ph()}</span>}</Show>
            </span>
          </Show>
          <Show when={props.j.status === "awaiting_approval"}>
            <span class="settings-row__desc">{tl("rtWaiting")}</span>
          </Show>
          <Show when={props.j.kind === "install" && props.j.status === "running"}>
            <span class="settings-row__desc pm-local-mono pm-local-log">{props.j.message}</span>
          </Show>
          <Show when={props.j.status === "error" && errorText()}>
            {(e) => (
              <span class="settings-row__desc pm-local-meta--error" role="alert">
                {e()}
              </span>
            )}
          </Show>
        </div>
        <div class="settings-row__control">
          <Show
            when={active()}
            fallback={
              <button type="button" class="btn btn--sm btn--ghost" onClick={() => dismissJob(props.j.id)}>
                {tl("dlDismiss")}
              </button>
            }
          >
            <button type="button" class="btn btn--sm" onClick={() => void cancelJob(props.j.id).catch(fail)}>
              {tl("dlCancel")}
            </button>
          </Show>
        </div>
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ recommendations

function fitLabel(m: RecModel): { kind: "ok" | "warn" | "danger" | "muted"; label: string } {
  const unified = data()?.class === "unified";
  switch (m.fit) {
    case "gpu":
      return { kind: "ok", label: unified ? tl("fitUnified") : tl("fitGpu") };
    case "offload":
      return { kind: "warn", label: tl("fitOffload") };
    case "cpu":
      return { kind: "warn", label: tl("fitCpu") };
    default:
      return { kind: "danger", label: tl("fitTooBig") };
  }
}

function RecommendSection() {
  const [uc, setUc] = createSignal<UseCaseId>("chat");
  const [limit, setLimit] = createSignal(8);
  const [runtime, setRuntime] = createSignal<RuntimeId | null>(null);
  const byId = createMemo(() => new Map((data()?.models ?? []).map((m) => [m.id, m])));
  const set = createMemo(() => data()?.useCases.find((u) => u.id === uc()) ?? data()?.useCases[0]);
  // The chosen tab can disappear (turning "uncensored" off removes that use case): follow the set actually shown.
  const active = (): UseCaseId => set()?.id ?? uc();
  const usable = createMemo(() => (runtimes() ?? []).filter((r) => r.installed));
  const chosen = (): RuntimeId | null => {
    const sel = runtime();
    if (sel && usable().some((r) => r.id === sel)) {
      return sel;
    }
    return usable()[0]?.id ?? null;
  };
  const tiers = createMemo(() => {
    const s = set();
    const m = byId();
    const rows = [
      { key: "fast", label: tl("tierFast"), desc: tl("tierFastDesc"), id: s?.fast },
      { key: "balanced", label: tl("tierBalanced"), desc: tl("tierBalancedDesc"), id: s?.balanced },
      { key: "best", label: tl("tierBest"), desc: tl("tierBestDesc"), id: s?.best },
    ];
    return mergeTiers(rows.map((r) => ({ ...r, model: r.id ? m.get(r.id) : undefined })));
  });
  const list = createMemo(() => (set()?.models ?? []).map((id) => byId().get(id)).filter((m): m is RecModel => m !== undefined));
  return (
    <SettingsSection
      title={tl("recTitle")}
      description={tl("recDesc", { ctx: formatCtx(data()?.ctx ?? 8192) })}
      actions={
        <Show when={usable().length > 1}>
          <label class="pm-local-inline">
            <span class="pm-local-hint">{tl("downloadWith")}</span>
            <SettingsSelect
              aria-label={tl("downloadWith")}
              value={chosen() ?? ""}
              options={usable().map((r) => ({ value: r.id, label: r.name }))}
              onChange={(e) => setRuntime(e.currentTarget.value as RuntimeId)}
            />
          </label>
        </Show>
      }
    >
      <div class="pm-local-tabs">
        <HubTabs<UseCaseId>
          id="pm-local"
          variant="sub"
          active={active()}
          tabs={(data()?.useCases ?? []).map((u) => ({ value: u.id, label: tl(USE_CASE_LABEL[u.id]) }))}
          ariaLabel={tl("ucTablist")}
          panelId={PANEL_ID}
          onSelect={(next) => {
            setUc(next);
            setLimit(8);
          }}
        />
      </div>
      <div id={PANEL_ID} role="tabpanel">
        <Show when={active() === "uncensored"}>
          <div class="pm-local-panel pm-local-panel--flat">
            <InlineAlert tone="warning" compact>
              {tl("uncensoredWarn")}
            </InlineAlert>
          </div>
        </Show>
        <Show when={list().length > 0} fallback={<SettingsEmpty message={tl("noModels")} />}>
          <Show when={tiers().length > 0 && active() !== "uncensored"}>
            <div class="pm-local-tiers" role="list">
              <For each={tiers()} keyed={(r) => r.key}>
                {(r) => <ModelRow m={r().model as RecModel} tier={r().labels.join(" · ")} tierDesc={r().descs[r().descs.length - 1]} runtime={chosen()} />}
              </For>
            </div>
            <h3 class="pm-local-subhead">{tl("allModels")}</h3>
          </Show>
          <div role="list">
            <For each={list().slice(0, limit())} keyed={(m) => m.id}>
              {(m) => <ModelRow m={m()} runtime={chosen()} />}
            </For>
          </div>
          <Show when={list().length > limit()}>
            <div class="pm-local-more">
              <button type="button" class="btn btn--sm" onClick={() => setLimit(limit() + 8)}>
                {tl("showMore")}
              </button>
            </div>
          </Show>
        </Show>
      </div>
    </SettingsSection>
  );
}

function ModelRow(props: { m: RecModel; tier?: string; tierDesc?: string; runtime: RuntimeId | null }) {
  const [open, setOpen] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const blockId = `pm-local-dl-${Math.random().toString(36).slice(2, 8)}`;
  const fit = () => fitLabel(props.m);
  const target = () => (props.runtime === "lmstudio" ? props.m.lmstudio : props.m.ollamaTag);
  const pulling = createMemo(() => jobs().some((j) => j.kind === "pull" && j.model === target() && (j.status === "running" || j.status === "awaiting_approval")));
  const block = () => downloadBlock(props.m, props.runtime !== null, pulling());
  const canDownload = () => block() === null;
  const blockText = () => {
    switch (block()) {
      case "no_runtime":
        return tl("needRuntime");
      case "too_big":
        return tl("blockTooBig");
      case "no_disk":
        return tl("blockNoDisk");
      case "installed":
        return tl("blockInstalled");
      default:
        return undefined;
    }
  };
  const download = async () => {
    const rt = props.runtime;
    if (!rt) {
      return;
    }
    setBusy(true);
    try {
      await pullModel(rt, target());
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="pm-local-item pm-local-model" role="listitem">
      <div class="settings-row">
        <div class="settings-row__text">
          <span class="settings-row__title pm-local-title">
            <Show when={props.tier}>{(tier) => <span class="pm-local-badge pm-local-badge--accent">{tier()}</span>}</Show>
            {props.m.name}
            <SettingsStatus kind={fit().kind} label={fit().label} />
            <Show when={props.m.installed}>
              <span class="pm-local-badge pm-local-badge--ok">{tl("installedBadge")}</span>
            </Show>
          </span>
          <span class="settings-row__desc pm-local-meta">
            <span>
              {props.m.quant} · {Math.round(props.m.sizeGb * 10) / 10} GB
            </span>
            <span>{tl("memNeed", { gb: gb(props.m.needMb), ctx: formatCtx(props.m.ctx) })}</span>
            <Show when={props.m.fit !== "too_big" && !props.m.embedding}>
              <span>
                {tl("tpsApprox", { n: Math.max(1, Math.round(props.m.estTps)) })}
                <Show when={props.m.speed === "slow"}> ({tl("speedSlow")})</Show>
              </span>
            </Show>
            <Show when={props.m.fit === "offload"}>
              <span>{tl("gpuShare", { p: Math.round(props.m.gpuFraction * 100) })}</span>
            </Show>
            <Show when={!props.m.diskOk}>
              <span class="pm-local-meta--error">{tl("diskShort")}</span>
            </Show>
          </span>
          <span class="settings-row__desc pm-local-badges">
            <Show when={props.m.vision}>
              <span class="pm-local-badge">{tl("capVision")}</span>
            </Show>
            <Show when={props.m.tools}>
              <span class="pm-local-badge">{tl("capTools")}</span>
            </Show>
            <Show when={props.m.thinking}>
              <span class="pm-local-badge">{tl("capThinking")}</span>
            </Show>
            <Show when={props.m.moe}>
              <span class="pm-local-badge">{tl("capMoe")}</span>
            </Show>
            <Show when={props.tierDesc}>{(d) => <span class="pm-local-hint">{d()}</span>}</Show>
          </span>
        </div>
        <div class="settings-row__control">
          <button
            type="button"
            class="btn btn--sm btn--ghost"
            aria-expanded={open() ? "true" : "false"}
            aria-label={`${props.m.name}: ${tl("details")}`}
            title={tl("details")}
            onClick={() => setOpen(!open())}
          >
            <Icon name={open() ? "chevronUp" : "chevronsUpDown"} />
          </button>
          <button type="button" class="btn btn--sm primary" disabled={!canDownload() || busy()} title={blockText()} aria-describedby={blockText() ? `${blockId}-why` : undefined} onClick={() => void download()}>
            {pulling() ? tl("dlRunning") : tl("download")}
          </button>
          <Show when={blockText()}>{(why) => <span id={`${blockId}-why`} class="pm-local-hint pm-local-why">{why()}</span>}</Show>
        </div>
      </div>
      <Show when={open()}>
        <div class="pm-local-panel">
          <Show when={props.m.note}>
            <p class="pm-local-hint">{props.m.note}</p>
          </Show>
          <div class="pm-local-meta">
            <span>
              {tl("license")}: {props.m.license}
            </span>
            <span class="pm-local-mono">{props.runtime === "lmstudio" ? `lms get ${props.m.lmstudio}` : `ollama pull ${props.m.ollamaTag}`}</span>
          </div>
          <Show when={props.runtime === "lmstudio" && !props.m.lmstudioExact}>
            <p class="pm-local-hint">{tl("lmsSearch", { q: props.m.lmstudio })}</p>
          </Show>
          <Show when={props.m.alternatives.length > 0}>
            <div class="pm-local-meta">
              <span>{tl("quantAlt")}:</span>
              <For each={props.m.alternatives} keyed={(a) => a.ollamaTag}>
                {(a) => (
                  <span class="pm-local-mono">
                    {a().quant} · {Math.round(a().sizeGb * 10) / 10} GB
                  </span>
                )}
              </For>
            </div>
          </Show>
        </div>
      </Show>
    </div>
  );
}

// ------------------------------------------------------------------ installed

function InstalledSection() {
  return (
    <SettingsSection title={tl("instTitle")} description={tl("instDesc")} count={installed()?.length ?? 0}>
      <Show when={(installed() ?? []).length > 0} fallback={<SettingsEmpty message={tl("instNone")} />}>
        <div role="list">
          <For each={installed() ?? []} keyed={(m) => `${m.runtime}:${m.id}`}>
            {(m) => <InstalledRow m={m()} />}
          </For>
        </div>
      </Show>
    </SettingsSection>
  );
}

function InstalledRow(props: { m: InstalledModel }) {
  const [busy, setBusy] = createSignal(false);
  const runtimeName = () => (props.m.runtime === "ollama" ? "Ollama" : "LM Studio");
  const rec = createMemo(() => data()?.models.find((r) => r.ollamaTag === props.m.id || r.id === props.m.id));
  const del = async () => {
    // the native confirm() is not reliable in the desktop webview
    const ok = await showConfirmDialog({
      title: tl("instDeleteTitle"),
      message: tl("instDeleteConfirm", { name: props.m.name, runtime: runtimeName() }),
      confirmLabel: tl("instDelete"),
      cancelLabel: tl("instDeleteCancel"),
      danger: true,
    });
    if (!ok) {
      return;
    }
    setBusy(true);
    try {
      await deleteModel(props.m.runtime, props.m.id);
      say("success", tl("instDeleted", { name: props.m.name }));
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };
  const tune = async () => {
    const n = rec()?.numCtx ?? 16384;
    setBusy(true);
    try {
      const name = await tuneModel(props.m.id, n);
      say("success", tl("instTuned", { name }));
    } catch (e) {
      say("danger", tl("actionFailed", { e: localError(formatUiError(e)) }));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="pm-local-item" role="listitem">
      <div class="settings-row">
        <div class="settings-row__text">
          <span class="settings-row__title pm-local-title">
            {props.m.name}
            <span class="pm-local-badge">{runtimeName()}</span>
          </span>
          <span class="settings-row__desc pm-local-meta">
            <Show when={props.m.sizeBytes > 0}>
              <span>{formatBytes(props.m.sizeBytes)}</span>
            </Show>
            <Show when={props.m.params}>{(p) => <span>{p()}</span>}</Show>
            <Show when={props.m.quant}>{(q) => <span>{q()}</span>}</Show>
            <Show when={props.m.kind !== "llm"}>
              <span>{props.m.kind}</span>
            </Show>
          </span>
        </div>
        <div class="settings-row__control">
          <Show when={props.m.runtime === "ollama" && props.m.kind === "llm" && (rec()?.numCtx ?? 0) > 4096}>
            <button type="button" class="btn btn--sm" disabled={busy()} title={tl("instTuneHint", { ctx: formatCtx(rec()?.numCtx ?? 0) })} onClick={() => void tune()}>
              {tl("instTune")}
            </button>
          </Show>
          <Show when={props.m.runtime === "ollama"} fallback={<span class="pm-local-hint">{tl("instLmsDelete")}</span>}>
            <button type="button" class="btn btn--sm danger" disabled={busy()} onClick={() => void del()}>
              {tl("instDelete")}
            </button>
          </Show>
        </div>
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ custom endpoint

function CustomSection() {
  const [open, setOpen] = createSignal(false);
  const [id, setId] = createSignal("");
  const [name, setName] = createSignal("");
  const [url, setUrl] = createSignal("http://localhost:8080/v1");
  const [key, setKey] = createSignal("");
  const [visible, setVisible] = createSignal(false);
  const [modelIds, setModelIds] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const submit = async (event: Event) => {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await saveCustomEndpoint({
        id: id().trim(),
        displayName: name().trim() || id().trim(),
        baseUrl: url().trim(),
        apiKey: key().trim(),
        models: modelIds()
          .split("\n")
          .map((s) => s.trim())
          .filter(Boolean),
      });
      setId("");
      setName("");
      setKey("");
      setModelIds("");
      setOpen(false);
      say("success", tl("customSaved"));
    } catch (e) {
      setError(formatUiError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <SettingsSection
      title={tl("customTitle")}
      description={tl("customDesc")}
      actions={
        <button type="button" class="btn btn--sm" aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(!open())}>
          {open() ? tl("close") : tl("customAdd")}
        </button>
      }
    >
      <Show when={open()}>
        <form
          class="pm-local-panel pm-local-form"
          onSubmit={(e) => void submit(e)}
          onKeyDown={(e) => {
            if (e.key === "Escape" && !busy()) {
              e.stopPropagation();
              setOpen(false);
            }
          }}
          autocomplete="off"
        >
          <label class="pm-local-field">
            <span>{tl("customId")}</span>
            <input class="settings-input" required maxlength={48} pattern="[A-Za-z0-9._\-]+" placeholder="llamacpp" value={id()} disabled={busy()} onInput={(e) => setId(e.currentTarget.value)} />
          </label>
          <label class="pm-local-field">
            <span>{tl("customName")}</span>
            <input class="settings-input" value={name()} disabled={busy()} onInput={(e) => setName(e.currentTarget.value)} />
          </label>
          <label class="pm-local-field">
            <span>{tl("customUrl")}</span>
            <input class="settings-input" required type="url" value={url()} disabled={busy()} onInput={(e) => setUrl(e.currentTarget.value)} />
          </label>
          <label class="pm-local-field">
            <span>{tl("customKey")}</span>
            <SettingsSecretInput ariaLabel={tl("customKey")} value={key()} visible={visible()} disabled={busy()} toggleLabel={visible() ? tl("hide") : tl("show")} onInput={setKey} onToggle={() => setVisible(!visible())} />
          </label>
          <label class="pm-local-field pm-local-span">
            <span>{tl("customModels")}</span>
            <textarea class="settings-input" spellcheck={false} value={modelIds()} disabled={busy()} onInput={(e) => setModelIds(e.currentTarget.value)} />
          </label>
          <div class="pm-local-actions pm-local-span">
            <button type="submit" class="btn primary" disabled={busy() || !id().trim() || !url().trim()}>
              {tl("customSave")}
            </button>
            <Show when={error()}>
              {(e) => (
                <span class="pm-local-hint pm-local-meta--error" role="alert">
                  {e()}
                </span>
              )}
            </Show>
          </div>
        </form>
      </Show>
    </SettingsSection>
  );
}

// ------------------------------------------------------------------ advanced

function AdvancedSection() {
  const [busy, setBusy] = createSignal(false);
  return (
    <SettingsSection title={tl("advTitle")}>
      <SettingsToggleRow
        title={tl("advUncensored")}
        description={tl("advUncensoredDesc")}
        checked={data()?.showUncensored === true}
        saving={busy()}
        onChange={(v) => {
          setBusy(true);
          void setShowUncensored(v)
            .catch(fail)
            .finally(() => setBusy(false));
        }}
      />
    </SettingsSection>
  );
}
