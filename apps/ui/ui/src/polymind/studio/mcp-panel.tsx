// POLYMIND: Studio > Tools. Installed MCP servers, the 52-entry marketplace, JSON import.
import { createEffect, createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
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
import { showToast } from "../../lib/toast.ts";
import { errorMessage, type StudioGateway } from "./api.ts";
import { ps, type StudioKey } from "./i18n.ts";
import { Badge, Code, ErrorNote, Field, SearchField, StudioDialog } from "./ui.tsx";

type McpTool = { name: string; description: string; autoApprove: boolean };
type McpServer = {
  name: string;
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
  free: boolean;
  requiresKey: string | null;
  license: string | null;
  homepage: string | null;
  requires: string[];
  tags: string[];
  transport: string;
  params: CatalogParam[];
  installed: boolean;
};
type InstallPreview = {
  name: string;
  transport: string;
  commandLine: string;
  url: string | null;
  env: { kind: string; key: string; value: string; masked: boolean }[];
  requires: string[];
  commandAvailable: boolean | null;
};
type ImportEntry = {
  name: string;
  transport: string;
  commandLine: string;
  enabled: boolean;
  replaces: boolean;
  commandAvailable: boolean | null;
  envKeys: string[];
  headerKeys: string[];
};

const STATE_KIND = {
  running: "ok",
  starting: "running",
  error: "danger",
  stopped: "muted",
  disabled: "muted",
} as const;

export function McpPanel(props: { gateway: StudioGateway }) {
  const gw = props.gateway;
  const [view, setView] = createSignal<"installed" | "market">("installed");
  const [servers, setServers] = createSignal<McpServer[] | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [catalog, setCatalog] = createSignal<CatalogEntry[]>([]);
  const [categories, setCategories] = createSignal<string[]>([]);
  const [open, setOpen] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal<string | null>(null);
  const [installing, setInstalling] = createSignal<CatalogEntry | null>(null);
  const [importing, setImporting] = createSignal(false);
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
    } catch (e) {
      setError(errorMessage(e));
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
      timer = setTimeout(() => void reload(), 250);
    }
  });
  onSettled(() => () => clearTimeout(timer));

  async function run(name: string, label: string, fn: () => Promise<unknown>) {
    setBusy(name);
    try {
      await fn();
      await reload();
      await loadCatalog();
    } catch (e) {
      showToast({ message: ps("common.failed", { message: errorMessage(e) }), severity: "error" });
    } finally {
      setBusy(null);
    }
    void label;
  }

  const toggle = (s: McpServer, enabled: boolean) =>
    run(s.name, "toggle", () => gw.call("polymind.mcp.setEnabled", { name: s.name, enabled }));
  const restart = (s: McpServer) =>
    run(s.name, "restart", () => gw.call("polymind.mcp.restart", { name: s.name }));
  const approveChanged = (s: McpServer) =>
    run(s.name, "approve", () => gw.call("polymind.mcp.approveChanged", { name: s.name }));
  const setAuto = (s: McpServer, tool: string, on: boolean) => {
    const set = new Set(s.tools.filter((t) => t.autoApprove).map((t) => t.name));
    if (on) {
      set.add(tool);
    } else {
      set.delete(tool);
    }
    return run(s.name, "auto", () =>
      gw.call("polymind.mcp.setAutoApprove", { name: s.name, tools: [...set] }),
    );
  };
  async function remove(s: McpServer) {
    const ok = await showConfirmDialog({
      title: ps("mcp.removeTitle", { name: s.name }),
      message: ps("mcp.removeMessage"),
      confirmLabel: ps("common.remove"),
      danger: true,
    });
    if (ok) {
      await run(s.name, "remove", () => gw.call("polymind.mcp.delete", { name: s.name }));
    }
  }

  const filtered = createMemo(() => {
    const q = query().trim().toLowerCase();
    const cat = category();
    return catalog().filter(
      (e) =>
        (cat === "all" || e.category === cat) &&
        (!q ||
          [e.name, e.id, e.description, e.category, ...e.tags, e.replaces ?? ""].some((x) =>
            x.toLowerCase().includes(q),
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
          <SearchField label={ps("mcp.searchPlaceholder")} value={query()} onInput={setQuery} />
          <select
            class="settings-select settings-input"
            aria-label={ps("mcp.category.all")}
            value={category()}
            onChange={(event) => setCategory(event.currentTarget.value)}
          >
            <option value="all">{ps("mcp.category.all")}</option>
            <For each={categories()}>{(c) => <option value={c}>{c}</option>}</For>
          </select>
        </Show>
        <span class="studio-toolbar__fill" />
        <button type="button" class="btn btn--sm" onClick={() => setImporting(true)}>
          <Icon name="download" />
          {ps("mcp.import")}
        </button>
      </div>
      <ErrorNote message={error()} onRetry={() => void reload()} />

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
                      busy={busy() === server().name}
                      onToggleOpen={() => setOpen(open() === server().name ? null : server().name)}
                      onToggle={(on) => void toggle(server(), on)}
                      onRestart={() => void restart(server())}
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
      <Show when={importing()}>
        <ImportDialog
          gateway={gw}
          onClose={() => setImporting(false)}
          onDone={(n, failed) => {
            setImporting(false);
            setView("installed");
            showToast({
              message: failed > 0 ? ps("mcp.importFailed", { n: failed }) : ps("mcp.importDone", { n }),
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

function ServerRow(props: {
  server: McpServer;
  open: boolean;
  busy: boolean;
  onToggleOpen: () => void;
  onToggle: (enabled: boolean) => void;
  onRestart: () => void;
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
      s().envKeys.length ? ps("mcp.env", { keys: s().envKeys.join(", ") }) : null,
      s().headerKeys.length ? ps("mcp.headers", { keys: s().headerKeys.join(", ") }) : null,
    ]
      .filter(Boolean)
      .join(" · ");
  const detailId = () => `studio-mcp-${s().name.replace(/[^a-z0-9-]/giu, "-")}`;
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
          onClick={() => props.onToggleOpen()}
        >
          <span class="mcp-server-row__name">{s().name}</span>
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
          <span class="mcp-server-row__target" title={s().commandLine}>
            {s().commandLine}
          </span>
          <Icon name="chevronDown" class="mcp-server-row__chevron" />
        </button>
        <Switch
          ariaLabel={s().name}
          checked={s().enabled}
          saving={props.busy}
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
                <Code>{message()}</Code>
              </div>
            )}
          </Show>
          <Show when={s().stderrTail.length > 0}>
            <div>
              <p class="mcp-server-row__label">{ps("mcp.logs")}</p>
              <div class="studio-logs">
                <Code>{s().stderrTail.join("\n")}</Code>
              </div>
            </div>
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
          <div>
            <p class="mcp-server-row__label">
              {ps("mcp.toolsHeading")} · {ps("mcp.autoApprove")}
            </p>
            <Show
              when={s().tools.length > 0}
              fallback={<span class="settings-row__desc">{ps("mcp.noTools")}</span>}
            >
              <ul class="mcp-server-tools__list">
                <For each={s().tools} keyed={(t) => t.name}>
                  {(tool) => (
                    <li class="studio-tool">
                      <span class="studio-tool__text">
                        <span class="studio-tool__name">{tool().name}</span>
                        <Show when={tool().description}>
                          <span class="studio-tool__desc">{tool().description}</span>
                        </Show>
                      </span>
                      <Switch
                        size="sm"
                        ariaLabel={`${ps("mcp.autoApprove")}: ${tool().name}`}
                        checked={tool().autoApprove}
                        saving={props.busy}
                        onChange={(on) => {
                          props.onAuto(tool().name, on);
                          return false;
                        }}
                      />
                    </li>
                  )}
                </For>
              </ul>
              <span class="settings-row__desc">{ps("mcp.autoApproveHint")}</span>
            </Show>
          </div>
          <div class="mcp-server-row__footer studio-row-actions">
            <button
              type="button"
              class="btn btn--sm"
              disabled={props.busy || !s().enabled}
              onClick={() => props.onRestart()}
            >
              <Icon name="refresh" />
              {props.busy ? ps("mcp.restarting") : ps("mcp.restart")}
            </button>
            <button
              type="button"
              class="btn btn--sm btn--ghost danger"
              disabled={props.busy}
              onClick={() => props.onRemove()}
            >
              {ps("common.remove")}
            </button>
            <CopyButton text={s().commandLine} idleLabel={ps("common.copy")} iconFeedback />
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
          {e().name}
          <span class="studio-badges">
            <Show when={e().free}>
              <Badge kind="free">{ps("mcp.badge.free")}</Badge>
            </Show>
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
          {e().description}
          <Show when={e().replaces}>
            {" "}
            <em>{ps("mcp.replaces", { name: e().replaces ?? "" })}</em>
          </Show>
          <Show when={e().requires.length > 0}>
            {" "}
            · {ps("mcp.requires", { list: e().requires.join(", ") })}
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
  if (e().params.length === 0) {
    void review();
  }
  async function install() {
    const p = preview();
    if (!p) {
      return;
    }
    setWorking(true);
    setError(null);
    try {
      await gw.call("polymind.mcp.install", {
        catalogId: e().id,
        params: values(),
        confirmed: true,
        confirmedCommand: p.commandLine,
      });
      props.onInstalled(e().id);
    } catch (err) {
      setError(errorMessage(err));
      setWorking(false);
    }
  }
  const missingRequired = () =>
    e().params.some((p) => !p.optional && !(values()[p.name] ?? "").trim());
  const setValue = (name: string, v: string) => setValues((prev) => ({ ...prev, [name]: v }));
  const missingCommand = () => {
    const p = preview();
    return p && p.commandAvailable === false ? p.commandLine.split(" ")[0]!.replace(/"/g, "") : null;
  };

  return (
    <StudioDialog
      label={ps("mcp.installTitle", { name: e().name })}
      description={preview() ? ps("mcp.installLead") : e().params.length ? ps("mcp.installFill") : undefined}
      busy={working()}
      onClose={props.onClose}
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
                disabled={working() || missingRequired()}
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
              {ps("mcp.confirmInstall")}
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
            <For each={e().params} keyed={(p) => p.name}>
              {(param) => (
                <Field
                  label={`${param().name}${param().optional ? ` (${ps("common.optional")})` : ""}`}
                  hint={param().description}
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
                        onInput={(event) => setValue(param().name, event.currentTarget.value)}
                      />
                    }
                  >
                    <SettingsSecretInput
                      ariaLabel={param().name}
                      value={values()[param().name] ?? ""}
                      placeholder={ps("mcp.secretPlaceholder")}
                      visible={shown()[param().name] === true}
                      toggleLabel={shown()[param().name] ? ps("mcp.hide") : ps("mcp.show")}
                      onInput={(v) => setValue(param().name, v)}
                      onToggle={() => setShown((prev) => ({ ...prev, [param().name]: !prev[param().name] }))}
                    />
                  </Show>
                </Field>
              )}
            </For>
          </Show>
        }
      >
        {(p) => (
          <>
            <div>
              <p class="mcp-server-row__label">
                {p().transport === "stdio" ? ps("mcp.willRun") : ps("mcp.willConnect")}
              </p>
              <Code label={ps("mcp.command")}>{p().commandLine}</Code>
            </div>
            <Show when={p().env.length > 0}>
              <ul class="studio-env">
                <For each={p().env}>
                  {(row) => (
                    <li>
                      {row.key}={row.value}
                    </li>
                  )}
                </For>
              </ul>
            </Show>
            <Show when={missingCommand()}>
              {(cmd) => <ErrorNote message={ps("mcp.missingCommand", { cmd: cmd() })} />}
            </Show>
            <Show when={e().requires.length > 0}>
              <p class="studio-note">{ps("mcp.requires", { list: e().requires.join(", ") })}</p>
            </Show>
            <Show when={p().env.some((r) => r.masked)}>
              <p class="studio-note">{ps("mcp.secretNote")}</p>
            </Show>
          </>
        )}
      </Show>
    </StudioDialog>
  );
}

function ImportDialog(props: {
  gateway: StudioGateway;
  onClose: () => void;
  onDone: (imported: number, failed: number) => void;
}) {
  const gw = props.gateway;
  const [text, setText] = createSignal("");
  const [entries, setEntries] = createSignal<ImportEntry[] | null>(null);
  const [selected, setSelected] = createSignal<Record<string, boolean>>({});
  const [error, setError] = createSignal<string | null>(null);
  const [working, setWorking] = createSignal(false);

  async function preview() {
    setWorking(true);
    setError(null);
    try {
      const res = await gw.call<{ servers: ImportEntry[] }>("polymind.mcp.importPreview", { json: text() });
      setEntries(res.servers);
      setSelected(Object.fromEntries(res.servers.map((s) => [s.name, true])));
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setWorking(false);
    }
  }
  const chosen = () => (entries() ?? []).filter((s) => selected()[s.name]);
  async function confirm() {
    setWorking(true);
    setError(null);
    try {
      const res = await gw.call<{ servers: unknown[]; errors: unknown[] }>("polymind.mcp.import", {
        json: text(),
        confirmed: true,
        names: chosen().map((s) => s.name),
      });
      props.onDone(res.servers.length, res.errors.length);
    } catch (err) {
      setError(errorMessage(err));
      setWorking(false);
    }
  }
  return (
    <StudioDialog
      label={ps("mcp.importTitle")}
      description={ps("mcp.importLead")}
      width={620}
      busy={working()}
      onClose={props.onClose}
      footer={
        <>
          <Show when={entries()}>
            <button type="button" class="btn" disabled={working()} onClick={() => setEntries(null)}>
              {ps("mcp.back")}
            </button>
          </Show>
          <button type="button" class="btn" disabled={working()} onClick={props.onClose}>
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
              onClick={() => void confirm()}
            >
              {ps("mcp.importConfirm", { n: chosen().length })}
            </button>
          </Show>
        </>
      }
    >
      <ErrorNote message={error()} />
      <Show
        when={entries()}
        fallback={
          <textarea
            class="settings-input studio-textarea"
            aria-label={ps("mcp.importTitle")}
            spellcheck={false}
            placeholder={ps("mcp.importPlaceholder")}
            value={text()}
            onInput={(event) => setText(event.currentTarget.value)}
          />
        }
      >
        {(list) => (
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
                      {s().name}
                      <span class="studio-badges">
                        <Badge kind={s().replaces ? "warn" : "ok"}>
                          {s().replaces ? ps("mcp.importReplaces") : ps("mcp.importNew")}
                        </Badge>
                        <Show when={!s().enabled}>
                          <Badge>{ps("mcp.disabledImport")}</Badge>
                        </Show>
                      </span>
                    </span>
                    <code class="settings-row__desc">{s().commandLine}</code>
                    <Show when={s().envKeys.length + s().headerKeys.length > 0}>
                      <span class="settings-row__desc">
                        {s().envKeys.length
                          ? ps("mcp.env", { keys: s().envKeys.join(", ") })
                          : ps("mcp.headers", { keys: s().headerKeys.join(", ") })}
                      </span>
                    </Show>
                  </span>
                </label>
              )}
            </For>
          </div>
        )}
      </Show>
    </StudioDialog>
  );
}
