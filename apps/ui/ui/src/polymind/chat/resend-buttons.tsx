// POLYMIND: retry / edit buttons in the footer of a user message.
import { Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { useOptionalApplication } from "../../lib/reactive/context.ts";
import { showToast } from "../../lib/toast.ts";
import { ct } from "./i18n.ts";
import { canResend, messageIdOf, resendMessage, retryInPlace } from "./resend.ts";

export function ResendButtons(props: { sessionKey?: string; text?: string; disabled?: boolean }) {
  const app = useOptionalApplication();
  const retry = async (button: Element) => {
    const client = app?.gateway.snapshot.client;
    const failure = await retryInPlace(client ? (method, params) => client.request(method, params) : undefined, {
      sessionKey: props.sessionKey ?? "",
      messageId: messageIdOf(button),
      text: props.text ?? "",
    });
    if (failure) {
      showToast({ message: failure, severity: "error" });
    }
  };
  return (
    <Show when={props.text?.trim() && !props.disabled && canResend(props.sessionKey)}>
      <openclaw-tooltip prop:content={ct("msg.retryTitle")}>
        <button
          class="chat-footer-btn"
          type="button"
          data-polymind-resend="send"
          aria-label={ct("msg.retry")}
          onClick={(event) => void retry(event.currentTarget)}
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
