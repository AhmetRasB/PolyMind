// Modal shell shared by the coding screens: the same dialog the Projects page and settings use.
import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";
import "../../components/modal-dialog.tsx";
import { DialogHeader } from "../../components/solid/dialog-header.tsx";
import "./coding.css";

export function CodingDialog(props: {
  title: string;
  description?: JSX.Element;
  /** CSS width of the dialog, e.g. "560px". */
  width?: string;
  onClose: () => void;
  /** Esc (the modal's cancel); defaults to onClose. */
  onCancel?: () => void;
  footer?: JSX.Element;
  children?: JSX.Element;
  class?: string;
}) {
  return (
    <openclaw-modal-dialog
      label={props.title}
      style={{ "--openclaw-modal-width": props.width ?? "560px" }}
      onModal-cancel={(event: Event) => {
        event.preventDefault();
        (props.onCancel ?? props.onClose)();
      }}
    >
      <div class={["oc-dialog", "polymind-dialog", props.class]}>
        <DialogHeader title={props.title} description={props.description} onClose={props.onClose} />
        <div class="oc-dialog__body">{props.children}</div>
        <Show when={props.footer}>
          <openclaw-modal-actions class="oc-dialog__footer">{props.footer}</openclaw-modal-actions>
        </Show>
      </div>
    </openclaw-modal-dialog>
  );
}
