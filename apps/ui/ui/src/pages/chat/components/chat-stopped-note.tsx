// POLYMIND: the marker under a reply that ended early (S1-32, S2-152). A reply the user stopped reads "Stopped" and,
// while it is the last one of the chat, offers Continue and Retry; any other early end reads "Interrupted".
import { Show } from "solid-js";
import { t } from "../../../lib/reactive/i18n.ts";
import { useOptionalApplication } from "../../../lib/reactive/context.ts";
import { showToast } from "../../../lib/toast.ts";
import { ct } from "../../../polymind/chat/i18n.ts";
import { canResend, resendMessage, retryInPlace } from "../../../polymind/chat/resend.ts";
import { assistantMessageIsStopped } from "../chat-assistant-reply.ts";

/** The question a stopped reply answers. `messageId` is null while the question is not stored yet. */
export type StoppedReplyQuestion = { text: string; messageId: string | null };

export function StoppedNote(props: {
  message: unknown;
  sessionKey?: string;
  question?: StoppedReplyQuestion;
}) {
  const app = useOptionalApplication();
  const stopped = () => assistantMessageIsStopped(props.message);
  const retry = async (question: StoppedReplyQuestion) => {
    if (!question.messageId) {
      resendMessage(props.sessionKey, question.text, "send");
      return;
    }
    const client = app?.gateway.snapshot.client;
    const failure = await retryInPlace(client ? (method, params) => client.request(method, params) : undefined, {
      sessionKey: props.sessionKey ?? "",
      messageId: question.messageId,
      text: question.text,
    });
    if (failure) {
      showToast({ message: failure, severity: "error" });
    }
  };
  return (
    <div
      class="chat-tasks-status chat-turn-recap chat-turn-recap--continuation"
      role="status"
      data-polymind-stopped={stopped() ? "" : undefined}
    >
      {stopped() ? ct("tool.stopped") : t("chat.composer.runInterrupted")}
      <Show when={stopped() && canResend(props.sessionKey) ? props.question : undefined}>
        {(question) => (
          <>
            {" "}
            <button
              class="btn btn--sm"
              type="button"
              data-polymind-stopped-continue
              onClick={() => resendMessage(props.sessionKey, t("common.continue"), "send")}
            >
              {t("common.continue")}
            </button>{" "}
            <Show when={question().text.trim()}>
              <button
                class="btn btn--sm"
                type="button"
                data-polymind-stopped-retry
                onClick={() => void retry(question())}
              >
                {t("common.retry")}
              </button>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
