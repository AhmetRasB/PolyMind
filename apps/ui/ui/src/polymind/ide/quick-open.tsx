// POLYMIND: Code view > Cmd/Ctrl+P fuzzy file finder.
import { createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { pi } from "./i18n.ts";
import { basename, dirname, fuzzyFilter, stepIndex } from "./logic.ts";
import type { IdeStore } from "./store.ts";

export function QuickOpen(props: { store: IdeStore }) {
  const s = props.store;
  const [query, setQuery] = createSignal("");
  const [index, setIndex] = createSignal(0);
  let input: HTMLInputElement | undefined;
  const results = createMemo(() => fuzzyFilter(query(), s.allFiles(), 60));
  const close = () => s.setQuickOpen(false);
  onSettled(() => {
    void s.ensureFileList(true);
    input?.focus();
  });
  const choose = (path: string | undefined) => {
    if (path) {
      close();
      void s.openFile(path);
    }
  };
  return (
    <div class="ide-quick" role="presentation" onMouseDown={(e: MouseEvent) => e.target === e.currentTarget && close()}>
      <div class="ide-quick__box" role="dialog" aria-label={pi("toolbar.quickOpen")}>
        <input
          ref={(el) => (input = el)}
          class="ide-input"
          placeholder={pi("quick.placeholder")}
          aria-label={pi("quick.placeholder")}
          value={query()}
          onInput={(e) => (setQuery(e.currentTarget.value), setIndex(0))}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              close();
            } else if (e.key === "ArrowDown") {
              e.preventDefault();
              setIndex((i) => stepIndex(i, 1, results().length));
            } else if (e.key === "ArrowUp") {
              e.preventDefault();
              setIndex((i) => stepIndex(i, -1, results().length));
            } else if (e.key === "Enter") {
              e.preventDefault();
              choose(results()[index()]);
            }
          }}
        />
        <div class="ide-quick__list" role="listbox">
          <For each={results()} keyed={(p) => p}>
            {(path, i) => (
              <button
                type="button"
                role="option"
                aria-selected={(index() === i()) ? "true" : "false"}
                class={["ide-quick__item", index() === i() && "is-on"]}
                onMouseMove={() => void setIndex(i())}
                onClick={() => choose(path())}
              >
                <span>{basename(path())}</span>
                <small>{dirname(path())}</small>
              </button>
            )}
          </For>
          <Show when={results().length === 0}>
            <div class="ide-hint">{s.allFiles().length === 0 ? pi("common.loading") : pi("quick.none")}</div>
          </Show>
        </div>
      </div>
    </div>
  );
}
