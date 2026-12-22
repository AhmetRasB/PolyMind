// POLYMIND: small token counter in the chat header (tokens used so far in this session).
import { Show } from "solid-js";
import { formatCompactTokenCount } from "../../lib/format.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { ct } from "./i18n.ts";
import "../coding/coding.css";

export function TokenBadge(props: { totalTokens?: number | null }) {
  const count = () => {
    const n = props.totalTokens;
    return typeof n === "number" && Number.isFinite(n) && n > 0 ? n : null;
  };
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
