// POLYMIND: Settings > Search. One box that searches your memories, the knowledge library and past chats, plus an honest
// view of how the agents can search the web (built-in DuckDuckGo, installed search servers, free options in the catalog).
import { createEffect, For, Match, onSettled, Show, Switch as SwitchView } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import {
  RetryAction,
  SettingsEmpty,
  SettingsLoadingSkeleton,
  SettingsPageHeader,
  SettingsRow,
  SettingsSection,
  SettingsSegmented,
  SettingsStatus,
} from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { EXTERNAL_LINK_TARGET, buildExternalLinkRel } from "../../lib/external-link.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { openPreferredApplicationSession } from "../../lib/sessions/route-navigation.ts";
import {
  excerpt,
  formatWhen,
  highlightParts,
  keyKind,
  runtimeName,
  sortOptions,
  type MemoryEntry,
  type TextPart,
  type WebOption,
  type WebSearchStatus,
} from "./logic.ts";
import { errText, MEMORY_METHODS as M, sig, useMemoryGateway } from "./store.ts";
import { mt } from "./strings.ts";
import "../../styles/config.css";
import "../../styles/sessions.css";
import "./memory.css";

type LibraryHit = { label: string; text: string; collection: string; title: string; location: string; score: number };
type ChatHit = { sessionKey: string; sessionId: string; role: "user" | "assistant"; timestamp: number; snippet: string };
type ChatRow = { key: string; displayName?: string | null; label?: string | null };
type Kind = "all" | "memory" | "library" | "chats";

type Results = {
  query: string;
  memories: MemoryEntry[];
  library: LibraryHit[];
  libraryUnavailable: boolean;
  chats: ChatHit[];
  chatTitles: Record<string, string>;
  errors: string[];
};

function Marked(props: { parts: TextPart[] }) {
  return <For each={props.parts}>{(part) => (part.hit ? <mark>{part.text}</mark> : <>{part.text}</>)}</For>;
}

