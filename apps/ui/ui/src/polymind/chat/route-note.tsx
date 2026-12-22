// POLYMIND: a small neutral "Answered by <model> · <reason>" note in the footer of an answer that came from a
// fallback model. The full reason is the tooltip.
import { Show } from "solid-js";
import { answerStatsText, answerStatsTitle, groupAnswerStats } from "./answer-stats.ts";
import { groupRoute, routeNoteText, routeNoteTitle } from "./route-info.ts";

export function RouteNote(props: { messages: readonly { message: unknown }[] }) {
  const route = () => groupRoute(props.messages);
  return (
    <Show when={route()}>
      {(r) => (
        <span class="chat-message-source" data-polymind-route title={routeNoteTitle(r()) || undefined}>
          {routeNoteText(r())}
        </span>
      )}
    </Show>
  );
}

// POLYMIND: provider/model, tokens, time to first token and speed of an answer, always visible in its footer.
export function AnswerStatsNote(props: { messages: readonly { message: unknown }[] }) {
  const stats = () => groupAnswerStats(props.messages);
  return (
    <Show when={stats()}>
      {(s) => (
        <span class="chat-message-source" data-polymind-answer-stats title={answerStatsTitle(s())}>
          {answerStatsText(s())}
        </span>
      )}
    </Show>
  );
}
