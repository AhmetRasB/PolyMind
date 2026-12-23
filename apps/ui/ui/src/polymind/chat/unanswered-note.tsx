// POLYMIND: "Stopped before an answer" with a Retry under a user message the user stopped before any answer (S1-33).
import { Show } from "solid-js";
import { ct } from "./i18n.ts";
import { useOptionalApplication } from "../../lib/reactive/context.ts";
import { showToast } from "../../lib/toast.ts";
import { canResend, messageIdOf, resendMessage, retryInPlace } from "./resend.ts";
import { groupUnanswered } from "./unanswered.ts";

export function UnansweredNote(props: {
  messages: readonly { message: unknown }[];
  sessionKey?: string;
  text?: string;
  disabled?: boolean;
}) {
  const reason = () => groupUnanswered(props.messages);
  const app = useOptionalApplication();
  // Answers the question again in its place when it is stored; a message with no stored id is sent again.
  const retry = async (button: Element) => {
    const messageId = messageIdOf(button);
    if (!messageId) {
      resendMessage(props.sessionKey, props.text ?? "", "send");
      return;
    }
    const client = app?.gateway.snapshot.client;
    const failure = await retryInPlace(client ? (method, params) => client.request(method, params) : undefined, {
      sessionKey: props.sessionKey ?? "",
      messageId,
      text: props.text ?? "",
    });
    if (failure) {
      showToast({ message: failure, severity: "error" });
    }
  };
  return (
    <Show when={reason()}>
      <span class="chat-message-source" data-polymind-unanswered={reason()!} role="note">
        {ct("unanswered.stopped")}
      </span>
      <Show when={props.text?.trim() && !props.disabled && canResend(props.sessionKey)}>
        <button
          class="btn btn--sm"
          type="button"
          data-polymind-unanswered-retry
          onClick={(event) => void retry(event.currentTarget)}
        >
          {ct("unanswered.retry")}
        </button>
      </Show>
    </Show>
  );
}
