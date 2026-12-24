// POLYMIND: Settings > Skills & plugins. Import a plugin / skill / marketplace from a folder or git URL, installed plugins
// (switch, remove, review their MCP servers), the catalog of bundled collections, and added marketplaces.
import { visibleText } from "../common/visible-text.ts";
import { commandsToConfirm, firstCommandWord, reviewLines, runsProgram } from "../studio/mcp-logic.ts";
import { createEffect, createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { Checkbox } from "../../components/solid/checkbox.tsx";
import {
  RetryAction,
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsPageHeader,
  SettingsRow,
  SettingsSection,
  SettingsToggleRow,
  SettingsUnavailable,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { registerRouteSubtitlesEnglish } from "../../i18n/locales/en-route-subtitles.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { t } from "../../lib/reactive/i18n.ts";
import {
  addMarketplace,
  advertised,
  bindApp,
  collections,
  dirs,
  errorText,
  fail,
  importFrom,
  installRef,
  load,
  loadError,
  loading,
  markets,
  mcpImport,
  mcpPreview,
  METHOD,
  notice,
  plugins,
  removeMarketplace,
  say,
  setNotice,
  setPluginEnabled,
  setSkillEnabled,
  skills,
  uninstallPlugin,
  type CatalogEntry,
  type McpServerPreview,
  type PluginView,
  type SkillView,
} from "./store.ts";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { serverDetailCode } from "../common/server-errors.ts";
import { catalogMatches, githubShorthandUrl, installFacts, installNotes, installOrReplace, looksLikeGitSource, reviewButton, savedSwitchedOff, serversLeftText, transportBadge, unsupportedGitSource } from "./logic.ts";
import { ps } from "../studio/i18n.ts";
import { tl } from "./strings.ts";
import "./skills.css";

registerRouteSubtitlesEnglish();

const PAGE_SIZE = 24;

const skillsText = (n: number) => (n === 1 ? tl("skillsOne") : tl("skillsMany", { n }));
const commandsText = (n: number) => (n === 1 ? tl("commandsOne") : tl("commandsMany", { n }));
const mcpText = (n: number) => (n === 1 ? tl("mcpOne") : tl("mcpMany", { n }));
const pluginsText = (n: number) => (n === 1 ? tl("mkPluginsOne") : tl("mkPlugins", { n }));
/** "3 skills · 1 command" (plus the MCP server count when there is one). */
function countsText(s: number, c: number, m = 0): string {
  return [skillsText(s), commandsText(c), ...(m > 0 ? [mcpText(m)] : [])].join(" · ");
}

/** The "installed" message, with the MCP / hooks notes in the UI language. */
function installedMessage(plugin: PluginView): string {
  const notes = installNotes(plugin);
  const parts = [tl("impDone", { name: plugin.name, what: `${skillsText(plugin.skills)}, ${commandsText(plugin.commands)}` })];
  if (notes.mcpServers.length > 0) {
    const list = notes.mcpServers.join(", ");
    parts.push(notes.mcpServers.length === 1 ? tl("impMcpOne", { list }) : tl("impMcp", { n: notes.mcpServers.length, list }));
  }
  if (notes.hooksIgnored) {
    parts.push(tl("impHooks"));
  }
  return parts.join(" ");
}

/** Asked when a plugin of the same name is installed from another source. */
const askReplace = (name: string | null) =>
  showConfirmDialog({
    title: tl("replaceTitle"),
    message: name ? tl("replaceMessage", { name: visibleText(name) }) : tl("replaceMessageUnnamed"),
    confirmLabel: tl("replaceButton"),
    danger: true,
  });

function originLabel(origin: string): string {
  return origin === "bundled" ? tl("fromBundled") : origin === "git" ? tl("originGit") : origin === "folder" ? tl("originFolder") : origin;
}

export function SkillPacksPage() {
  const app = useApplication();
  bindApp(app);
  const connected = () => app.gateway.snapshot.phase === "connected";
  let noticeBox: HTMLDivElement | undefined;
  // errors of actions far down the page (catalog install, marketplace removal) are shown at the top: bring them into
  // view (a success already shows in place, e.g. the "Installed" badge)
  createEffect(
    () => notice(),
    (n) => {
      if (n?.tone === "danger" && noticeBox && typeof noticeBox.scrollIntoView === "function") {
        setTimeout(() => noticeBox?.scrollIntoView({ block: "nearest" }), 0);
      }
    },
  );
// Re-run when the gateway `hello` lands: a deep link / reload renders before it arrives.
  createEffect(
    () => advertised(METHOD.list),
    (ok) => {
      if (ok) {
        void load();
      }
    },
  );
  return (
    <div class="pm-skills-page">
      <SettingsPageHeader title={t("tabs.skillPacks")} subtitle={t("subtitles.skillPacks")} />
      <SettingsWorkspace>
        <Show
          when={advertised(METHOD.list)}
          fallback={<SettingsUnavailable message={connected() ? tl("unavailable") : tl("connecting")} />}
        >
          <div class="pm-skills-stack">
            <p class="pm-skills-hint">{tl("intro")}</p>
            <div ref={(el) => (noticeBox = el)} aria-live="polite">
              <Show when={notice()}>
                {(n) => (
                  <InlineAlert tone={n().tone} onDismiss={() => setNotice(null)} dismissLabel={tl("close")}>
                    {n().text}
                  </InlineAlert>
                )}
              </Show>
            </div>
            <Show when={loadError()}>
              {(e) => (
                <InlineAlert tone="danger" action={<RetryAction onRetry={() => void load()} label={tl("retry")} />}>
                  {e()}
                </InlineAlert>
              )}
            </Show>
            <Show
              when={plugins() !== null}
              fallback={
                <Show when={connected()} fallback={<SettingsEmpty message={tl("notConnected")} />}>
                  <Show when={!loadError()}>
                    <SettingsLoadingSkeleton rows={5} label={tl("loading")} />
                  </Show>
                </Show>
              }
            >
              <ImportSection />
              <InstalledSection />
              <OwnSkillsSection />
              <CatalogSection />
              <MarketsSection />
              <DirsSection />
            </Show>
          </div>
        </Show>
      </SettingsWorkspace>
    </div>
  );
}

// ------------------------------------------------------------------ import

function ImportSection() {
  const [value, setValue] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  // plain flag: a second Enter in the same tick still reads the old `busy` signal
  let inFlight = false;
  const submit = async (event: Event) => {
    event.preventDefault();
    const v = value().trim();
    if (!v || inFlight) {
      return;
    }
    if (unsupportedGitSource(v)) {
      say("danger", tl("impOnlyHttps"));
      return;
    }
    inFlight = true;
    const github = githubShorthandUrl(v);
    const ok = await showConfirmDialog({
      title: tl("cfImportTitle"),
      message: tl("cfImportLead"),
      details: () => (
        <>
          <code>{v}</code>
          <Show when={github}>{(url) => <p>{tl("cfImportGithub", { url: url() })}</p>}</Show>
        </>
      ),
      confirmLabel: tl("impButton"),
    });
    if (!ok) {
      inFlight = false;
      return;
    }
    setBusy(true);
    try {
      const looksLikeUrl = looksLikeGitSource(v);
      const res = await installOrReplace((replace) => importFrom(looksLikeUrl ? { url: v } : { path: v }, replace), askReplace);
      if (!res) {
        return;
      }
      if (res.kind === "marketplace") {
        say("success", tl("impMarket", { name: res.name, n: res.plugins }));
      } else {
        say("success", installedMessage(res.plugin));
      }
      setValue("");
      await load(true);
    } catch (e) {
      fail(e);
    } finally {
      inFlight = false;
      setBusy(false);
    }
  };
  return (
    <SettingsSection title={tl("impTitle")} description={tl("impDesc")}>
      <form class="pm-skills-form" onSubmit={(e) => void submit(e)} autocomplete="off">
        <input
          class="settings-input"
          aria-label={tl("impTitle")}
          placeholder={tl("impPlaceholder")}
          spellcheck={false}
          value={value()}
          disabled={busy()}
          onInput={(e) => setValue(e.currentTarget.value)}
        />
        <button type="submit" class="btn primary" disabled={busy() || value().trim() === ""}>
          {busy() ? tl("impBusy") : tl("impButton")}
        </button>
      </form>
    </SettingsSection>
  );
}

// ------------------------------------------------------------------ installed

function sourceLabel(p: PluginView): string {
  return p.source.startsWith("catalog:") ? tl("sourceCatalog") : p.source.startsWith("git:") ? tl("sourceGit") : tl("sourceFolder");
}

function InstalledSection() {
  const [reviewing, setReviewing] = createSignal<string | null>(null);
  const total = createMemo(() => skills().filter((s) => s.enabled).length);
  return (
    <SettingsSection
      title={tl("instTitle")}
      description={`${tl("instDesc")} ${total() === 1 ? tl("skillTotalOne") : tl("skillTotal", { n: total() })}`}
    >
      <Show when={(plugins() ?? []).length > 0} fallback={<SettingsEmpty message={tl("instEmpty")} />}>
        <div role="list">
          <For each={plugins() ?? []} keyed={(p) => p.name}>
            {(p) => {
              let toggle: HTMLInputElement | undefined;
              return (
              <div class="pm-skills-item" role="listitem">
                <SettingsToggleRow
                  title={
                    <span class="pm-skills-title">
                      {p().name}
                      <Show when={p().version}>{(v) => <span class="pm-skills-badge">{v()}</span>}</Show>
                    </span>
                  }
                  ariaLabel={p().name}
                  description={
                    <>
                      <span>{p().description}</span>
                      <span class="pm-skills-meta">
                        <span>
                          {countsText(p().skills, p().commands, p().mcpServers.length)}
                        </span>
                        <span>{sourceLabel(p())}</span>
                        <Show when={p().hooksIgnored.length > 0}>
                          <span>{tl("impHooks")}</span>
                        </Show>
                      </span>
                    </>
                  }
                  checked={p().enabled}
                  inputRef={(el) => (toggle = el)}
                  actions={
                    <>
                      <Show when={p().mcpServers.length > 0}>
                        <button type="button" class="btn btn--sm" aria-expanded={reviewing() === p().name ? "true" : "false"} onClick={() => setReviewing(reviewing() === p().name ? null : p().name)}>
                          {tl("mcpReview")}
                        </button>
                      </Show>
                      <RemoveButton name={p().name} servers={p().mcpImported} />
                    </>
                  }
                  onChange={(v) => {
                    void setPluginEnabled(p().name, v)
                      .catch((e) => {
                        // the saved value did not change, so the switch would not redraw by itself
                        if (toggle) {
                          toggle.checked = !v;
                        }
                        fail(e);
                      })
                      .finally(() => load(true));
                  }}
                />
                <Show when={reviewing() === p().name}>
                  <McpReview plugin={p().name} onClose={() => setReviewing(null)} />
                </Show>
              </div>
              );
            }}
          </For>
        </div>
      </Show>
    </SettingsSection>
  );
}

function RemoveButton(props: { name: string; servers: readonly string[] }) {
  const [busy, setBusy] = createSignal(false);
  const names = (list: readonly string[]) => list.map(visibleText).join(", ");
  return (
    <button
      type="button"
      class="btn btn--sm btn--ghost"
      disabled={busy()}
      onClick={async () => {
        const { name, servers } = props;
        let removeServers = false;
        const ok = await showConfirmDialog({
          title: tl("uninstall"),
          message: tl("uninstallConfirm", { name }),
          ...(servers.length > 0
            ? {
                details: () => (
                  <label class="pm-skills-check">
                    <Checkbox onChange={(e) => (removeServers = e.currentTarget.checked)} />
                    <span class="pm-skills-isolate">{tl("uninstallServers", { list: names(servers) })}</span>
                  </label>
                ),
              }
            : {}),
          confirmLabel: tl("uninstall"),
          danger: true,
        });
        if (!ok) {
          return;
        }
        setBusy(true);
        void uninstallPlugin(name, removeServers)
          .then((res) => {
            const left = res?.mcpServersLeft ?? [];
            // "info" stays until it is closed: servers that can still run must not scroll by in a 5 second message
            const stay = serversLeftText(left, removeServers);
            say(stay ? "info" : "success", [tl("removed", { name }), ...(stay ? [tl(stay, { list: names(left) })] : [])].join(" "));
            return load(true);
          })
          .catch(fail)
          .finally(() => setBusy(false));
      }}
    >
      {tl("uninstall")}
    </button>
  );
}

function McpReview(props: { plugin: string; onClose: () => void }) {
  const [servers, setServers] = createSignal<McpServerPreview[] | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [picked, setPicked] = createSignal<Set<string>>(new Set());
  const [busy, setBusy] = createSignal(false);
  const preview = () =>
    mcpPreview(props.plugin)
      .then((r) => setServers(r.servers))
      .catch((e) => setError(errorText(e)));
  onSettled(() => {
    void preview();
    return undefined;
  });
  const toggle = (name: string, on: boolean) => {
    const next = new Set(picked());
    if (on) {
      next.add(name);
    } else {
      next.delete(name);
    }
    setPicked(next);
  };
  const button = createMemo(() => reviewButton(servers() ?? [], picked()));
  let inFlight = false;
  const run = async () => {
    if (inFlight) {
      return;
    }
    inFlight = true;
    setBusy(true);
    try {
      const res = await mcpImport(
        props.plugin,
        [...picked()],
        commandsToConfirm((servers() ?? []).filter((s) => picked().has(s.name))),
      );
      const failures = res.errors.map((e) => `${visibleText(e.name)}: ${e.message}`).concat(res.servers.filter((s) => s.error).map((s) => `${visibleText(s.name)}: ${s.error}`));
      const n = res.servers.length;
      say(failures.length > 0 ? "danger" : "success", failures.length > 0 ? failures.join("; ") : n === 1 ? tl("mcpResultOne") : tl("mcpResult", { n }));
      await load(true);
      props.onClose();
    } catch (e) {
      if (serverDetailCode(e) === "commands_changed") {
        // what was picked is not what the file says now: show the new commands and pick again
        setPicked(new Set<string>());
        await preview();
        say("danger", tl("mcpChanged"));
      } else {
        fail(e);
      }
    } finally {
      inFlight = false;
      setBusy(false);
    }
  };
  return (
    <div class="pm-skills-panel">
      <p class="pm-skills-hint">{tl("mcpIntro")}</p>
      <p class="pm-skills-hint" data-testid="mcp-review-secrets-note">{tl("mcpShowsSecrets")}</p>
      <Show when={error()}>{(e) => <InlineAlert tone="danger">{e()}</InlineAlert>}</Show>
      <Show when={servers()} fallback={<SettingsLoadingSkeleton rows={2} />}>
        {(list) => (
          <>
            <For each={list()} keyed={(s) => s.name}>
              {(s) => (
                <label class="pm-skills-check">
                  <Checkbox checked={picked().has(s().name)} disabled={s().exists || s().problem !== null || busy()} onChange={(e) => toggle(s().name, e.currentTarget.checked)} />
                  <span>
                    <strong class="pm-skills-isolate">{visibleText(s().name)}</strong>
                    <Show when={transportBadge(s())}>{(kind) => <>{" "}<span class="pm-skills-badge">{kind()}</span></>}</Show>
                    <Show when={s().exists}>
                      <span class="pm-skills-hint"> · {s().imported ? tl("mcpImported") : tl("mcpExists")}</span>
                    </Show>
                    <Show
                      when={s().problem === null}
                      fallback={<span class="pm-skills-hint pm-skills-block">{(s().problemCode === "server_no_command_or_url" || s().problem?.includes("`url`")) ? tl("mcpNeedsSetup") : tl("mcpProblem", { why: visibleText(s().problem ?? "") })}</span>}
                    >
                      <span class="pm-skills-code pm-skills-block pm-skills-isolate">{visibleText(s().commandLine)}</span>
                      <Show when={runsProgram(s()) && s().url}>
                        {(url) => <span class="pm-skills-hint pm-skills-block pm-skills-isolate">{tl("mcpConnects", { url: visibleText(url()) })}</span>}
                      </Show>
                      <Show when={s().commandAvailable === false}>
                        <span class="pm-skills-hint pm-skills-block">{tl("mcpMissing", { cmd: visibleText(firstCommandWord(s().commandLine)) })}</span>
                      </Show>
                      <Show when={s().keys.length > 0}>
                        <span class="pm-skills-hint pm-skills-block">
                          {tl(s().transport === "stdio" ? "mcpEnv" : "mcpHeaders")}
                          <For each={reviewLines(s().env, s().keys)}>
                            {/* where a long value wraps, the next line is set in, so it is not read as another variable */}
                            {(line) => (
                              <span class="pm-skills-block pm-skills-isolate" style={{ "padding-inline-start": "2em", "text-indent": "-2em", "overflow-wrap": "anywhere" }}>
                                {line}
                              </span>
                            )}
                          </For>
                        </span>
                      </Show>
                      <Show when={s().timeoutSecs}>
                        {(n) => <span class="pm-skills-hint pm-skills-block">{tl("mcpTimeout", { n: n() })}</span>}
                      </Show>
                      <Show when={(s().ignoredSettings ?? []).length > 0}>
                        <span class="pm-skills-hint pm-skills-block pm-skills-isolate">
                          {tl("mcpSettingsIgnored", { names: (s().ignoredSettings ?? []).map(visibleText).join(", ") })}
                        </span>
                      </Show>
                      <Show when={(s().ignoredAutoApprove ?? []).length > 0}>
                        <span class="pm-skills-hint pm-skills-block pm-skills-isolate">
                          {tl("mcpAutoIgnored", { tools: (s().ignoredAutoApprove ?? []).map(visibleText).join(", ") })}
                        </span>
                      </Show>
                      <Show when={savedSwitchedOff(s())}>
                        <span class="pm-skills-hint pm-skills-block">{ps("mcp.importOff")}</span>
                      </Show>
                    </Show>
                  </span>
                </label>
              )}
            </For>
            <div class="pm-skills-actions">
              <button type="button" class="btn primary" disabled={busy() || picked().size === 0} onClick={() => void run()}>
                {ps(button().key, button().params)}
              </button>
              <button type="button" class="btn btn--ghost" onClick={props.onClose}>
                {tl("close")}
              </button>
            </div>
          </>
        )}
      </Show>
    </div>
  );
}

// ------------------------------------------------------------------ catalog

function CatalogSection() {
  const [query, setQuery] = createSignal("");
  const [limits, setLimits] = createSignal<Record<string, number>>({});
  const [busyRef, setBusyRef] = createSignal<string | null>(null);
  // One memo over all collections: the matches of each collection follow the search box directly.
  const filtered = createMemo(() => {
    const q = query();
    return collections().map((c) => ({ c, items: c.plugins.filter((e) => catalogMatches(e, q)) }));
  });
  const searching = () => query().trim() !== "";
  const anyMatch = () => filtered().some((g) => g.items.length > 0);
  let installing = false;
  const install = async (e: CatalogEntry, origin: string) => {
    if (installing) {
      return;
    }
    const f = installFacts({ ...e, origin });
    const ok = await showConfirmDialog({
      title: tl("cfTitle", { name: f.name }),
      message: tl("cfLead"),
      details: () => (
        <ul class="pm-skills-confirm">
          <li>
            {tl("cfName")}: <strong>{f.name}</strong>
            {f.version ? ` ${f.version}` : ""}
          </li>
          <li>
            {tl("cfSource")}:{" "}
            {f.remote ? tl("cfSourceGit", { url: f.source }) : f.bundled ? tl("cfSourceBundled", { name: f.source }) : tl("cfSourceAdded", { name: f.source })}
          </li>
          <li>
            {tl("cfAdds")}: {f.skills === null ? tl("cfAddsUnknown") : countsText(f.skills, f.commands ?? 0)}
          </li>
          <Show when={f.mcpServers.length > 0}>
            <li>{tl("cfMcp", { list: f.mcpServers.join(", ") })}</li>
          </Show>
          <Show when={f.license}>{(l) => <li>{tl("cfLicense", { l: l() })}</li>}</Show>
        </ul>
      ),
      confirmLabel: tl("catInstall"),
    });
    if (!ok || installing) {
      return;
    }
    installing = true;
    setBusyRef(e.ref);
    try {
      const res = await installOrReplace((replace) => installRef(e.ref, replace), askReplace);
      if (!res) {
        return;
      }
      if (res.kind === "plugin") {
        say("success", installedMessage(res.plugin));
      }
      await load(true);
    } catch (err) {
      fail(err);
    } finally {
      installing = false;
      setBusyRef(null);
    }
  };
  return (
    <SettingsSection title={tl("catTitle")} description={tl("catDesc")}>
      <div class="pm-skills-search">
        <input class="settings-input" type="search" aria-label={tl("catSearch")} placeholder={tl("catSearch")} value={query()} onInput={(e) => setQuery(e.currentTarget.value)} />
      </div>
      <Show when={collections().length > 0} fallback={<SettingsEmpty message={tl("catEmpty")} />}>
        <Show when={searching() && !anyMatch()}>
          <SettingsEmpty message={tl("catNone")} />
        </Show>
        <For each={filtered()} keyed={(g) => g.c.id}>
          {(g) => {
            const c = () => g().c;
            const items = () => g().items;
            const limit = () => limits()[c().id] ?? PAGE_SIZE;
            return (
              <Show when={items().length > 0 || !searching()}>
                <div role="group" aria-label={c().name}>
                  <div class="settings-row">
                    <div class="settings-row__text">
                      <span class="settings-row__title pm-skills-title">
                        {c().name}
                        <span class="pm-skills-badge">{originLabel(c().origin)}</span>
                      </span>
                      <span class="settings-row__desc">{[c().owner, pluginsText(c().plugins.length)].filter(Boolean).join(" · ")}</span>
                    </div>
                  </div>
                  <Show when={items().length > 0} fallback={<SettingsEmpty message={tl("catNone")} />}>
                    <div role="list">
                      <For each={items().slice(0, limit())} keyed={(e) => e.ref}>
                        {(e) => (
                          <div class="pm-skills-item" role="listitem">
                            <SettingsRow
                              title={
                                <span class="pm-skills-title">
                                  {e().displayName}
                                  <Show when={e().kind === "git"}>
                                    <span class="pm-skills-badge">{tl("catRemote")}</span>
                                  </Show>
                                </span>
                              }
                              description={
                                <>
                                  <span>{e().description}</span>
                                  <Show when={e().skills !== null}>
                                    <span class="pm-skills-meta">
                                      <span>{countsText(e().skills ?? 0, e().commands ?? 0, (e().mcpServers ?? []).length)}</span>
                                    </span>
                                  </Show>
                                </>
                              }
                              control={
                                <Show
                                  when={!e().installed}
                                  fallback={<span class="pm-skills-badge">{tl("catInstalled")}</span>}
                                >
                                  <button type="button" class="btn btn--sm primary" disabled={!e().installable || busyRef() !== null} onClick={() => void install(e(), c().origin)}>
                                    {busyRef() === e().ref ? tl("catInstalling") : e().installable ? tl("catInstall") : tl("catUnavailable")}
                                  </button>
                                </Show>
                              }
                            />
                          </div>
                        )}
                      </For>
                    </div>
                    <Show when={items().length > limit()}>
                      <div class="pm-skills-more">
                        <button type="button" class="btn btn--sm btn--ghost" onClick={() => setLimits({ ...limits(), [c().id]: limit() + PAGE_SIZE })}>
                          {tl("catMore", { n: items().length - limit() })}
                        </button>
                      </div>
                    </Show>
                  </Show>
                </div>
              </Show>
            );
          }}
        </For>
      </Show>
    </SettingsSection>
  );
}

// ------------------------------------------------------------------ marketplaces + folders

function MarketsSection() {
  const [value, setValue] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [removing, setRemoving] = createSignal<string | null>(null);
  const add = async (event: Event) => {
    event.preventDefault();
    const v = value().trim();
    if (!v) {
      return;
    }
    if (unsupportedGitSource(v)) {
      say("danger", tl("impOnlyHttps"));
      return;
    }
    setBusy(true);
    try {
      const looksLikeUrl = looksLikeGitSource(v);
      const res = await addMarketplace(looksLikeUrl ? { url: v } : { path: v });
      if (res.kind === "marketplace") {
        say("success", tl("impMarket", { name: res.name, n: res.plugins }));
      }
      setValue("");
      await load(true);
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <SettingsSection title={tl("mkTitle")} description={tl("mkDesc")}>
      <div role="list">
        <For each={markets()} keyed={(m) => m.id}>
          {(m) => (
            <div class="pm-skills-item" role="listitem">
              <SettingsRow
                title={m().name}
                description={
                  <span class="pm-skills-meta">
                    <span>{pluginsText(m().plugins)}</span>
                    <Show when={m().url}>{(u) => <span class="pm-skills-mono">{u()}</span>}</Show>
                  </span>
                }
                control={
                  <Show when={m().origin !== "bundled"} fallback={<span class="pm-skills-badge">{tl("mkBundled")}</span>}>
                    <button
                      type="button"
                      class="btn btn--sm btn--ghost"
                      disabled={removing() !== null}
                      onClick={async () => {
                        const target = m();
                        const ok = await showConfirmDialog({
                          title: tl("mkRemoveTitle", { name: target.name }),
                          message: tl("mkRemoveConfirm"),
                          confirmLabel: tl("mkRemove"),
                          danger: true,
                        });
                        if (!ok) {
                          return;
                        }
                        setRemoving(target.id);
                        void removeMarketplace(target.id)
                          .then(() => {
                            say("success", tl("mkRemoved", { name: target.name }));
                            return load(true);
                          })
                          .catch(fail)
                          .finally(() => setRemoving(null));
                      }}
                    >
                      {tl("mkRemove")}
                    </button>
                  </Show>
                }
              />
            </div>
          )}
        </For>
      </div>
      <form class="pm-skills-form" onSubmit={(e) => void add(e)} autocomplete="off">
        <input class="settings-input" aria-label={tl("mkTitle")} placeholder={tl("impPlaceholder")} spellcheck={false} value={value()} disabled={busy()} onInput={(e) => setValue(e.currentTarget.value)} />
        <button type="submit" class="btn" disabled={busy() || value().trim() === ""}>
          {tl("impButton")}
        </button>
      </form>
    </SettingsSection>
  );
}

/** Skills outside plugins (the user's and the open project's folders): listed with an on/off switch each. */
function OwnSkillsSection() {
  const own = createMemo(() => skills().filter((s) => s.source !== "plugin"));
  const where = (s: SkillView) =>
    s.source === "project" ? tl("whereProject") : s.source === "compat" ? tl("whereCompat") : s.source === "bundled" ? tl("whereBundled") : tl("whereUser");
  return (
    <Show when={own().length > 0}>
      <SettingsSection title={tl("ownTitle")} description={tl("ownDesc")}>
        <div role="list">
          <For each={own()} keyed={(s) => s.key}>
            {(s) => {
              let toggle: HTMLInputElement | undefined;
              return (
                <div class="pm-skills-item" role="listitem">
                  <SettingsToggleRow
                    title={<span class="pm-skills-title">{s().name}</span>}
                    ariaLabel={s().name}
                    description={
                      <>
                        <span>{s().description}</span>
                        <span class="pm-skills-meta">
                          <span>{tl("ownSource", { where: where(s()) })}</span>
                        </span>
                      </>
                    }
                    checked={s().enabled}
                    inputRef={(el) => (toggle = el)}
                    onChange={(v) => {
                      void setSkillEnabled(s().key, v)
                        .catch((e) => {
                          if (toggle) {
                            toggle.checked = !v;
                          }
                          fail(e);
                        })
                        .finally(() => load(true));
                    }}
                  />
                </div>
              );
            }}
          </For>
        </div>
      </SettingsSection>
    </Show>
  );
}

function DirsSection() {
  return (
    <SettingsSection title={tl("dirsTitle")} description={tl("dirsDesc")}>
      <SettingsRow title={tl("dirPlugins")} control={<span class="pm-skills-mono">{dirs().pluginsDir ?? ""}</span>} />
      <SettingsRow title={tl("dirUser")} control={<span class="pm-skills-mono">{dirs().userDir ?? ""}</span>} />
      <Show when={dirs().bundledDir}>{(d) => <SettingsRow title={tl("dirBundled")} control={<span class="pm-skills-mono">{d()}</span>} />}</Show>
    </SettingsSection>
  );
}
