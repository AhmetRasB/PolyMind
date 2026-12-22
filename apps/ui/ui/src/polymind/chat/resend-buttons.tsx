// POLYMIND: retry / edit buttons in the footer of a user message.
import { Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { ct } from "./i18n.ts";
import { canResend, resendMessage } from "./resend.ts";

export function ResendButtons(props: { sessionKey?: string; text?: string; disabled?: boolean }) {
  return (
    <Show when={props.text?.trim() && !props.disabled && canResend(props.sessionKey)}>
      <openclaw-tooltip prop:content={ct("msg.retryTitle")}>
        <button
          class="chat-footer-btn"
          type="button"
          data-polymind-resend="send"
          aria-label={ct("msg.retry")}
          onClick={() => resendMessage(props.sessionKey, props.text ?? "", "send")}
        >
          <Icon name="refresh" />
        </button>
      </openclaw-tooltip>
      <openclaw-tooltip prop:content={ct("msg.editTitle")}>
        <button
          class="chat-footer-btn"
          type="button"
          data-polymind-resend="edit"
          aria-label={ct("msg.edit")}
          onClick={() => resendMessage(props.sessionKey, props.text ?? "", "edit")}
        >
          <Icon name="pencil" />
        </button>
      </openclaw-tooltip>
    </Show>
  );
}