export function SearchPage() {
  const gw = useMemoryGateway();
  const [query, setQuery] = sig("");
  const [kind, setKind] = sig<Kind>("all");
  const [results, setResults] = sig<Results | null>(null);
  const [searching, setSearching] = sig(false);
  const [web, setWeb] = sig<WebSearchStatus | null>(null);
  const [webError, setWebError] = sig<string | null>(null);
  let seq = 0;

  const locale = () => (getLocale() === "tr" ? "tr-TR" : "en-US");

  async function runSearch(q: string) {
    const mine = ++seq;
    setSearching(true);
    const [mem, lib, chats] = await Promise.allSettled([
      gw.call<{ memories: MemoryEntry[] }>(M.entries, { query: q, limit: 50 }),
      gw.call<{ hits: LibraryHit[] }>("polymind.knowledge.search", { query: q, limit: 12 }),
      gw.call<{ results: ChatHit[]; sessions: ChatRow[] }>("sessions.search", { query: q, limit: 25 }),
    ]);
    if (mine !== seq) {
      return;
    }
    const errors: string[] = [];
    let libraryUnavailable = false;
    if (lib.status === "rejected") {
      const code = (lib.reason as { code?: string } | null)?.code;
      if (code === "UNAVAILABLE") {
        libraryUnavailable = true;
      } else {
        errors.push(mt("partialError", { part: mt("searchLibraryTab"), e: errText(lib.reason) }));
      }
    }
    if (mem.status === "rejected") {
      errors.push(mt("partialError", { part: mt("searchMemoriesTab"), e: errText(mem.reason) }));
    }
    if (chats.status === "rejected") {
      errors.push(mt("partialError", { part: mt("searchChatsTab"), e: errText(chats.reason) }));
    }
    const titles: Record<string, string> = {};
    if (chats.status === "fulfilled") {
      for (const row of chats.value.sessions ?? []) {
        titles[row.key] = row.displayName?.trim() || row.label?.trim() || "";
      }
    }
    setResults({
      query: q,
      memories: mem.status === "fulfilled" ? mem.value.memories : [],
      library: lib.status === "fulfilled" ? lib.value.hits : [],
      libraryUnavailable,
      chats: chats.status === "fulfilled" ? (chats.value.results ?? []) : [],
      chatTitles: titles,
      errors,
    });
    setSearching(false);
  }

  createEffect(
    () => [query().trim(), gw.connected()] as const,
    ([q, ok]) => {
      if (!ok) {
        return undefined;
      }
      if (!q) {
        seq += 1;
        setResults(null);
        setSearching(false);
        return undefined;
      }
      const timer = setTimeout(() => void runSearch(q), 250);
      return () => clearTimeout(timer);
    },
  );

  async function loadWeb() {
    try {
      setWeb(await gw.call<WebSearchStatus>("webSearch.status", {}));
      setWebError(null);
    } catch (e) {
      setWebError(errText(e));
    }
  }
  createEffect(
    () => gw.connected(),
    (ok) => {
      if (ok) {
        void loadWeb();
      }
    },
  );
  // the user may install a search server in another tab: look again when coming back
  onSettled(() => {
    const onFocus = () => {
      if (gw.connected()) {
        void loadWeb();
      }
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  });

  const show = (k: Exclude<Kind, "all">) => kind() === "all" || kind() === k;
  const total = () => {
    const r = results();
    return r ? r.memories.length + r.library.length + r.chats.length : 0;
  };
  const q = () => results()?.query ?? "";

  // the Memory page opens with the same words already typed into its filter
  function openMemory() {
    gw.app.navigate("memory", { search: `?q=${encodeURIComponent(q())}` });
  }

  return (
    <div class="pm-search-page">
      <SettingsPageHeader title={mt("searchTitle")} subtitle={mt("searchSubtitle")} />
      <SettingsWorkspace>
        <div class="pm-memory-stack">
          <SettingsSection title={mt("searchTitle")}>
            <div class="settings-row settings-row--stacked">
              <div class="pm-search-box">
                <div class="sessions-search">
                  <span class="sessions-search__icon" aria-hidden="true">
                    <Icon name="search" />
                  </span>
                  <input
                    type="search"
                    class="sessions-search__input"
                    aria-label={mt("searchPlaceholder")}
                    placeholder={mt("searchPlaceholder")}
                    value={query()}
                    autofocus
                    onInput={(event) => setQuery(event.currentTarget.value)}
                  />
                </div>
                <SettingsSegmented<Kind>
                  mode="buttons"
                  ariaLabel={mt("searchTitle")}
                  value={kind()}
                  options={[
                    { value: "all", label: mt("searchAll") },
                    { value: "memory", label: mt("searchMemoriesTab") },
                    { value: "library", label: mt("searchLibraryTab") },
                    { value: "chats", label: mt("searchChatsTab") },
                  ]}
                  onChange={(v) => setKind(v)}
                />
              </div>
            </div>
            <Show when={!gw.connected()}>
              <SettingsEmpty message={mt("notConnected")} />
            </Show>
            <Show when={gw.connected() && !query().trim()}>
              <SettingsEmpty message={mt("searchPrompt")} />
            </Show>
            <Show when={gw.connected() && query().trim() && !results()}>
              <SettingsLoadingSkeleton rows={3} label={mt("searching")} />
            </Show>
            <Show when={results()}>
              {(r) => (
                <>
                  <For each={r().errors}>
                    {(message) => (
                      <div class="settings-row settings-row--stacked">
                        <InlineAlert tone="warning">{message}</InlineAlert>
                      </div>
                    )}
                  </For>
                  <Show when={total() === 0 && r().errors.length === 0}>
                    <SettingsEmpty message={mt("searchNone", { q: r().query })} />
                  </Show>
                </>
              )}
            </Show>
          </SettingsSection>

          <Show when={results() && show("memory") && results()!.memories.length > 0}>
            <SettingsSection title={mt("searchMemoriesTab")} count={results()!.memories.length}>
              <For each={results()!.memories} keyed={(m) => m.id}>
                {(m) => (
                  <div class="settings-row pm-search-hit">
                    <div class="settings-row__text pm-search-hit__text">
                      <span class="settings-row__title pm-search-hit__body">
                        <Marked parts={highlightParts(m().content, q())} />
                      </span>
                      <span class="settings-row__desc pm-memory-row__meta">
                        <span class="pm-memory-badge">
                          {m().scope === "personal" ? mt("badgePersonal") : mt("badgeProject", { name: m().projectName ?? "" })}
                        </span>
                        <Show when={!m().active}>
                          <span class="pm-memory-badge pm-memory-badge--off">{mt("badgeOff")}</span>
                        </Show>
                        <span class="pm-memory-when">{formatWhen(m().updatedAt, locale())}</span>
                      </span>
                    </div>
                    <button type="button" class="btn btn--sm btn--ghost" onClick={() => openMemory()}>
                      {mt("openMemory")}
                    </button>
                  </div>
                )}
              </For>
            </SettingsSection>
          </Show>

          <Show when={results() && show("library")}>
            <Show when={results()!.libraryUnavailable} fallback={
              <Show when={results()!.library.length > 0}>
                <SettingsSection title={mt("searchLibraryTab")} count={results()!.library.length}>
                  <For each={results()!.library} keyed={(h) => `${h.label}-${h.location}`}>
                    {(h) => (
                      <div class="settings-row pm-search-hit">
                        <div class="settings-row__text pm-search-hit__text">
                          <span class="settings-row__title">
                            [{h().label}] {h().title || h().collection}
                          </span>
                          <span class="settings-row__desc pm-search-hit__body">
                            <Marked parts={highlightParts(excerpt(h().text, q()), q())} />
                          </span>
                          <span class="settings-row__desc pm-memory-when">
                            {h().collection} · {h().location}
                          </span>
                        </div>
                        <button type="button" class="btn btn--sm btn--ghost" onClick={() => gw.app.navigate("studio", { search: "?tab=library" })}>
                          {mt("openLibrary")}
                        </button>
                      </div>
                    )}
                  </For>
                </SettingsSection>
              </Show>
            }>
              <SettingsSection title={mt("searchLibraryTab")}>
                <SettingsEmpty message={mt("libraryNotSet")} />
              </SettingsSection>
            </Show>
          </Show>

          <Show when={results() && show("chats") && results()!.chats.length > 0}>
            <SettingsSection title={mt("searchChatsTab")} count={results()!.chats.length}>
              <For each={results()!.chats} keyed={(c) => `${c.sessionId}-${c.timestamp}-${c.snippet.length}`}>
                {(c) => (
                  <div class="settings-row pm-search-hit">
                    <div class="settings-row__text pm-search-hit__text">
                      <span class="settings-row__title">{results()!.chatTitles[c().sessionKey] || c().sessionKey}</span>
                      <span class="settings-row__desc pm-search-hit__body">
                        <Marked parts={highlightParts(c().snippet, q())} />
                      </span>
                      <span class="settings-row__desc pm-memory-when">
                        {c().role === "user" ? mt("roleUser") : mt("roleAssistant")} · {formatWhen(c().timestamp, locale())}
                      </span>
                    </div>
                    <button type="button" class="btn btn--sm btn--ghost" onClick={() => openPreferredApplicationSession(gw.app, c().sessionKey)}>
                      {mt("openChat")}
                    </button>
                  </div>
                )}
              </For>
            </SettingsSection>
          </Show>

          <WebSearchSection status={web()} error={webError()} onRetry={() => void loadWeb()} onMarketplace={() => gw.app.navigate("studio", { search: "?tab=tools&view=market" })} />
        </div>
      </SettingsWorkspace>
    </div>
  );
}

function OptionRow(props: { option: WebOption }) {
  const o = () => props.option;
  return (
    <div class="settings-row">
      <div class="settings-row__text">
        <span class="settings-row__title">
          {o().name}
          <Show when={o().installed}>
            <span class="pm-memory-badge pm-memory-badge--ok" style={{ "margin-inline-start": "8px" }}>
              {mt("webInstalled")}
            </span>
          </Show>
        </span>
        <span class="settings-row__desc">{o().description}</span>
        <span class="pm-web-option__badges">
          <SwitchView>
            <Match when={keyKind(o()) === "none"}>
              <span class="pm-memory-badge pm-memory-badge--ok">{mt("webNoKey")}</span>
            </Match>
            <Match when={keyKind(o()) === "optional"}>
              <span class="pm-memory-badge">{mt("webKeyOptional")}</span>
            </Match>
            <Match when={keyKind(o()) === "required"}>
              <span class="pm-memory-badge pm-memory-badge--off">{mt("webKeyRequired")}</span>
            </Match>
          </SwitchView>
          <For each={o().requires}>{(r) => <span class="pm-memory-badge">{mt("webNeeds", { what: runtimeName(r) })}</span>}</For>
        </span>
      </div>
      <Show when={o().homepage}>
        {(href) => (
          <a class="btn btn--sm btn--ghost" href={href()} target={EXTERNAL_LINK_TARGET} rel={buildExternalLinkRel()}>
            <Icon name="externalLink" />
            {mt("webSite")}
          </a>
        )}
      </Show>
    </div>
  );
}

function WebSearchSection(props: { status: WebSearchStatus | null; error: string | null; onRetry: () => void; onMarketplace: () => void }) {
  return (
    <SettingsSection
      title={mt("webTitle")}
      description={mt("webDesc")}
      actions={
        <button type="button" class="btn btn--sm primary" onClick={() => props.onMarketplace()}>
          <Icon name="globe" />
          {mt("webMarketplace")}
        </button>
      }
    >
      <Show when={props.error}>
        {(e) => (
          <div class="settings-row settings-row--stacked">
            <InlineAlert tone="danger" action={<RetryAction onRetry={props.onRetry} label={mt("retry")} />}>
              {mt("webStatusFailed", { e: e() })}
            </InlineAlert>
          </div>
        )}
      </Show>
      <Show when={props.status} fallback={<Show when={!props.error}><SettingsLoadingSkeleton rows={2} /></Show>}>
        {(s) => (
          <>
            <SettingsRow
              title={mt("webBuiltin")}
              description={s().builtin.available ? mt("webBuiltinDesc") : mt("webBuiltinMissing")}
              control={<SettingsStatus kind={s().builtin.available ? "ok" : "muted"} label={s().builtin.available ? mt("webOn") : mt("webOff")} />}
            />
            <div class="settings-row settings-row--stacked">
              <span class="settings-row__title">{mt("webServers")}</span>
              <Show when={s().providers.length > 0} fallback={<span class="pm-memory-note">{mt("webServersNone")}</span>}>
                <ul class="pm-memory-files">
                  <For each={s().providers} keyed={(p) => p.id}>
                    {(p) => (
                      <li>
                        <strong>{p().label}</strong>
                        <SettingsStatus
                          kind={p().ready ? "ok" : p().state === "error" ? "danger" : "muted"}
                          label={p().ready ? mt("webServerReady") : p().state === "error" ? mt("webServerError") : p().state === "starting" ? mt("webServerStarting") : mt("webServerOff")}
                        />
                        <Show when={p().error}>
                          <span class="pm-memory-note">{p().error}</span>
                        </Show>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </div>
            <div class="settings-row settings-row--stacked">
              <span class="settings-row__title">{mt("webOptions")}</span>
              <span class="settings-row__desc">{mt("webOptionsDesc")}</span>
            </div>
            <For each={sortOptions(s().freeOptions)} keyed={(o) => o.id}>
              {(o) => <OptionRow option={o()} />}
            </For>
          </>
        )}
      </Show>
    </SettingsSection>
  );
}
