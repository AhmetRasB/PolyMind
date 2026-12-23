// POLYMIND: "Stopped before an answer" with a Retry under a user message the user stopped before any answer (S1-33).
import { Show } from "solid-js";
import { ct } from "./i18n.ts";
import { canResend, resendMessage } from "./resend.ts";
import { groupUnanswered } from "./unanswered.ts";

export function UnansweredNote(props: {
  messages: readonly { message: unknown }[];
  sessionKey?: string;
  text?: string;
  disabled?: boolean;
}) {
  const reason = () => groupUnanswered(props.messages);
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
          onClick={() => resendMessage(props.sessionKey, props.text ?? "", "send")}
        >
          {ct("unanswered.retry")}
        </button>
      </Show>
    </Show>
  );
}
