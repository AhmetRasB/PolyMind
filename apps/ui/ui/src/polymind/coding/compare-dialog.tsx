// Model compare: one prompt to 2-4 models (engine Compare session), answers side by side.
// The engine persists each answer when that model finishes, so the dialog polls `polymind.compare.get`.
import { searchTextIncludes } from "../../lib/search-fold.ts";
import { displayModelRef } from "../chat/titles.ts"; // POLYMIND
import { createMemo, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { MarkdownHtml } from "../../components/solid/markdown-html.tsx";
import { CodingDialog } from "./dialog.tsx";
import { pt } from "./i18n.ts";
import { errorText, loadModelChoices, type CodingGateway, type ModelChoice } from "./rpc.ts";

type Column = {
  model: string;
  provider: string;
  modelId: string;
  status: "running" | "done" | "failed";
  text: string;
  usedModel: string | null;
};
type ComparePayload = { sessionKey: string; prompt: string; running: boolean; error: string | null; columns: Column[] };

const MAX_MODELS = 4;

export function CompareDialog(props: { gateway: CodingGateway; onClose: () => void; projectId?: string | null }) {
  const [models, setModels] = createSignal<ModelChoice[]>([]);
  const [picked, setPicked] = createSignal<string[]>([]);
  const [filter, setFilter] = createSignal("");
  const [prompt, setPrompt] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [result, setResult] = createSignal<ComparePayload | null>(null);
  const [copied, setCopied] = createSignal<string | null>(null);
  let sessionKey: string | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  let failures = 0;

  onSettled(() => {
    void loadModelChoices(props.gateway)
      .then(setModels)
      .catch((e) => setError(errorText(e)));
    return () => clearTimeout(timer);
  });
  onCleanup(() => {
    disposed = true;
    clearTimeout(timer);
  });

  const visible = createMemo(() => {
    const q = filter();
    return models().filter((m) => searchTextIncludes(`${m.providerName} ${m.name} ${m.ref}`, q));
  });

  const toggle = (ref: string) => {
    setPicked((prev) => (prev.includes(ref) ? prev.filter((r) => r !== ref) : prev.length < MAX_MODELS ? [...prev, ref] : prev));
  };

  async function poll() {
    const key = sessionKey;
    if (!key || disposed) {
      return;
    }
    try {
      const next = await props.gateway.call<ComparePayload>("polymind.compare.get", { sessionKey: key });
      // closed, or "New comparison" pressed while this call was in flight: drop the stale answer
      if (disposed || sessionKey !== key) {
        return;
      }
      failures = 0;
      setError(null);
      setResult(next);
      if (next.running) {
        timer = setTimeout(() => void poll(), 1000);
      }
    } catch (e) {
      if (disposed || sessionKey !== key) {
        return;
      }
      // a dropped connection or a busy server is often momentary: keep following the answers for a while
      failures += 1;
      setError(pt("cmp.loadFailed", { error: errorText(e) }));
      if (failures < 10) {
        timer = setTimeout(() => void poll(), Math.min(1000 * 2 ** failures, 15000));
      }
    }
  }

  async function start() {
    if (picked().length < 2 || !prompt().trim()) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const started = await props.gateway.call<{ sessionKey: string }>("polymind.compare.start", {
        prompt: prompt().trim(),
        models: picked(),
        ...(props.projectId ? { projectId: props.projectId } : {}),
      });
      if (disposed) {
        return;
      }
      sessionKey = started.sessionKey;
      failures = 0;
      await poll();
    } catch (e) {
      if (!disposed) {
        setError(pt("cmp.startFailed", { error: errorText(e) }));
      }
    } finally {
      if (!disposed) {
        setBusy(false);
      }
    }
  }

  function reset() {
    clearTimeout(timer);
    sessionKey = null;
    failures = 0;
    setResult(null);
    setError(null);
  }

  async function copy(column: Column) {
    try {
      await navigator.clipboard.writeText(column.text);
      setCopied(column.model);
      setTimeout(() => {
        if (!disposed) {
          setCopied((c) => (c === column.model ? null : c));
        }
      }, 1500);
    } catch {
      // clipboard may be unavailable; nothing to show
    }
  }

  const label = (ref: string) => models().find((m) => m.ref === ref)?.name ?? ref;

  return (
    <CodingDialog
      title={pt("cmp.title")}
      description={pt("cmp.description")}
      onClose={props.onClose}
      width={result() ? "1100px" : "640px"}
      class="polymind-compare-dialog"
      footer={
        <Show
          when={result()}
          fallback={
            <>
              <span class="polymind-footer-note">{picked().length < 2 ? pt("cmp.needTwo") : pt("cmp.pickedCount", { n: picked().length })}</span>
              <button type="button" class="btn primary" data-polymind-compare-run disabled={busy() || picked().length < 2 || !prompt().trim()} onClick={() => void start()}>
                {busy() ? pt("cmp.running") : pt("cmp.run")}
              </button>
            </>
          }
        >
          <button type="button" class="btn" onClick={reset}>
            {pt("cmp.newComparison")}
          </button>
        </Show>
      }
    >
      <Show when={error()}>{(message) => <InlineAlert tone="danger">{message()}</InlineAlert>}</Show>
      <Show
        when={result()}
        fallback={
          <>
            <div class="polymind-field">
              <span class="polymind-field__label">
                {pt("cmp.models")} <span class="polymind-field__hint">{pt("cmp.modelsHint")}</span>
              </span>
              <input
                type="search"
                class="polymind-input"
                placeholder={pt("cmp.searchModels")}
                aria-label={pt("cmp.searchModels")}
                value={filter()}
                onInput={(event) => setFilter(event.currentTarget.value)}
              />
              <div class="polymind-model-list" role="group" aria-label={pt("cmp.models")}>
                <Show when={visible().length > 0} fallback={<div class="polymind-empty">{pt("cmp.noModels")}</div>}>
                  <For each={visible()}>
                    {(model) => {
                      const on = () => picked().includes(model.ref);
                      const locked = () => !on() && picked().length >= MAX_MODELS;
                      return (
                        <label class={["polymind-model-row", { "polymind-model-row--on": on() }]}>
                          <input type="checkbox" checked={on()} disabled={locked()} data-polymind-model={model.ref} onChange={() => toggle(model.ref)} />
                          <span class="polymind-model-row__name">{model.name}</span>
                          <span class="polymind-model-row__meta">
                            {model.providerName}
                            {model.free ? ` · ${pt("cmp.free")}` : ""}
                            {model.available ? "" : ` · ${pt("cmp.unavailable")}`}
                          </span>
                        </label>
                      );
                    }}
                  </For>
                </Show>
              </div>
            </div>
            <label class="polymind-field">
              <span class="polymind-field__label">{pt("cmp.prompt")}</span>
              <textarea
                class="polymind-input polymind-textarea"
                rows="4"
                placeholder={pt("cmp.promptPlaceholder")}
                value={prompt()}
                onInput={(event) => setPrompt(event.currentTarget.value)}
                onKeyDown={(event) => {
                  // Ctrl+Enter / Cmd+Enter runs the comparison; plain Enter keeps adding lines
                  if (event.key === "Enter" && (event.ctrlKey || event.metaKey) && !event.isComposing) {
                    event.preventDefault();
                    if (!busy()) {
                      void start();
                    }
                  }
                }}
              />
            </label>
          </>
        }
      >
        {(data) => (
          <>
            <div class="polymind-compare__prompt">{data().prompt}</div>
            <Show when={!data().running && data().error && data().columns.some((c) => c.status === "failed")}>
              <InlineAlert tone="danger" compact>
                {pt("cmp.errorDetail", { error: data().error ?? "" })}
              </InlineAlert>
            </Show>
            <div class="polymind-compare__columns" style={{ "--polymind-columns": String(data().columns.length) }}>
              <For each={data().columns}>
                {(column) => (
                  <section class="polymind-compare__column" data-polymind-compare-column={column.model}>
                    <header class="polymind-compare__column-head">
                      <div>
                        <div class="polymind-compare__model">{label(column.model)}</div>
                        <div class="polymind-compare__provider mono">{displayModelRef(column.model)}</div>
                      </div>
                      <Show when={column.status === "done" && column.text}>
                        <button type="button" class="btn btn--xs" onClick={() => void copy(column)}>
                          {copied() === column.model ? pt("cmp.copied") : pt("cmp.copy")}
                        </button>
                      </Show>
                    </header>
                    <Show when={column.usedModel && column.usedModel !== column.model}>
                      <div class="polymind-compare__fallback">{pt("cmp.fallbackUsed", { model: column.usedModel ?? "" })}</div>
                    </Show>
                    <div class="polymind-compare__answer">
                      <Show when={column.status === "done"} fallback={
                        <div class="polymind-empty">
                          {column.status === "running" ? pt("cmp.answering") : <>{pt("cmp.failed")}<br />{pt("cmp.failedHint")}</>}
                        </div>
                      }>
                        <MarkdownHtml markdown={column.text} class="chat-text" />
                      </Show>
                    </div>
                  </section>
                )}
              </For>
            </div>
          </>
        )}
      </Show>
    </CodingDialog>
  );
}
