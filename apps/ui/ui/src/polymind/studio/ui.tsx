// POLYMIND: small shared pieces of the Studio page (all built from existing Control UI components and classes).
import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import "../../components/modal-dialog.tsx";
import { DialogHeader } from "../../components/solid/dialog-header.tsx";
import { Icon } from "../../components/solid/icon.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { ps } from "./i18n.ts";
import "../../styles/config.css";
import "./studio.css";

export function StudioDialog(props: {
  label: string;
  description?: JSX.Element;
  width?: number;
  busy?: boolean;
  onClose: () => void;
  children?: JSX.Element;
  footer?: JSX.Element;
  /** The element that gets focus when the dialog opens (the dialog itself otherwise). */
  initialFocus?: () => HTMLElement | null;
}) {
  return (
    <openclaw-modal-dialog
      label={props.label}
      prop:initialFocus={() => props.initialFocus?.() ?? null}
      style={{ "--openclaw-modal-width": `${props.width ?? 560}px` }}
      onModal-cancel={(event: Event) => {
        event.preventDefault();
        if (!props.busy) {
          props.onClose();
        }
      }}
    >
      <div class="oc-dialog studio-dialog">
        <DialogHeader
          title={props.label}
          description={props.description}
          onClose={props.busy ? undefined : props.onClose}
        />
        <div class="oc-dialog__body">{props.children}</div>
        <Show when={props.footer}>
          <openclaw-modal-actions class="oc-dialog__footer">{props.footer}</openclaw-modal-actions>
        </Show>
      </div>
    </openclaw-modal-dialog>
  );
}

export function Badge(props: {
  kind?: "key" | "ok" | "muted" | "warn";
  children: JSX.Element;
  title?: string;
}) {
  return (
    <span class={["studio-badge", `studio-badge--${props.kind ?? "muted"}`]} title={props.title}>
      {props.children}
    </span>
  );
}

export function ErrorNote(props: { message: string | null; onRetry?: () => void }) {
  return (
    <Show when={props.message}>
      {(message) => (
        <InlineAlert
          tone="danger"
          role="alert"
          action={
            props.onRetry ? (
              <button type="button" class="btn btn--sm" onClick={() => props.onRetry?.()}>
                {ps("common.refresh")}
              </button>
            ) : undefined
          }
        >
          {message()}
        </InlineAlert>
      )}
    </Show>
  );
}

export function SearchField(props: {
  label: string;
  value: string;
  onInput: (value: string) => void;
  class?: string;
}) {
  return (
    <div class={["sessions-search", props.class]}>
      <span class="sessions-search__icon" aria-hidden="true">
        <Icon name="search" />
      </span>
      <input
        type="search"
        class="sessions-search__input"
        aria-label={props.label}
        placeholder={props.label}
        value={props.value}
        onInput={(event) => props.onInput(event.currentTarget.value)}
      />
    </div>
  );
}

export function Field(props: {
  label: string;
  hint?: JSX.Element;
  children: JSX.Element;
  class?: string;
}) {
  return (
    <label class={["studio-field", props.class]}>
      <span class="studio-field__label">{props.label}</span>
      {props.children}
      <Show when={props.hint}>
        <span class="studio-field__hint">{props.hint}</span>
      </Show>
    </label>
  );
}

export function Code(props: { children: JSX.Element; label?: string }) {
  return (
    <pre class="studio-code" aria-label={props.label}>
      <code>{props.children}</code>
    </pre>
  );
}
