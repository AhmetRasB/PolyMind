// POLYMIND: Studio > Tools, the Edit dialog of an installed MCP server (S2-157): form, then review, then save.
import { createSignal, For, Show, untrack } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { Icon } from "../../components/solid/icon.tsx";
import { SettingsSecretInput } from "../../components/solid/settings-ui.tsx";
import { visibleText } from "../common/visible-text.ts";
import { errorMessage, type StudioGateway } from "./api.ts";
import { editReviewLabels, ps, type StudioKey } from "./i18n.ts";
import {
  addEditRow,
  argsFitLines,
  isStaleReview,
  mcpEditDirty,
  mcpEditForm,
  mcpEditProblem,
  mcpEditRequest,
  removeEditRow,
  SECRET_MASK,
  setEditRow,
  type McpEditForm,
  type McpEditRequest,
  type McpEditSource,
} from "./mcp-edit.ts";
import { firstCommandWord, reviewLines, runsProgram, type ReviewValue } from "./mcp-logic.ts";
import { Code, ErrorNote, Field, StudioDialog } from "./ui.tsx";

type UpdatePreview = {
  transport: string;
  /** Starting it runs `commandLine` here; also true for SSE, which has a `url` too (newer servers). */
  runsProgram?: boolean;
  commandLine: string;
  url: string | null;
  env: ReviewValue[];
  enabled?: boolean;
  timeoutSecs?: number | null;
  commandAvailable: boolean | null;
  changed: boolean;
  clearsAutoApprove: boolean;
  restarts: boolean;
};

/** What a review says will run, and the address it connects to: an SSE server has both. */
export function ReviewTarget(props: {
  of: { transport: string; runsProgram?: boolean; commandLine: string; url: string | null };
  runLabel: string;
  connectLabel: string;
}) {
  const runs = () => runsProgram(props.of);
  return (
    <>
      <Show when={runs()}>
        <div>
          <p class="mcp-server-row__label">{props.runLabel}</p>
          <Code label={ps("mcp.command")}>{visibleText(props.of.commandLine)}</Code>
        </div>
      </Show>
      <Show when={!runs() || props.of.url}>
        <div>
          <p class="mcp-server-row__label">{props.connectLabel}</p>
          <Code label={ps("mcp.url")}>{visibleText(props.of.url ?? props.of.commandLine)}</Code>
        </div>
      </Show>
    </>
  );
}

/** Variables or headers of a review, each on its own line (`reviewLines`). */
export function ReviewLines(props: { lines: string[] }) {
  return <For each={props.lines}>{(line) => <span class="studio-env-line studio-isolate">{line}</span>}</For>;
}

