// POLYMIND: Code view > Cmd/Ctrl+P fuzzy file finder.
import { createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { pi } from "./i18n.ts";
import { basename, dirname, fuzzyFilter, stepIndex } from "./logic.ts";
import type { IdeStore } from "./store.ts";

export function QuickOpen(props: { store: IdeStore }) {
  const s = props.store;
  const [query, setQuery] = createSignal("");
  const [index, setIndex] = createSignal(0);
  /** The file list request: an empty project and a failed listing must not look like "Loading" forever. */
  const [listing, setListing] = createSignal<"loading" | "done" | "failed">("loading");
  let input: HTMLInputElement | undefined;
  let list: HTMLDivElement | undefined;
  let box: HTMLDivElement | undefined;
  const SHOWN = 60;
  // one more than is shown, so the list can say that it is cut
  const matched = createMemo(() => fuzzyFilter(query(), s.allFiles(), SHOWN + 1));
  const results = createMemo(() => matched().slice(0, SHOWN));
  const close = () => s.setQuickOpen(false);
  const load = () => {
    setListing("loading");
    void s.ensureFileList(true).then((ok) => setListing(ok ? "done" : "failed"));
  };
  onSettled(() => {
    load();
    input?.focus();
    // Esc closes wherever the focus went, and a click outside the box (the app rail, the header) closes it too
    const keys = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        close();
      } else if (e.key === "Tab") {
        // the dialog keeps the focus: the input is its only stop
        e.preventDefault();
        input?.focus();
      }
    };
    const outside = (e: PointerEvent) => {
      if (box && !box.contains(e.target as Node)) {
        close();
      }
    };
    window.addEventListener("keydown", keys, true);
    window.addEventListener("pointerdown", outside, true);
    return () => {
      window.removeEventListener("keydown", keys, true);
      window.removeEventListener("pointerdown", outside, true);
    };
  });
  const choose = (path: string | undefined) => {
    if (path) {
      close();
      void s.openFile(path);
    }
  };
  /** Arrow keys move the highlight: keep it in view in a long list. */
  const move = (delta: number) => {
    const next = stepIndex(index(), delta, results().length);
    setIndex(next);
    queueMicrotask(() => list?.querySelectorAll<HTMLElement>(".ide-quick__item")[next]?.scrollIntoView({ block: "nearest" }));
  };
  return (
    <div
      class="ide-quick"
      role="presentation"
    >
      <div class="ide-quick__box" role="dialog" aria-modal="true" aria-label={pi("toolbar.quickOpen")} ref={(el) => (box = el)}>
        <input
          ref={(el) => (input = el)}
          class="ide-input"
          placeholder={pi("quick.placeholder")}
          aria-label={pi("quick.placeholder")}
          value={query()}
          onInput={(e) => (setQuery(e.currentTarget.value), setIndex(0))}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") {
              e.preventDefault();
              move(1);
            } else if (e.key === "ArrowUp") {
              e.preventDefault();
              move(-1);
            } else if (e.key === "Enter") {
              e.preventDefault();
              choose(results()[index()]);
            }
          }}
        />
        <div class="ide-quick__list" role="listbox" ref={(el) => (list = el)}>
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
          <Show when={matched().length > SHOWN}>
            <div class="ide-hint">{pi("quick.more", { n: SHOWN })}</div>
          </Show>
          <Show when={results().length === 0}>
            <Show
              when={listing() === "failed" && s.allFiles().length === 0}
              fallback={
                <div class="ide-hint">
                  {s.allFiles().length === 0 ? (listing() === "loading" ? pi("common.loading") : pi("quick.empty")) : pi("quick.none")}
                </div>
              }
            >
              <div class="ide-hint ide-hint--error">
                {pi("quick.failed")}{" "}
                <button type="button" class="btn btn--sm" onClick={load}>
                  {pi("common.retry")}
                </button>
              </div>
            </Show>
          </Show>
        </div>
      </div>
    </div>
  );
}
