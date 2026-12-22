import {
  Errored,
  Show,
  action,
  createMemo,
  createOptimistic,
  createSignal,
  onSettled,
} from "solid-js";
import type { ApplicationGateway } from "../app/gateway.ts";
import { formatUiError, UserFacingError } from "../lib/format-error.ts";
import { clearCompositionEnd, isComposingKeyboardEvent, recordCompositionEnd } from "../lib/ime.ts";
import { projectGateway } from "../lib/reactive/application.ts";
import { t } from "../lib/reactive/i18n.ts";
import { abortOnHistoryNavigation, clipToCharacters, nativeMaxLength } from "./dialog-guards.ts";
import { withPromiseModalHost } from "./promise-modal-host.ts";
import { DialogHeader } from "./solid/dialog-header.tsx";
import { InlineAlert } from "./solid/inline-alert.tsx";

type InputDialogOptions = {
  title: string;
  label?: string;
  defaultValue?: string;
  draftValue?: string;
  submitLabel?: string;
  cancelLabel?: string;
  signal?: AbortSignal;
  gateway?: ApplicationGateway;
  requireValue?: boolean;
  requireChange?: boolean;
  /** Longest value the field accepts, in characters (typing and pasting stop there). */
  maxLength?: number;
  canSubmit?: () => boolean;
  submit?: (value: string) => Promise<string | null>;
};

let inputActive = false;

export function showInputDialog(options: InputDialogOptions): Promise<string | null> {
  if (inputActive) {
    return Promise.resolve(null);
  }
  inputActive = true;
  // POLYMIND: shell (browser Back closes the dialog)
  const history = abortOnHistoryNavigation(options.signal);
  return withPromiseModalHost<string | null>({ signal: history.signal, value: null }, (modal) =>
    modal.render(() => renderInputDialog(options, modal.finish, () => modal.settled)),
  ).finally(() => {
    history.dispose();
    inputActive = false;
  });
}

function renderInputDialog(
  options: InputDialogOptions,
  finish: (value: string | null) => void,
  settled: () => boolean,
) {
  const gateway = options.gateway ? projectGateway(options.gateway) : undefined;
  let input!: HTMLInputElement;
  let submitting = false;
  const [saving, setSaving] = createOptimistic(false);
  const [completion, setCompletion] = createSignal<Promise<string | null>>();
  const message = createMemo(() => completion() ?? null, { loadingValue: null });
  const invalid = createMemo(
    () =>
      completion()?.then(
        (value) => Boolean(value),
        () => true,
      ) ?? false,
    { loadingValue: false },
  );
  const [rawValue, setRawValue] = createSignal(options.draftValue ?? options.defaultValue ?? "");
  const entryValue = (raw: string) => (options.requireValue ? raw.trim() : raw);
  const submitBlocked = (raw: string) => {
    const value = entryValue(raw);
    const connected = gateway?.read().snapshot.phase === "connected";
    const canSubmit = options.canSubmit?.();
    return (
      canSubmit === false ||
      (gateway !== undefined && !connected && canSubmit !== true) ||
      (options.requireValue === true && !value.length) ||
      (options.requireChange === true && value === (options.defaultValue ?? ""))
    );
  };
  const presentSubmission = action(function* (
    value: string,
    result: Promise<string | null>,
  ): Generator<Promise<string | null>, void, string | null> {
    setSaving(true);
    try {
      if ((yield result) === null && !settled()) {
        finish(value);
      }
    } finally {
      submitting = false;
      onSettled(() => {
        if (!settled()) {
          input.focus();
        }
      });
    }
  });
  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (settled() || submitting || submitBlocked(input.value)) {
      return;
    }
    const value = entryValue(input.value);
    const submitValue = options.submit;
    if (!submitValue) {
      finish(value);
      return;
    }
    submitting = true;
    let result: Promise<string | null>;
    try {
      result = submitValue(value);
    } catch (error) {
      result = Promise.reject(
        error instanceof Error ? error : new UserFacingError(formatUiError(error)),
      );
    }
    void setCompletion(result);
    void result.catch(() => undefined);
    await Promise.resolve();
    if (!settled()) {
      await presentSubmission(value, result);
    }
  }
  return (
    <openclaw-modal-dialog
      prop:initialFocus={() => input}
      label={options.title}
      description={options.label ?? options.title}
      onModal-cancel={(event: Event) => {
        if (submitting) {
          event.preventDefault();
        } else {
          finish(null);
        }
      }}
    >
      <form
        class="oc-dialog input-dialog"
        onCompositionEnd={recordCompositionEnd}
        onFocusOut={clearCompositionEnd}
        onKeyUp={clearCompositionEnd}
        onKeyDown={(event) => {
          if (event.key === "Enter" && isComposingKeyboardEvent(event)) {
            event.preventDefault();
          }
        }}
        onSubmit={(event) => {
          void submit(event).catch(() => undefined);
        }}
      >
        <DialogHeader title={options.title} closeDisabled={saving()} onClose={() => finish(null)} />
        <div class="oc-dialog__body">
          <label class="field">
            <span class={{ "sr-only": !options.label || options.label === options.title }}>
              {options.label ?? options.title}
            </span>
            <input
              ref={(element) => {
                input = element;
              }}
              name="value"
              type="text"
              autocomplete="off"
              spellcheck="false"
              value={rawValue()}
              maxlength={nativeMaxLength(options.maxLength)}
              disabled={saving()}
              aria-invalid={!saving() && invalid() ? "true" : undefined}
              onInput={(event) => {
                // POLYMIND: the limit counts characters, not UTF-16 units (emoji names were cut in half)
                const field = event.currentTarget;
                const clipped = clipToCharacters(field.value, options.maxLength);
                if (clipped !== field.value) {
                  field.value = clipped;
                }
                setRawValue(clipped);
              }}
              autofocus
            />
          </label>
          <Show when={!saving()}>
            <Errored
              fallback={(error) => (
                <InlineAlert tone="danger" role="alert">
                  {formatUiError(error())}
                </InlineAlert>
              )}
            >
              <Show when={message()}>
                <InlineAlert tone="danger" role="alert">
                  {message()}
                </InlineAlert>
              </Show>
            </Errored>
          </Show>
        </div>
        <openclaw-modal-actions class="oc-dialog__footer">
          <button type="button" class="btn" disabled={saving()} onClick={() => finish(null)}>
            {options.cancelLabel ?? t("common.cancel")}
          </button>
          <button
            type="submit"
            class="btn primary"
            disabled={saving() || submitBlocked(rawValue())}
          >
            {options.submitLabel ?? t("common.save")}
          </button>
        </openclaw-modal-actions>
      </form>
    </openclaw-modal-dialog>
  );
}
