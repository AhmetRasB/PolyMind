// POLYMIND: a small neutral "answered by <model>" note in the footer of an answer that came from a fallback model.
import { Show } from "solid-js";
import { ct } from "./i18n.ts";
import { groupRoute } from "./route-info.ts";

export function RouteNote(props: { messages: readonly { message: unknown }[] }) {
  const route = () => groupRoute(props.messages);
  return (
    <Show when={route()}>
      {(r) => (
        <span class="chat-message-source" data-polymind-route title={r().message || undefined}>
          {ct("route.answeredBy", { model: r().answered })}
        </span>
      )}
    </Show>
  );
}
