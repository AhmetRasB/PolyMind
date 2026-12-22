// POLYMIND: small shared pieces of the Code view.
import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import "../../components/modal-dialog.tsx";
import { DialogHeader } from "../../components/solid/dialog-header.tsx";

export function IdeDialog(props: {
  label: string;
  description?: JSX.Element;
  width?: number;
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
      style={{ "--openclaw-modal-width": `${props.width ?? 520}px` }}
      onModal-cancel={(event: Event) => {
        event.preventDefault();
        props.onClose();
      }}
    >
      <div class="oc-dialog ide-dialog">
        <DialogHeader title={props.label} description={props.description} onClose={props.onClose} />
        <div class="oc-dialog__body">{props.children}</div>
        <Show when={props.footer}>
          <openclaw-modal-actions class="oc-dialog__footer">{props.footer}</openclaw-modal-actions>
        </Show>
      </div>
    </openclaw-modal-dialog>
  );
}
