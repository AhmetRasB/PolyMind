// POLYMIND: Remote access building blocks: the modal shell, the scope chooser and selector, the dangerous-approvals toggle.
import type { JSX } from "@solidjs/web";
import { For, Show } from "solid-js";
import "../../components/modal-dialog.tsx";
import { DialogHeader } from "../../components/solid/dialog-header.tsx";
import { REMOTE_SCOPES, type RemoteScope, dangerousFlagApplies } from "./remote-logic.ts";
import { rs, type RemoteStringKey } from "./remote-strings.ts";
import "./access.css";
import "./remote.css";

/** The same modal the Projects page and settings use, with a header, a scrolling body and an action footer. */
export function RemoteDialog(props: {
  title: string;
  description?: JSX.Element;
  width?: string;
  /** Esc, the close button and a click outside call this. Omit `closable` to keep the dialog open (a decision is required). */
  onClose: () => void;
  closable?: boolean;
  initialFocus?: () => HTMLElement | null;
  footer?: JSX.Element;
  children?: JSX.Element;
  class?: string;
  testId?: string;
}) {
  return (
    <openclaw-modal-dialog
      label={props.title}
      description={typeof props.description === "string" ? props.description : undefined}
      style={{ "--openclaw-modal-width": props.width ?? "520px" }}
      prop:initialFocus={props.initialFocus}
      onModal-cancel={(event: Event) => {
        event.preventDefault();
        props.onClose();
      }}
    >
      <div class={["oc-dialog", "pm-rm-dialog", props.class]} data-testid={props.testId}>
        <DialogHeader title={props.title} description={props.description} onClose={props.closable === false ? undefined : props.onClose} />
        <div class="oc-dialog__body pm-rm-dialog__body">{props.children}</div>
        <Show when={props.footer}>
          <openclaw-modal-actions class="oc-dialog__footer">{props.footer}</openclaw-modal-actions>
        </Show>
      </div>
    </openclaw-modal-dialog>
  );
}

export function scopeLabel(scope: RemoteScope): string {
  return rs(`scope_${scope}` as RemoteStringKey);
}

export function scopeHelp(scope: RemoteScope): string {
  return rs(`scopeHelp_${scope}` as RemoteStringKey);
}

/** Radio list with one line of help per level (pairing dialog). */
export function ScopeChooser(props: { value: RemoteScope; onChange: (scope: RemoteScope) => void; name: string }) {
  return (
    <div class="pm-rm-scopes" role="radiogroup" aria-label={rs("pairScopeLabel")}>
      <For each={REMOTE_SCOPES}>
        {(scope) => (
          <label class="pm-rm-scope" data-selected={props.value === scope ? "" : undefined}>
            <input type="radio" name={props.name} value={scope} checked={props.value === scope} onChange={() => props.onChange(scope)} />
            <span class="pm-rm-scope__text">
              <span class="pm-rm-scope__title">{scopeLabel(scope)}</span>
              <span class="pm-rm-scope__help">{scopeHelp(scope)}</span>
            </span>
          </label>
        )}
      </For>
    </div>
  );
}

/** Compact selector for the phone list. */
export function ScopeSelect(props: { value: RemoteScope; onChange: (scope: RemoteScope) => void; disabled?: boolean; label: string }) {
  return (
    <select
      class="input pm-rm-select"
      aria-label={props.label}
      title={scopeHelp(props.value)}
      disabled={props.disabled}
      value={props.value}
      onChange={(e) => {
        // Controlled: the select keeps showing the saved scope until the desktop confirms the change (a failed save or a
        // cancelled confirmation must not leave the new level on screen).
        const want = e.currentTarget.value as RemoteScope;
        e.currentTarget.value = props.value;
        props.onChange(want);
      }}
    >
      <For each={REMOTE_SCOPES}>{(scope) => <option value={scope}>{scopeLabel(scope)}</option>}</For>
    </select>
  );
}

/** "Also allow approving dangerous actions": off by default, with its warning text. */
export function DangerousToggle(props: {
  checked: boolean;
  scope: RemoteScope;
  onChange: (on: boolean) => void;
  disabled?: boolean;
  label: string;
  help: string;
  /** Shown instead of `help` while the box is ticked (what being on means). */
  helpOn?: string;
  idPrefix: string;
}) {
  const applies = () => dangerousFlagApplies(props.scope);
  return (
    <div class="pm-rm-danger" data-on={props.checked ? "" : undefined}>
      <label class="pm-rm-danger__label">
        <input
          id={`${props.idPrefix}-box`}
          type="checkbox"
          class="oc-checkbox"
          checked={props.checked}
          disabled={props.disabled || !applies()}
          aria-describedby={`${props.idPrefix}-help`}
          onChange={(e) => {
            // Controlled: the box shows what the owner decides (a cancelled confirmation must leave it unticked).
            const want = e.currentTarget.checked;
            e.currentTarget.checked = props.checked;
            props.onChange(want);
          }}
        />
        <span>{props.label}</span>
      </label>
      <span id={`${props.idPrefix}-help`} class="pm-rm-danger__help">
        {applies() ? (props.checked && props.helpOn ? props.helpOn : props.help) : rs("dangerousNeedsApprove")}
      </span>
    </div>
  );
}
