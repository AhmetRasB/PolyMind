// POLYMIND: Code view > Search (whole project, ripgrep when installed, else a built-in walker on the server).
import { createSignal, For, onSettled, Show } from "solid-js";
import { errorText, type SearchMatch, type SearchResult } from "./api.ts";
import { pi } from "./i18n.ts";
import { basename, dirname } from "./logic.ts";
import type { IdeStore } from "./store.ts";

export function SearchPanel(props: { store: IdeStore }) {
  const s = props.store;
  const [query, setQuery] = createSignal("");
  const [glob, setGlob] = createSignal("");
  const [regex, setRegex] = createSignal(false);
  const [caseSensitive, setCaseSensitive] = createSignal(false);
  const [result, setResult] = createSignal<SearchResult | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  let timer: ReturnType<typeof setTimeout> | null = null;
  let ticket = 0;
  let input: HTMLInputElement | undefined;

  async function run() {
    const q = query();
    if (!q.trim()) {
      // a search still running for the old text must not fill the cleared panel
      ticket++;
      setBusy(false);
      setResult(null);
      setError(null);
      return;
    }
    const mine = ++ticket;
    setBusy(true);
    try {
      const r = await s.call<SearchResult>("polymind.ide.search", {
        query: q,
        ...(glob().trim() ? { glob: glob().trim() } : {}),
        regex: regex(),
        caseSensitive: caseSensitive(),
      });
      if (mine === ticket) {
        setResult(r);
        setError(null);
      }
    } catch (e) {
      if (mine === ticket) {
        setResult(null);
        setError(errorText(e));
      }
    } finally {
      if (mine === ticket) {
        setBusy(false);
      }
    }
  }
  const later = () => {
    if (timer) {
      clearTimeout(timer);
    }
    timer = setTimeout(() => void run(), 300);
  };
  onSettled(() => {
    input?.focus();
    return () => timer && clearTimeout(timer);
  });

  const groups = () => {
    const out = new Map<string, SearchMatch[]>();
    for (const m of result()?.matches ?? []) {
      const list = out.get(m.path) ?? [];
      list.push(m);
      out.set(m.path, list);
    }
    return [...out.entries()];
  };

  return (
    <div class="ide-search">
      <div class="ide-search__form">
        <input
          ref={(el) => (input = el)}
          class="ide-input"
          type="search"
          placeholder={pi("search.placeholder")}
          aria-label={pi("search.placeholder")}
          value={query()}
          onInput={(e) => (setQuery(e.currentTarget.value), later())}
          onKeyDown={(e) => e.key === "Enter" && void run()}
        />
        <input
          class="ide-input ide-input--sm"
          type="text"
          placeholder={pi("search.glob")}
          aria-label={pi("search.glob")}
          value={glob()}
          onInput={(e) => (setGlob(e.currentTarget.value), later())}
          onKeyDown={(e) => e.key === "Enter" && void run()}
        />
        <div class="ide-search__opts">
          <label>
            <input type="checkbox" checked={regex()} onChange={(e) => (setRegex(e.currentTarget.checked), later())} /> {pi("search.regex")}
          </label>
          <label>
            <input type="checkbox" checked={caseSensitive()} onChange={(e) => (setCaseSensitive(e.currentTarget.checked), later())} /> {pi("search.case")}
          </label>
        </div>
      </div>
      <Show when={error()}>
        <div class="ide-hint ide-hint--error">{error()}</div>
      </Show>
      <Show when={busy()}>
        <div class="ide-hint">{pi("search.searching")}</div>
      </Show>
      <Show when={result() && !busy()}>
        <div class="ide-hint">
          {result()!.matches.length === 0
            ? pi("search.none")
            : pi("search.count", { n: result()!.matches.length, files: groups().length })}
          {result()!.truncated ? ` ${pi("search.truncated")}` : ""}
        </div>
      </Show>
      <div class="ide-search__results">
        <For each={groups()} keyed={(g) => g[0]}>
          {(group) => (
            <div class="ide-hit-group">
              <div class="ide-hit-file" title={group()[0]}>
                {basename(group()[0])} <small>{dirname(group()[0])}</small>
              </div>
              <For each={group()[1]} keyed={(m) => `${m.line}:${m.col}`}>
                {(m) => (
                  <button type="button" class="ide-hit" onClick={() => void s.openFile(m().path, { line: m().line })}>
                    <span class="ide-hit__line">{m().line}</span>
                    <span class="ide-hit__text">{m().text.trim()}</span>
                  </button>
                )}
              </For>
            </div>
          )}
        </For>
      </div>
    </div>
  );
}