export function EditServerDialog(props: {
  gateway: StudioGateway;
  name: string;
  /** The name with hidden characters written out. */
  shownName: string;
  source: McpEditSource;
  onClose: () => void;
  onSaved: () => void;
  /** The server is not what the form started from any more: load the list again. */
  onStale: () => void;
}) {
  const gw = props.gateway;
  // The form keeps what it started from: a status event reloads the list, and must not reset what is being typed.
  const { name, source } = untrack(() => ({ name: props.name, source: props.source }));
  const [form, setForm] = createSignal<McpEditForm>(mcpEditForm(source));
  const [shown, setShown] = createSignal<Record<number, boolean>>({});
  // the review keeps its request, so what is saved is what was reviewed
  const [review, setReview] = createSignal<{ request: McpEditRequest; preview: UpdatePreview } | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [working, setWorking] = createSignal(false);
  const remote = mcpEditForm(source).kind === "remote";
  const linesFit = argsFitLines(source.args ?? []);
  const hasHiddenPart = remote
    ? (source.url ?? "").includes(SECRET_MASK)
    : (source.args ?? []).some((a) => a.includes(SECRET_MASK));

  const problem = () => mcpEditProblem(source, form());
  const problemText = (row?: number) => {
    const p = problem();
    return p && p.row === row ? ps(`mcp.edit.problem.${p.problem}` as StudioKey) : null;
  };

  function failed(err: unknown) {
    const message = err instanceof Error ? err.message : String((err as { message?: unknown } | null)?.message ?? err);
    if (/^(?:not found: |unknown )MCP server\b/u.test(message)) {
      setError(ps("mcp.err.gone"));
      props.onStale();
    } else if (isStaleReview(err)) {
      setReview(null);
      setError(ps("mcp.edit.stale"));
      props.onStale();
    } else {
      setError(errorMessage(err));
    }
  }

  // Plain flag, not the signal: two clicks (or Enter twice) in one tick must send one request.
  let sending = false;
  async function send(fn: () => Promise<void>) {
    if (sending) {
      return;
    }
    sending = true;
    setWorking(true);
    setError(null);
    try {
      await fn();
    } catch (err) {
      failed(err);
    } finally {
      sending = false;
      setWorking(false);
    }
  }
  const toReview = () => {
    if (problem()) {
      return;
    }
    const request = mcpEditRequest(name, source, form());
    void send(async () => {
      const preview = await gw.call<UpdatePreview>("polymind.mcp.updatePreview", request);
      setReview({ request, preview });
    });
  };
  const save = () => {
    const r = review();
    if (!r?.preview.changed) {
      return;
    }
    void send(async () => {
      await gw.call("polymind.mcp.update", {
        ...r.request,
        confirmed: true,
        confirmedCommand: r.preview.commandLine,
      });
      props.onSaved();
    });
  };

  // A plain flag: a second Esc while the question is open must not ask twice.
  let asking = false;
  async function requestClose() {
    if (asking) {
      return;
    }
    if (!mcpEditDirty(source, form())) {
      props.onClose();
      return;
    }
    asking = true;
    try {
      const ok = await showConfirmDialog({
        title: ps("mcp.edit.discardTitle"),
        message: ps("mcp.edit.discardMessage"),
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

  let fields: HTMLFormElement | undefined;
  return (
    <StudioDialog
      label={ps("mcp.edit.title", { name: props.shownName })}
      description={review() ? undefined : ps("mcp.edit.lead")}
      width={620}
      busy={working()}
      onClose={() => void requestClose()}
      initialFocus={() => fields?.querySelector<HTMLElement>("input, textarea") ?? null}
      footer={
        <>
          <Show when={review()}>
            <button type="button" class="btn" disabled={working()} onClick={() => setReview(null)}>
              {ps("mcp.back")}
            </button>
          </Show>
          <button type="button" class="btn" disabled={working()} onClick={() => void requestClose()}>
            {ps("common.cancel")}
          </button>
          <Show
            when={review()}
            fallback={
              <button type="button" class="btn primary" disabled={working() || problem() !== null} onClick={toReview}>
                {ps("mcp.preview")}
              </button>
            }
          >
            {(r) => (
              <button type="button" class="btn primary" disabled={working() || !r().preview.changed} onClick={save}>
                {r().preview.restarts ? ps("mcp.edit.saveRestart") : ps("common.save")}
              </button>
            )}
          </Show>
        </>
      }
    >
      <ErrorNote message={error()} />
      <Show
        when={review()}
        fallback={
          <form
            ref={(el) => (fields = el)}
            class="studio-param-form"
            onSubmit={(event) => {
              event.preventDefault();
              toReview();
            }}
          >
            <Show
              when={remote}
              fallback={
                <>
                  <Field label={ps("mcp.command")} hint={(source.command ?? "").includes(SECRET_MASK) ? ps("mcp.edit.hiddenPart") : undefined}>
                    <input
                      class="settings-input"
                      type="text"
                      autocomplete="off"
                      spellcheck={false}
                      value={form().command}
                      onInput={(event) => {
                        const command = event.currentTarget.value;
                        setForm((prev) => ({ ...prev, command }));
                      }}
                    />
                  </Field>
                  <Field
                    label={ps("mcp.edit.args")}
                    hint={!linesFit ? ps("mcp.edit.argsFixed") : hasHiddenPart ? ps("mcp.edit.hiddenPart") : ps("mcp.edit.argsHint")}
                  >
                    <textarea
                      class="settings-input studio-textarea"
                      spellcheck={false}
                      readonly={!linesFit}
                      value={form().args}
                      onInput={(event) => {
                        const args = event.currentTarget.value;
                        setForm((prev) => ({ ...prev, args }));
                      }}
                    />
                  </Field>
                </>
              }
            >
              <Field label={ps("mcp.url")} hint={hasHiddenPart ? ps("mcp.edit.hiddenPart") : undefined}>
                <input
                  class="settings-input"
                  type="text"
                  inputmode="url"
                  autocomplete="off"
                  spellcheck={false}
                  value={form().url}
                  onInput={(event) => {
                    const url = event.currentTarget.value;
                    setForm((prev) => ({ ...prev, url }));
                  }}
                />
              </Field>
            </Show>
            <Show when={problemText()}>
              {(text) => <span class="studio-field__error" role="alert">{text()}</span>}
            </Show>
            <p class="mcp-server-row__label">{remote ? ps("mcp.edit.headers") : ps("mcp.edit.env")}</p>
            <For each={form().rows} keyed={(r) => r.id}>
              {(row) => {
                const label = () => (row().key ? visibleText(row().key) : ps("mcp.edit.value"));
                const setValue = (value: string) => setForm((prev) => setEditRow(prev, row().id, { value }));
                return (
                  <div class="studio-field" role="group" aria-label={label()}>
                    <Show
                      when={row().stored}
                      fallback={
                        <input
                          class="settings-input"
                          type="text"
                          autocomplete="off"
                          spellcheck={false}
                          aria-label={ps("mcp.edit.name")}
                          placeholder={ps("mcp.edit.name")}
                          value={row().key}
                          onInput={(event) => {
                            const key = event.currentTarget.value;
                            setForm((prev) => setEditRow(prev, row().id, { key }));
                          }}
                        />
                      }
                    >
                      <span class="studio-field__label studio-isolate">{visibleText(row().key)}</span>
                    </Show>
                    {/* a new value may be a secret too, so it is hidden until "Show" */}
                    <Show
                      when={row().secret || !row().stored}
                      fallback={
                        <input
                          class="settings-input"
                          type="text"
                          autocomplete="off"
                          spellcheck={false}
                          aria-label={label()}
                          value={row().value}
                          onInput={(event) => setValue(event.currentTarget.value)}
                        />
                      }
                    >
                      <SettingsSecretInput
                        ariaLabel={row().secret ? `${label()}: ${ps("mcp.edit.keepSecret")}` : label()}
                        value={row().value}
                        placeholder={row().secret ? ps("mcp.edit.keepSecret") : ps("mcp.secretPlaceholder")}
                        visible={shown()[row().id] === true}
                        toggleLabel={shown()[row().id] ? ps("mcp.hide") : ps("mcp.show")}
                        onInput={setValue}
                        onToggle={() => {
                          const id = row().id;
                          setShown((prev) => ({ ...prev, [id]: !prev[id] }));
                        }}
                      />
                    </Show>
                    <Show when={problemText(row().id)}>
                      {(text) => <span class="studio-field__error" role="alert">{text()}</span>}
                    </Show>
                    <div>
                      <button
                        type="button"
                        class="btn btn--sm btn--ghost"
                        aria-label={`${ps("common.remove")}: ${label()}`}
                        onClick={() => {
                          const id = row().id;
                          setForm((prev) => removeEditRow(prev, id));
                        }}
                      >
                        {ps("common.remove")}
                      </button>
                    </div>
                  </div>
                );
              }}
            </For>
            <div>
              <button type="button" class="btn btn--sm" onClick={() => setForm((prev) => addEditRow(prev))}>
                <Icon name="plus" />
                {remote ? ps("mcp.edit.addHeader") : ps("mcp.edit.addEnv")}
              </button>
            </div>
            {/* Enter submits a form only when it has a submit button */}
            <button type="submit" hidden tabindex="-1" aria-hidden="true" />
          </form>
        }
      >
        {(r) => {
          const p = () => r().preview;
          const labels = () => editReviewLabels(p());
          return (
            <>
              <ReviewTarget of={p()} runLabel={ps(labels().run)} connectLabel={ps(labels().connect)} />
              <Show when={p().env.length > 0}>
                <div class="studio-env">
                  <ReviewLines lines={reviewLines(p().env, [])} />
                </div>
              </Show>
              <Show
                when={p().changed}
                fallback={<p class="studio-note" role="status">{ps("mcp.edit.noChange")}</p>}
              >
                <Show when={p().commandAvailable === false}>
                  <ErrorNote message={ps("mcp.missingCommand", { cmd: visibleText(firstCommandWord(p().commandLine)) })} />
                </Show>
                <Show when={p().clearsAutoApprove}>
                  <p class="studio-note studio-warn-text">{ps("mcp.edit.clearsAuto")}</p>
                </Show>
                <p class="studio-note">{p().restarts ? ps("mcp.edit.restarts") : ps("mcp.edit.staysOff")}</p>
                <p class="studio-note" data-testid="mcp-review-secrets-note">{ps("mcp.reviewShowsSecrets")}</p>
              </Show>
            </>
          );
        }}
      </Show>
    </StudioDialog>
  );
}
