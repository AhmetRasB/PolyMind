// POLYMIND: Studio > Tools. Installed MCP servers, the marketplace, JSON import.
import { createEffect, createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { serverCodeText } from "../common/server-errors.ts";
import { visibleText } from "../common/visible-text.ts";
import { CopyButton } from "../../components/solid/copy-button.tsx";
import { Icon } from "../../components/solid/icon.tsx";
import {
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsRow,
  SettingsSecretInput,
  SettingsSection,
  SettingsSegmented,
  SettingsStatus,
} from "../../components/solid/settings-ui.tsx";
import { Switch } from "../../components/solid/switch.tsx";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { showToast } from "../../lib/toast.ts";
import { errorMessage, type StudioGateway } from "./api.ts";
import { categoryLabel, entryDescription, entryName, paramHint, paramLabel, replacesLabel, type Lang } from "./catalog-text.ts";
import { installTexts, ps, type StudioKey } from "./i18n.ts";
import {
  commandsToConfirm,
  firstCommandWord,
  foldSearch,
  importTexts,
  isDestructiveTool,
  newToolNames,
  parseMcpImport,
  serverDomId,
  addPending,
  endPending,
  mcpErrorHeadline,
  mcpViewSearch,
  pathParamProblem,
  reviewLines,
  runsProgram,
  startsOnImport,
  switchBlocked,
  type ImportText,
  type ParsedImport,
  type ReviewValue,
} from "./mcp-logic.ts";
import { EditServerDialog, ReviewLines, ReviewTarget } from "./mcp-edit-dialog.tsx";
import type { McpEditSource } from "./mcp-edit.ts";
import { Badge, Code, ErrorNote, Field, SearchField, StudioDialog } from "./ui.tsx";

type McpTool = { name: string; description: string; autoApprove: boolean };
type McpServer = {
  name: string;
  /** The name with hidden and right-to-left control characters shown escaped. */
  label?: string;
  enabled: boolean;
  state: "running" | "starting" | "stopped" | "error" | "disabled";
  transport: string;
  commandLine: string;
  url: string | null;
  envKeys: string[];
  headerKeys: string[];
  toolCount: number;
  changedTools?: string[];
  tools: McpTool[];
  resources: number;
  prompts: number;
  error: string | null;
  stderrTail: string[];
  catalogId: string | null;
  runsProgram?: boolean;
  timeoutSecs?: number | null;
  /** What the Edit form starts from, secrets masked (newer servers). */
  edit?: McpEditSource;
};
type CatalogParam = {
  name: string;
  description: string;
  optional: boolean;
  secret: boolean;
  kind: "secret" | "path" | "url" | "text";
};
type CatalogEntry = {
  id: string;
  name: string;
  description: string;
  category: string;
  replaces: string | null;
  requiresKey: string | null;
  license: string | null;
  homepage: string | null;
  requires: string[];
  tags: string[];
  transport: string;
  runsProgram?: boolean;
  params: CatalogParam[];
  installed: boolean;
  /** A server that was not installed from this entry already uses its name: installing replaces it. */
  nameTaken?: boolean;
};
type InstallPreview = {
  name: string;
  transport: string;
  commandLine: string;
  url: string | null;
  /** Starting it runs `commandLine` here; also true for SSE, which has a `url` too (newer servers). */
  runsProgram?: boolean;
  env: ReviewValue[];
  enabled?: boolean;
  timeoutSecs?: number | null;
  requires: string[];
  commandAvailable: boolean | null;
  /** A server with this name exists and is replaced, with its settings and approvals. */
  replaces?: boolean;
};
type ImportEntry = {
  name: string;
  /** The name with hidden and right-to-left control characters shown escaped. */
  label?: string;
  /** Auto-approvals found in the paste: never imported, listed so the preview can say so. */
  ignoredAutoApprove?: string[];
  /** Settings of the paste that nothing here follows, such as `cwd` (newer servers). */
  ignoredSettings?: string[];
  transport: string;
  /** Starting it runs `commandLine` here; also true for SSE, which has a `url` too (newer servers). */
  runsProgram?: boolean;
  commandLine: string;
  url?: string | null;
  timeoutSecs?: number | null;
  enabled: boolean;
  replaces: boolean;
  commandAvailable: boolean | null;
  envKeys: string[];
  headerKeys: string[];
  /** The variables or headers with their values, shown in full (newer servers). */
  env?: ReviewValue[];
};
/** An entry the server cannot import, with the reason in the language of this window. */
type InvalidEntry = { name: string; message: string };

/** Variables or headers of an import: with values when the server gives them (NODE_OPTIONS can change what runs). */
function ImportEnv(props: { of: ImportEntry }) {
  return (
    <Show when={props.of.envKeys.length + props.of.headerKeys.length > 0}>
      <span class="settings-row__desc studio-import-line">
        {props.of.envKeys.length > 0 ? ps("mcp.importSetsEnv") : ps("mcp.importSendsHeaders")}
        <ReviewLines lines={reviewLines(props.of.env, [...props.of.envKeys, ...props.of.headerKeys])} />
      </span>
    </Show>
  );
}

/** The address of a server that runs a program and connects to an address through it (SSE). */
function ImportAddress(props: { of: ImportEntry }) {
  return (
    <Show when={runsProgram(props.of) && props.of.url}>
      {(url) => <span class="settings-row__desc studio-import-line studio-isolate">{ps("mcp.importRemoteLine", { url: visibleText(url()) })}</span>}
    </Show>
  );
}

/** Settings of the paste that have no effect here. */
function ImportIgnored(props: { of: ImportEntry }) {
  return (
    <Show when={(props.of.ignoredSettings ?? []).length > 0}>
      <span class="settings-row__desc studio-import-line">
        {ps("mcp.importSettingsIgnored", { names: (props.of.ignoredSettings ?? []).map(visibleText).join(", ") })}
      </span>
    </Show>
  );
}

/** Says that a server is saved switched off, so importing it starts nothing. */
function ImportOff(props: { of: ImportEntry }) {
  return (
    <Show when={!props.of.enabled}>
      <span class="settings-row__desc studio-import-line">{ps("mcp.importOff")}</span>
    </Show>
  );
}

/** One server of the confirm step. Every part stands on its own line, so the end of the command can be seen. */
function ImportReviewItem(props: { of: ImportEntry }) {
  return (
    <li class="studio-import-item">
      <strong class="studio-import-line studio-isolate">{shownName(props.of)}</strong>
      <Show
        when={runsProgram(props.of)}
        fallback={
          <span class="studio-import-line studio-isolate">{ps("mcp.importRemoteLine", { url: visibleText(props.of.commandLine) })}</span>
        }
      >
        <Code label={ps("mcp.command")}>{visibleText(props.of.commandLine)}</Code>
        <ImportAddress of={props.of} />
      </Show>
      <ImportEnv of={props.of} />
      <ImportIgnored of={props.of} />
      <ImportOff of={props.of} />
    </li>
  );
}

/** The name to show for a server: hidden characters written out, so two look-alike names can be told apart. */
const shownName = (s: { name: string; label?: string }): string => visibleText(s.label ?? s.name);

const uiLang = (): Lang => (getLocale() === "tr" ? "tr" : "en");

/** A failed MCP call in the user's language: known cases get a plain sentence, the rest the server's text. */
function mcpErrorText(e: unknown): string {
  const code = (e as { details?: { code?: unknown } } | null)?.details?.code;
  if (code === "demo_no_start") {
    return ps("mcp.err.demo");
  }
  const message = errorMessage(e);
  if (/^not found: MCP server\b/.test(message) || /^unknown MCP server\b/.test(message)) {
    return ps("mcp.err.gone");
  }
  return ps("common.failed", { message });
}

const STATE_KIND = {
  running: "ok",
  starting: "running",
  error: "danger",
  stopped: "muted",
  disabled: "muted",
} as const;

export function McpPanel(props: { gateway: StudioGateway }) {
  const gw = props.gateway;
  // POLYMIND: ?view=market opens the marketplace directly (Search > "Open Marketplace")
  const [view, setViewSig] = createSignal<"installed" | "market">(
    typeof window !== "undefined" && new URLSearchParams(window.location.search).get("view") === "market" ? "market" : "installed",
  );
  // The address follows the view (S2-157), so a reload or a shared link opens the same one ("?view=market" used to
  // stay after switching back to Installed).
  const setView = (v: "installed" | "market") => {
    setViewSig(v);
    if (typeof window === "undefined") {
      return;
    }
    const search = mcpViewSearch(window.location.search, v);
    if (search !== window.location.search) {
      try {
        window.history.replaceState(window.history.state, "", `${window.location.pathname}${search}${window.location.hash}`);
      } catch {
        // best effort
      }
    }
  };
  const [servers, setServers] = createSignal<McpServer[] | null>(null);
  // the server list and the marketplace load separately: one succeeding must not hide the other's failure
  const [error, setError] = createSignal<string | null>(null);
  const [catalogError, setCatalogError] = createSignal<string | null>(null);
  const [catalog, setCatalog] = createSignal<CatalogEntry[]>([]);
  const [categories, setCategories] = createSignal<string[]>([]);
  const [open, setOpen] = createSignal<string | null>(null);
  // several servers can be busy at once (restart one while another is switching on)
  const [busy, setBusy] = createSignal<ReadonlyMap<string, number>>(new Map());
  const [installing, setInstalling] = createSignal<CatalogEntry | null>(null);
  const [importing, setImporting] = createSignal(false);
  const [editing, setEditing] = createSignal<McpServer | null>(null);
  const [query, setQuery] = createSignal("");
  const [category, setCategory] = createSignal("all");

  async function reload() {
    try {
      const res = await gw.call<{ servers: McpServer[] }>("polymind.mcp.list");
      setServers(res.servers);
      setError(null);
    } catch (e) {
      setError(errorMessage(e));
      setServers((prev) => prev ?? []);
    }
  }
  async function loadCatalog() {
    try {
      const res = await gw.call<{ entries: CatalogEntry[]; categories: string[] }>("polymind.mcp.catalog");
      setCatalog(res.entries);
      setCategories(res.categories);
      setCatalogError(null);
    } catch (e) {
      setCatalogError(errorMessage(e));
    }
  }
  createEffect(
    () => gw.revision(),
    () => {
      if (gw.connected()) {
        void reload();
        void loadCatalog();
      }
    },
  );
  let timer: ReturnType<typeof setTimeout> | undefined;
  gw.onEvent((event) => {
    if (event === "polymind.mcp.status" || event === "config.changed") {
      clearTimeout(timer);
      // the marketplace's "Installed" marks follow the same changes
      timer = setTimeout(() => {
        void reload();
        void loadCatalog();
      }, 250);
    }
  });
  onSettled(() => () => clearTimeout(timer));

  async function run(name: string, label: string, fn: () => Promise<unknown>) {
    setBusy((prev) => addPending(prev, name));
    try {
      await fn();
      await reload();
      await loadCatalog();
    } catch (e) {
      showToast({ message: mcpErrorText(e), severity: "error" });
      // removed or changed in another tab: show the list as it is now
      void reload();
    } finally {
      setBusy((prev) => endPending(prev, name));
    }
    void label;
  }

  const toggle = (s: McpServer, enabled: boolean) =>
    run(s.name, "toggle", () => gw.call("polymind.mcp.setEnabled", { name: s.name, enabled }));
  const restart = (s: McpServer) =>
    run(s.name, "restart", async () => {
      await gw.call("polymind.mcp.restart", { name: s.name });
      showToast({ message: ps("mcp.restarted", { name: shownName(s) }), severity: "success" });
    });
  const approveChanged = (s: McpServer) =>
    run(s.name, "approve", () => gw.call("polymind.mcp.approveChanged", { name: s.name }));
  const setAuto = async (s: McpServer, tool: string, on: boolean) => {
    // tools that delete, overwrite or run things never get a one-click auto-approve
    if (on && isDestructiveTool(tool)) {
      const ok = await showConfirmDialog({
        title: ps("mcp.autoConfirmTitle", { tool: visibleText(tool) }),
        message: ps("mcp.autoConfirmMessage", { tool: visibleText(tool) }),
        confirmLabel: ps("mcp.autoConfirmOk"),
        danger: true,
      });
      if (!ok) {
        return;
      }
    }
    const set = new Set(s.tools.filter((t) => t.autoApprove).map((t) => t.name));
    if (on) {
      set.add(tool);
    } else {
      set.delete(tool);
    }
    await run(s.name, "auto", () =>
      gw.call("polymind.mcp.setAutoApprove", { name: s.name, tools: [...set] }),
    );
  };
  async function remove(s: McpServer) {
    const ok = await showConfirmDialog({
      title: ps("mcp.removeTitle", { name: shownName(s) }),
      message: ps("mcp.removeMessage"),
      confirmLabel: ps("common.remove"),
      danger: true,
    });
    if (ok) {
      await run(s.name, "remove", () => gw.call("polymind.mcp.delete", { name: s.name }));
    }
  }

  const filtered = createMemo(() => {
    const q = foldSearch(query().trim());
    const cat = category();
    return catalog().filter(
      (e) =>
        (cat === "all" || e.category === cat) &&
        (!q ||
          [
            e.name,
            entryName(e.name, uiLang()),
            e.id,
            e.description,
            entryDescription(e, uiLang()),
            e.category,
            categoryLabel(e.category, uiLang()),
            ...e.tags,
            e.replaces ?? "",
            replacesLabel(e.replaces ?? "", uiLang()),
          ].some((x) =>
            foldSearch(x).includes(q),
          )),
    );
  });

  return (
    <div class="studio-stack">
      <div class="studio-toolbar">
        <SettingsSegmented<"installed" | "market">
          mode="buttons"
          ariaLabel={ps("tabs.tools")}
          value={view()}
          options={[
            { value: "installed", label: ps("mcp.installed") + (servers() ? ` ${servers()!.length}` : "") },
            { value: "market", label: ps("mcp.marketplace") },
          ]}
          onChange={(v) => setView(v)}
        />
        <Show when={view() === "market"}>
          <SearchField label={ps("mcp.searchPlaceholder", { n: catalog().length })} value={query()} onInput={setQuery} />
          <select
            class="settings-select settings-input"
            aria-label={ps("mcp.category.all")}
            value={category()}
            onChange={(event) => setCategory(event.currentTarget.value)}
          >
            <option value="all">{ps("mcp.category.all")}</option>
            <For each={categories()}>{(c) => <option value={c}>{categoryLabel(c, uiLang())}</option>}</For>
          </select>
        </Show>
        <span class="studio-toolbar__fill" />
        <button type="button" class="btn btn--sm" onClick={() => setImporting(true)}>
          <Icon name="download" />
          {ps("mcp.import")}
        </button>
      </div>
      <ErrorNote
        message={error() ?? catalogError()}
        onRetry={() => {
          void reload();
          void loadCatalog();
        }}
      />

      <Show when={view() === "installed"}>
        <SettingsSection title={ps("mcp.installed")} count={servers()?.length}>
          <Show when={servers()} fallback={<SettingsLoadingSkeleton rows={2} />}>
            {(list) => (
              <Show
                when={list().length > 0}
                fallback={
                  <SettingsEmpty
                    message={
                      <>
                        {ps("mcp.noServers")}{" "}
                        <button type="button" class="btn btn--sm" onClick={() => setView("market")}>
                          {ps("mcp.marketplace")}
                        </button>
                      </>
                    }
                  />
                }
              >
                <For each={list()} keyed={(s) => s.name}>
                  {(server) => (
                    <ServerRow
                      server={server()}
                      open={open() === server().name}
                      busy={busy().has(server().name)}
                      onToggleOpen={() => setOpen(open() === server().name ? null : server().name)}
                      onToggle={(on) => void toggle(server(), on)}
                      onRestart={() => void restart(server())}
                      onEdit={() => setEditing(server())}
                      onRemove={() => void remove(server())}
                      onAuto={(tool, on) => void setAuto(server(), tool, on)}
                      onApproveChanged={() => void approveChanged(server())}
                    />
                  )}
                </For>
              </Show>
            )}
          </Show>
        </SettingsSection>
      </Show>

      <Show when={view() === "market"}>
        <SettingsSection title={ps("mcp.marketplace")} count={filtered().length}>
          <Show
            when={filtered().length > 0}
            fallback={<SettingsEmpty message={ps("mcp.noMatch")} />}
          >
            <For each={filtered()} keyed={(e) => e.id}>
              {(entry) => <MarketRow entry={entry()} onInstall={() => setInstalling(entry())} />}
            </For>
          </Show>
        </SettingsSection>
      </Show>

      <Show when={installing()}>
        {(entry) => (
          <InstallDialog
            gateway={gw}
            entry={entry()}
            onClose={() => setInstalling(null)}
            onInstalled={(name) => {
              setInstalling(null);
              setView("installed");
              setOpen(name);
              showToast({ message: ps("mcp.installed.ok", { name }), severity: "success" });
              void reload();
              void loadCatalog();
            }}
          />
        )}
      </Show>
      <Show when={editing()}>
        {(server) => (
          <EditServerDialog
            gateway={gw}
            name={server().name}
            shownName={shownName(server())}
            source={server().edit ?? {}}
            onClose={() => setEditing(null)}
            onStale={() => void reload()}
            onSaved={() => {
              showToast({ message: ps("mcp.edit.saved", { name: shownName(server()) }), severity: "success" });
              setEditing(null);
              void reload();
              void loadCatalog();
            }}
          />
        )}
      </Show>
      <Show when={importing()}>
        <ImportDialog
          gateway={gw}
          onClose={() => setImporting(false)}
          onDone={(n, failed) => {
            setImporting(false);
            setView("installed");
            showToast({
              message: failed > 0 ? ps("mcp.importFailed", { n: failed }) : (n === 1 ? ps("mcp.importDoneOne") : ps("mcp.importDone", { n })),
              severity: failed > 0 ? "warning" : "success",
            });
            void reload();
          }}
        />
      </Show>
    </div>
  );
}

function stateLabel(state: McpServer["state"]) {
  return ps(`mcp.state.${state}` as StudioKey);
}

const SEEN_TOOLS_KEY = "polymind.studio.mcp.seenTools";
function readSeenTools(): Record<string, string[]> {
  try {
    const v = JSON.parse(globalThis.localStorage?.getItem(SEEN_TOOLS_KEY) ?? "{}") as unknown;
    return v && typeof v === "object" ? (v as Record<string, string[]>) : {};
  } catch {
    return {};
  }
}
function writeSeenTools(value: Record<string, string[]>): void {
  try {
    globalThis.localStorage?.setItem(SEEN_TOOLS_KEY, JSON.stringify(value));
  } catch {
    // storage unavailable: the notice simply shows again next time
  }
}

function ServerRow(props: {
  server: McpServer;
  open: boolean;
  busy: boolean;
  onToggleOpen: () => void;
  onToggle: (enabled: boolean) => void;
  onRestart: () => void;
  onEdit: () => void;
  onRemove: () => void;
  onAuto: (tool: string, on: boolean) => void;
  onApproveChanged: () => void;
}) {
  const s = () => props.server;
  const facts = () =>
    [
      s().state === "running" || s().toolCount > 0
        ? s().toolCount === 1
          ? ps("mcp.toolsOne")
          : ps("mcp.tools", { count: s().toolCount })
        : null,
      s().resources ? ps("mcp.resources", { n: s().resources }) : null,
      s().prompts ? ps("mcp.prompts", { n: s().prompts }) : null,
      s().catalogId ? ps("mcp.fromCatalog") : null,
      s().envKeys.length ? ps("mcp.env", { keys: s().envKeys.map(visibleText).join(", ") }) : null,
      s().headerKeys.length ? ps("mcp.headers", { keys: s().headerKeys.map(visibleText).join(", ") }) : null,
    ]
      .filter(Boolean)
      .join(" · ");
  const changed = () => new Set(s().changedTools ?? []);
  // Tools that appeared after the user last looked at this server (the server only reports changed approved tools).
  const [seenRev, setSeenRev] = createSignal(0);
  const toolNames = () => s().tools.map((t) => t.name);
  const freshTools = () => {
    seenRev();
    const names = toolNames();
    if (names.length === 0) {
      return [];
    }
    const all = readSeenTools();
    if (!all[s().name]) {
      writeSeenTools({ ...all, [s().name]: names });
      return [];
    }
    return newToolNames(all[s().name], names);
  };
  const acknowledgeFresh = () => {
    writeSeenTools({ ...readSeenTools(), [s().name]: toolNames() });
    setSeenRev(seenRev() + 1);
  };
  const detailId = () => serverDomId(s().name);
  return (
    <div
      class={[
        "mcp-server-row",
        { "mcp-server-row--open": props.open, "mcp-server-row--off": !s().enabled },
      ]}
      data-mcp-name={s().name}
    >
      <div class="mcp-server-row__head">
        <button
          type="button"
          class="mcp-server-row__summary"
          aria-expanded={props.open ? "true" : "false"}
          aria-controls={detailId()}
          aria-label={`${shownName(s())}: ${props.open ? ps("common.collapse") : ps("common.expand")}`}
          title={props.open ? ps("common.collapse") : ps("common.expand")}
          onClick={() => props.onToggleOpen()}
        >
          <span class="mcp-server-row__name studio-isolate">{shownName(s())}</span>
          <span class="mcp-server-row__status">
            <SettingsStatus
              kind={STATE_KIND[s().state]}
              label={
                s().state === "running"
                  ? `${stateLabel(s().state)} · ${s().toolCount === 1 ? ps("mcp.toolsOne") : ps("mcp.tools", { count: s().toolCount })}`
                  : stateLabel(s().state)
              }
            />
          </span>
          <span class="mcp-server-row__target studio-isolate" title={visibleText(s().commandLine)}>
            {visibleText(s().commandLine)}
          </span>
          <Icon name="chevronDown" class="mcp-server-row__chevron" />
        </button>
        <Switch
          ariaLabel={shownName(s())}
          checked={s().enabled}
          saving={switchBlocked(props.busy, s())}
          onChange={(enabled) => {
            props.onToggle(enabled);
            return false;
          }}
        />
      </div>
      <Show when={props.open}>
        <div class="mcp-server-row__detail" id={detailId()}>
          <span class="settings-row__desc mcp-server-row__facts">{facts()}</span>
          <Show when={s().error}>
            {(message) => (
              <div>
                <p class="mcp-server-row__label">{ps("mcp.lastError")}</p>
                <p class="settings-row__desc">
                  {ps(`mcp.errHead.${mcpErrorHeadline(message())}` as StudioKey)}
                  <Show when={/\(retrying\)\s*$/u.test(message())}> {ps("mcp.errHead.retrying")}</Show>
                </p>
                <details class="studio-logs-details">
                  <summary class="mcp-server-row__label">{ps("mcp.errDetails")}</summary>
                  <Code>{message()}</Code>
                </details>
              </div>
            )}
          </Show>
          <Show when={s().stderrTail.length > 0}>
            <details class="studio-logs-details" open={s().state === "error"}>
              <summary class="mcp-server-row__label">{ps("mcp.logs")}</summary>
              <div class="studio-logs">
                <Code>{s().stderrTail.join("\n")}</Code>
              </div>
            </details>
          </Show>
          <Show when={(s().changedTools ?? []).length > 0}>
            <div class="mcp-server-changed" role="alert">
              <span class="settings-row__desc">
                {ps("mcp.changedTools", { tools: (s().changedTools ?? []).join(", ") })}
              </span>
              <button type="button" class="btn btn--sm" disabled={props.busy} onClick={props.onApproveChanged}>
                {ps("mcp.approveChanged")}
              </button>
            </div>
          </Show>
          <Show when={freshTools().length > 0}>
            <div class="mcp-server-changed" role="status">
              <span class="settings-row__desc">{ps("mcp.newTools", { tools: freshTools().join(", ") })}</span>
              <button type="button" class="btn btn--sm" onClick={acknowledgeFresh}>
                {ps("mcp.newToolsOk")}
              </button>
            </div>
          </Show>
          <div>
            <Show when={s().tools.length > 0}>
              <p class="mcp-server-row__label">
                {ps("mcp.toolsHeading")} · {ps("mcp.autoApprove")}
              </p>
            </Show>
            <Show
              when={s().tools.length > 0}
              fallback={
                <span class="settings-row__desc">{s().enabled ? ps("mcp.noTools") : ps("mcp.serverOff")}</span>
              }
            >
              <ul class="mcp-server-tools__list">
                <For each={s().tools} keyed={(t) => t.name}>
                  {(tool) => {
                    // while the banner is up the server has suspended auto-approval for this tool
                    const needsAgain = () => changed().has(tool().name);
                    return (
                      <li class="studio-tool">
                        <span class="studio-tool__text">
                          <span class="studio-tool__name">
                            {tool().name}
                            <Show when={needsAgain()}>
                              <Badge kind="warn">{ps("mcp.toolNeedsApproval")}</Badge>
                            </Show>
                            <Show when={!needsAgain() && isDestructiveTool(tool().name)}>
                              <Badge kind="warn" title={ps("mcp.destructiveHint")}>
                                {ps("mcp.destructive")}
                              </Badge>
                            </Show>
                          </span>
                          <Show when={tool().description}>
                            <span class="studio-tool__desc">{tool().description}</span>
                          </Show>
                          <Show when={needsAgain()}>
                            <span class="studio-tool__desc studio-tool__desc--full">{ps("mcp.toolChangedHint")}</span>
                          </Show>
                        </span>
                        <Switch
                          size="sm"
                          ariaLabel={`${ps("mcp.autoApprove")}: ${tool().name}`}
                          ariaDescription={needsAgain() ? ps("mcp.toolChangedHint") : undefined}
                          checked={needsAgain() ? false : tool().autoApprove}
                          disabled={needsAgain()}
                          saving={props.busy}
                          onChange={(on) => {
                            props.onAuto(tool().name, on);
                            return false;
                          }}
                        />
                      </li>
                    );
                  }}
                </For>
              </ul>
              <span class="settings-row__desc">{ps("mcp.autoApproveHint")}</span>
            </Show>
          </div>
          <div class="mcp-server-row__footer studio-server-footer">
            <Show
              when={s().enabled}
              fallback={
                <button type="button" class="btn btn--sm" disabled={props.busy} onClick={() => props.onToggle(true)}>
                  {ps("mcp.enable")}
                </button>
              }
            >
              <button type="button" class="btn btn--sm" disabled={props.busy} onClick={() => props.onRestart()}>
                <Icon name="refresh" />
                {props.busy ? ps("mcp.restarting") : ps("mcp.restart")}
              </button>
            </Show>
            {/* a start that hangs can always be stopped */}
            <Show when={s().enabled && s().state === "starting"}>
              <button type="button" class="btn btn--sm" onClick={() => props.onToggle(false)}>
                <Icon name="square" />
                {ps("mcp.stopStarting")}
              </button>
            </Show>
            <Show when={s().edit}>
              <button type="button" class="btn btn--sm" disabled={props.busy} onClick={() => props.onEdit()}>
                {ps("common.edit")}
              </button>
            </Show>
            <CopyButton text={s().commandLine} idleLabel={ps("common.copy")} iconFeedback />
            {/* Remove stays available while a server is starting: it also stops it */}
            <button
              type="button"
              class="btn btn--sm btn--ghost danger studio-server-footer__remove"
              onClick={() => props.onRemove()}
            >
              {ps("common.remove")}
            </button>
          </div>
        </div>
      </Show>
    </div>
  );
}

function MarketRow(props: { entry: CatalogEntry; onInstall: () => void }) {
  const e = () => props.entry;
  return (
    <SettingsRow
      stackedOnNarrow
      title={
        <>
          {entryName(e().name, uiLang())}
          <span class="studio-badges">
            <Show when={e().license}>
              <Badge title={ps("mcp.license", { license: e().license ?? "" })}>{e().license}</Badge>
            </Show>
            <Show
              when={e().requiresKey}
              fallback={
                <Show when={e().params.some((p) => p.secret && !p.optional) === false}>
                  <Badge kind="ok">{ps("mcp.badge.keyless")}</Badge>
                </Show>
              }
            >
              <Badge kind="key">{ps("mcp.badge.key")}</Badge>
            </Show>
          </span>
        </>
      }
      description={
        <>
          {entryDescription(e(), uiLang())}
          <Show when={e().replaces}>
            {" "}
            <em>{ps("mcp.replaces", { name: replacesLabel(e().replaces ?? "", uiLang()) })}</em>
          </Show>
          <Show when={e().requires.length > 0}>
            {" "}
            · {ps("mcp.requires", { list: e().requires.join(", ") })}
          </Show>
          <Show when={e().nameTaken}>
            {" "}
            · <strong>{ps("mcp.nameTaken", { name: e().id })}</strong>
          </Show>
        </>
      }
      control={
        <Show
          when={!e().installed}
          fallback={<SettingsStatus kind="ok" label={ps("mcp.badge.installed")} />}
        >
          <button type="button" class="btn btn--sm" onClick={() => props.onInstall()}>
            {ps("mcp.install")}
          </button>
        </Show>
      }
    />
  );
}

function InstallDialog(props: {
  gateway: StudioGateway;
  entry: CatalogEntry;
  onClose: () => void;
  onInstalled: (name: string) => void;
}) {
  const gw = props.gateway;
  const e = () => props.entry;
  const [values, setValues] = createSignal<Record<string, string>>({});
  const [shown, setShown] = createSignal<Record<string, boolean>>({});
  const [preview, setPreview] = createSignal<InstallPreview | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [working, setWorking] = createSignal(false);

  async function review() {
    setWorking(true);
    setError(null);
    try {
      setPreview(
        await gw.call<InstallPreview>("polymind.mcp.installPreview", {
          catalogId: e().id,
          params: values(),
        }),
      );
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setWorking(false);
    }
  }
  // nothing to fill in: go to the review at once (after the first render, as signals cannot be written during it)
  onSettled(() => {
    if (e().params.length === 0) {
      void review();
    }
  });
  // Plain flag, not the signal: two clicks in one tick must install once.
  let installing = false;
  async function install() {
    const p = preview();
    if (!p || installing) {
      return;
    }
    installing = true;
    setWorking(true);
    setError(null);
    try {
      const res = await gw.call<{ server?: { name?: string } }>("polymind.mcp.install", {
        catalogId: e().id,
        params: values(),
        confirmed: true,
        confirmedCommand: p.commandLine,
      });
      props.onInstalled(res.server?.name ?? e().id);
    } catch (err) {
      setError(errorMessage(err));
      installing = false;
      setWorking(false);
    }
  }
  const missingRequired = () =>
    e().params.some((p) => !p.optional && !(values()[p.name] ?? "").trim());
  // Folder fields are checked before review: no shell runs the server, so "~", "-x" and relative paths do not work.
  const windows = typeof navigator !== "undefined" && /win/i.test(navigator.platform || navigator.userAgent);
  const pathProblem = (name: string) => {
    const param = e().params.find((p) => p.name === name);
    return param?.kind === "path" ? pathParamProblem(values()[name] ?? "", windows) : null;
  };
  const anyPathProblem = () => e().params.some((p) => pathProblem(p.name) !== null);
  const canReview = () => !working() && !missingRequired() && !anyPathProblem();
  let fields: HTMLFormElement | undefined;
  const setValue = (name: string, v: string) => setValues((prev) => ({ ...prev, [name]: v }));
  // (without a preview the texts are not shown; the catalog entry stands in, so that nothing here reads a closed preview)
  const texts = () => installTexts(preview() ?? e());
  const missingCommand = () => {
    const p = preview();
    return p && p.commandAvailable === false ? firstCommandWord(p.commandLine) : null;
  };

  return (
    <StudioDialog
      label={ps("mcp.installTitle", { name: entryName(e().name, uiLang()) })}
      description={
        preview()
          ? ps(texts().lead)
          : e().params.length
            ? ps("mcp.installFill")
            : undefined
      }
      busy={working()}
      onClose={props.onClose}
      // focus lands in the first field, not on the dialog or on Cancel (S2-157)
      initialFocus={() => fields?.querySelector<HTMLElement>("input, textarea") ?? null}
      footer={
        <>
          <Show when={preview() && e().params.length > 0}>
            <button type="button" class="btn" disabled={working()} onClick={() => setPreview(null)}>
              {ps("mcp.back")}
            </button>
          </Show>
          <button type="button" class="btn" disabled={working()} onClick={props.onClose}>
            {ps("common.cancel")}
          </button>
          <Show
            when={preview()}
            fallback={
              <button
                type="button"
                class="btn primary"
                disabled={!canReview()}
                onClick={() => void review()}
              >
                {ps("mcp.preview")}
              </button>
            }
          >
            <button
              type="button"
              class="btn primary"
              disabled={working()}
              onClick={() => void install()}
            >
              {ps(texts().button)}
            </button>
          </Show>
        </>
      }
    >
      <ErrorNote message={error()} />
      <Show
        when={preview()}
        fallback={
          <Show when={e().params.length > 0}>
            {/* a form, so Enter in a field goes on to the review like the Preview button */}
            <form
              ref={(el) => (fields = el)}
              class="studio-param-form"
              onSubmit={(event) => {
                event.preventDefault();
                if (canReview()) {
                  void review();
                }
              }}
            >
            <For each={e().params} keyed={(p) => p.name}>
              {(param) => (
                <Field
                  label={`${paramLabel(param(), uiLang())}${param().optional ? ` (${ps("common.optional")})` : ""}`}
                  hint={paramHint(param(), uiLang())}
                >
                  <Show
                    when={param().secret}
                    fallback={
                      <input
                        class="settings-input"
                        type="text"
                        autocomplete="off"
                        spellcheck={false}
                        placeholder={param().kind === "path" ? ps("mcp.pathPlaceholder") : ""}
                        value={values()[param().name] ?? ""}
                        aria-invalid={pathProblem(param().name) ? "true" : undefined}
                        onInput={(event) => setValue(param().name, event.currentTarget.value)}
                      />
                    }
                  >
                    <SettingsSecretInput
                      ariaLabel={paramLabel(param(), uiLang())}
                      value={values()[param().name] ?? ""}
                      placeholder={ps("mcp.secretPlaceholder")}
                      visible={shown()[param().name] === true}
                      toggleLabel={shown()[param().name] ? ps("mcp.hide") : ps("mcp.show")}
                      onInput={(v) => setValue(param().name, v)}
                      onToggle={() => setShown((prev) => ({ ...prev, [param().name]: !prev[param().name] }))}
                    />
                  </Show>
                  <Show when={pathProblem(param().name)}>
                    {(why) => <span class="studio-field__error" role="alert">{ps(`mcp.path.${why()}` as StudioKey)}</span>}
                  </Show>
                </Field>
              )}
            </For>
            {/* Enter submits a form only when it has a submit button */}
            <button type="submit" hidden tabindex="-1" aria-hidden="true" />
            </form>
          </Show>
        }
      >
        {(p) => (
          <>
            <ReviewTarget of={p()} runLabel={ps(texts().run)} connectLabel={ps(texts().connect)} />
            <Show when={p().env.length > 0}>
              <div class="studio-env">
                <ReviewLines lines={reviewLines(p().env, [])} />
              </div>
            </Show>
            <Show when={p().replaces}>
              <p class="studio-note studio-warn-text">{ps("mcp.importReplaces")}</p>
            </Show>
            <Show when={missingCommand()}>
              {(cmd) => <ErrorNote message={ps("mcp.missingCommand", { cmd: cmd() })} />}
            </Show>
            <Show when={e().requires.length > 0}>
              <p class="studio-note">{ps("mcp.requires", { list: e().requires.join(", ") })}</p>
            </Show>
            <Show when={p().env.length > 0}>
              <p class="studio-note">{ps("mcp.secretNote")}</p>
            </Show>
          </>
        )}
      </Show>
    </StudioDialog>
  );
}

/** The lists of servers in the paste that are not imported, because another one is read. */
function ImportListsIgnored(props: { of: ParsedImport | null }) {
  return <For each={props.of?.ignoredLists ?? []}>{(list) => <span>{ps("mcp.importListIgnored", list)}</span>}</For>;
}

function ImportDialog(props: {
  gateway: StudioGateway;
  onClose: () => void;
  onDone: (imported: number, failed: number) => void;
}) {
  const gw = props.gateway;
  const [text, setText] = createSignal("");
  const [parsed, setParsed] = createSignal<ParsedImport | null>(null);
  const [entries, setEntries] = createSignal<ImportEntry[] | null>(null);
  const [refused, setRefused] = createSignal<InvalidEntry[]>([]);
  const [selected, setSelected] = createSignal<Record<string, boolean>>({});
  const [error, setError] = createSignal<string | null>(null);
  const [working, setWorking] = createSignal(false);
  // Second, explicit confirm: the exact commands that will run, before anything is imported.
  const [reviewing, setReviewing] = createSignal(false);

  async function preview() {
    setError(null);
    // every entry is checked here first: valid ones go on, invalid ones are listed with a plain reason
    const p = parseMcpImport(text());
    setParsed(p);
    if (p.fatal) {
      setError(ps(`mcp.importFatal.${p.fatal}` as StudioKey));
      return;
    }
    if (p.valid.length === 0) {
      setError(ps("mcp.importNothing"));
      return;
    }
    setWorking(true);
    try {
      const res = await gw.call<{ servers: ImportEntry[]; invalid?: InvalidEntry[] }>("polymind.mcp.importPreview", { json: p.json });
      setRefused(res.invalid ?? []);
      setEntries(res.servers);
      setSelected(Object.fromEntries(res.servers.map((s) => [s.name, true])));
    } catch (err) {
      // a refusal with a code says what is wrong; anything else is a config the server could not read
      setError(serverCodeText(err) ?? ps("mcp.importServerError"));
    } finally {
      setWorking(false);
    }
  }
  const chosen = () => (entries() ?? []).filter((s) => selected()[s.name]);
  const chosenCommands = () => chosen().filter(runsProgram);
  const starting = () => chosen().filter(startsOnImport);
  const texts = createMemo(() => importTexts(chosen()));
  const say = (t: ImportText) => ps(t.key, t.params);
  // Plain flag, not the signal: two clicks in one tick must import once.
  let importing = false;
  async function confirm() {
    if (importing) {
      return;
    }
    importing = true;
    setWorking(true);
    setError(null);
    try {
      const res = await gw.call<{ servers: unknown[]; errors: unknown[] }>("polymind.mcp.import", {
        json: parsed()?.json ?? text(),
        confirmed: true,
        names: chosen().map((s) => s.name),
        confirmedCommands: commandsToConfirm(chosen()),
      });
      props.onDone(res.servers.length, res.errors.length + (parsed()?.invalid.length ?? 0) + refused().length);
    } catch (err) {
      setError(errorMessage(err));
      importing = false;
      setWorking(false);
    }
  }
  // Esc, the backdrop or X used to drop a long paste without asking (S2-157). Ask first when there is text that was
  // not imported. A plain flag: a second Esc while the question is open must not ask twice.
  let asking = false;
  async function requestClose() {
    if (asking) {
      return;
    }
    if (!text().trim()) {
      props.onClose();
      return;
    }
    asking = true;
    try {
      const ok = await showConfirmDialog({
        title: ps("mcp.discardTitle"),
        message: ps("mcp.discardMessage"),
        confirmLabel: ps("mcp.discardConfirm"),
        cancelLabel: ps("common.cancel"),
        danger: true,
      });
      if (ok) {
        props.onClose();
      }
    } finally {
      asking = false;
    }
  }
  let box: HTMLTextAreaElement | undefined;
  async function pasteFromClipboard() {
    try {
      const clip = await navigator.clipboard.readText();
      if (clip) {
        setText(clip);
        setError(null);
      }
    } catch {
      // clipboard access denied: say so, the user can still paste into the box
      setError(ps("mcp.pasteDenied"));
    }
  }
  return (
    <StudioDialog
      label={ps("mcp.importTitle")}
      description={ps("mcp.importLead")}
      width={620}
      busy={working()}
      onClose={() => void requestClose()}
      initialFocus={() => box ?? null}
      footer={
        <>
          <Show when={entries()}>
            <button type="button" class="btn" disabled={working()} onClick={() => (reviewing() ? setReviewing(false) : setEntries(null))}>
              {ps("mcp.back")}
            </button>
          </Show>
          <button type="button" class="btn" disabled={working()} onClick={() => void requestClose()}>
            {ps("common.cancel")}
          </button>
          <Show
            when={entries()}
            fallback={
              <button
                type="button"
                class="btn primary"
                disabled={working() || !text().trim()}
                onClick={() => void preview()}
              >
                {ps("mcp.importPreview")}
              </button>
            }
          >
            <button
              type="button"
              class="btn primary"
              disabled={working() || chosen().length === 0}
              onClick={() => (chosenCommands().length > 0 && !reviewing() ? setReviewing(true) : void confirm())}
            >
              {chosenCommands().length > 0 && !reviewing() ? ps("mcp.importReview") : say(texts().button)}
            </button>
          </Show>
        </>
      }
    >
      <ErrorNote message={error()} />
      <Show
        when={entries()}
        fallback={
          <>
            <textarea
              ref={(el) => (box = el)}
              class="settings-input studio-textarea"
              aria-label={ps("mcp.importTitle")}
              spellcheck={false}
              placeholder={ps("mcp.importPlaceholder")}
              value={text()}
              onInput={(event) => {
                setText(event.currentTarget.value);
                setParsed(null);
              }}
            />
            <Show when={parsed() && parsed()!.valid.length === 0 && parsed()!.invalid.length > 0}>
              <div class="studio-import-skipped" role="status">
                <ImportListsIgnored of={parsed()} />
                <ul>
                  <For each={parsed()?.invalid ?? []}>
                    {(issue) => (
                      <li>
                        <strong class="studio-isolate">{visibleText(issue.name) || "—"}</strong> {ps(`mcp.issue.${issue.reason}` as StudioKey)}
                      </li>
                    )}
                  </For>
                </ul>
              </div>
            </Show>
            <Show when={typeof navigator !== "undefined" && Boolean(navigator.clipboard?.readText)}>
              <div>
                <button type="button" class="btn btn--sm" onClick={() => void pasteFromClipboard()}>
                  <Icon name="copy" />
                  {ps("mcp.importPaste")}
                </button>
              </div>
            </Show>
          </>
        }
      >
        {(list) => (
          <Show
            when={!reviewing()}
            fallback={
              <div class="studio-import-warn" role="alert" data-testid="mcp-import-review">
                <strong>{say(texts().title)}</strong>
                <span>{say(texts().lead)}</span>
                <span data-testid="mcp-review-secrets-note">{ps("mcp.reviewShowsSecrets")}</span>
                <ul class="studio-env">
                  <For each={chosenCommands()}>{(s) => <ImportReviewItem of={s} />}</For>
                  <For each={chosen().filter((s) => !runsProgram(s))}>{(s) => <ImportReviewItem of={s} />}</For>
                </ul>
              </div>
            }
          >
          <>
            <Show when={texts().warn}>
              {(warn) => (
                <div class="studio-import-warn" role="alert">
                  <strong>{ps("mcp.importWarnTitle")}</strong>
                  <span>{say(warn())}</span>
                  <ul class="studio-env">
                    <For each={starting()}>
                      {(s) => (
                        <li>
                          <strong class="studio-isolate">{shownName(s)}</strong>: <span class="studio-isolate">{visibleText(s.commandLine)}</span>
                        </li>
                      )}
                    </For>
                  </ul>
                </div>
              )}
            </Show>
            <Show when={(parsed()?.ignoredLists.length ?? 0) > 0}>
              <div class="studio-import-skipped" role="status">
                <ImportListsIgnored of={parsed()} />
              </div>
            </Show>
            <Show when={(parsed()?.invalid.length ?? 0) + refused().length > 0}>
              <div class="studio-import-skipped" role="status">
                <span>{ps("mcp.importSkipped", { n: (parsed()?.invalid.length ?? 0) + refused().length })}</span>
                <ul>
                  <For each={refused()}>{(r) => <li class="studio-isolate">{visibleText(r.message)}</li>}</For>
                  <For each={parsed()?.invalid ?? []}>
                    {(issue) => (
                      <li>
                        <strong class="studio-isolate">{visibleText(issue.name) || "—"}</strong> {ps(`mcp.issue.${issue.reason}` as StudioKey)}
                      </li>
                    )}
                  </For>
                </ul>
              </div>
            </Show>
            {/* the list shows the values too, and addresses alone are imported from here, without the review step */}
            <p class="studio-note" data-testid="mcp-import-secrets-note">{ps("mcp.importShowsSecrets")}</p>
            <div class="settings-group">
              <For each={list()} keyed={(s) => s.name}>
                {(s) => (
                  <label class="settings-row studio-import-row">
                    <input
                      type="checkbox"
                      checked={selected()[s().name] === true}
                      onChange={(event) =>
                        setSelected((prev) => ({ ...prev, [s().name]: event.currentTarget.checked }))
                      }
                    />
                    <span class="settings-row__text">
                      <span class="settings-row__title">
                        <span class="studio-isolate">{shownName(s())}</span>
                        <span class="studio-badges">
                          <Badge kind={s().replaces ? "warn" : "ok"}>
                            {s().replaces ? ps("mcp.importReplaces") : ps("mcp.importNew")}
                          </Badge>
                          <Show when={!s().enabled}>
                            <Badge>{ps("mcp.disabledImport")}</Badge>
                          </Show>
                        </span>
                      </span>
                      <Show
                        when={runsProgram(s())}
                        fallback={
                          <span class="settings-row__desc">{ps("mcp.importRemoteLine", { url: visibleText(s().commandLine) })}</span>
                        }
                      >
                        <code class="settings-row__desc studio-isolate">{visibleText(s().commandLine)}</code>
                        <ImportAddress of={s()} />
                        <Show when={s().commandAvailable === false}>
                          <span class="settings-row__desc studio-warn-text">
                            {ps("mcp.missingCommand", { cmd: firstCommandWord(s().commandLine) })}
                          </span>
                        </Show>
                      </Show>
                      <Show when={(s().ignoredAutoApprove ?? []).length > 0}>
                        <span class="settings-row__desc">
                          {ps("mcp.importAutoIgnored", { tools: (s().ignoredAutoApprove ?? []).map(visibleText).join(", ") })}
                        </span>
                      </Show>
                      <ImportIgnored of={s()} />
                      <Show when={s().timeoutSecs}>
                        {(n) => <span class="settings-row__desc">{ps("mcp.importTimeout", { n: n() })}</span>}
                      </Show>
                      <ImportEnv of={s()} />
                      <ImportOff of={s()} />
                    </span>
                  </label>
                )}
              </For>
            </div>
          </>
          </Show>
        )}
      </Show>
    </StudioDialog>
  );
}
