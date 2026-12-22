// POLYMIND: small token counter in the chat header (tokens used so far in this session). It follows the server's
// `sessions.changed` events live, for every chat, not only Main.
import { createSignal, onSettled, Show } from "solid-js";
import { formatCompactTokenCount } from "../../lib/format.ts";
import { useOptionalApplication } from "../../lib/reactive/context.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { ct } from "./i18n.ts";
import { shownTokens, tokensFromSessionEvent, type LiveTokens } from "./token-live.ts";
import "../coding/coding.css";

export function TokenBadge(props: {
  totalTokens?: number | null;
  sessionKey?: string | null;
  sessionId?: string | null;
}) {
  const app = useOptionalApplication();
  const [live, setLive] = createSignal<LiveTokens | null>(null, { ownedWrite: true });
  if (app) {
    onSettled(() =>
      app.gateway.subscribeEvents((frame) => {
        const key = props.sessionKey ?? "";
        const n = tokensFromSessionEvent(frame as { event: string; payload?: unknown }, {
          key,
          sessionId: props.sessionId,
        });
        if (n !== null && key) {
          setLive({ key, count: n, base: props.totalTokens });
        }
      }),
    );
  }
  const count = () => shownTokens(live(), props.sessionKey ?? "", props.totalTokens);
  return (
    <Show when={count()}>
      {(n) => (
        <span class="polymind-mode-badge" data-polymind-token-badge title={ct("msg.tokens", { count: n().toLocaleString(String(getLocale() ?? "en")) })}>
          {ct("msg.tokens", { count: formatCompactTokenCount(n()) })}
        </span>
      )}
    </Show>
  );
}
