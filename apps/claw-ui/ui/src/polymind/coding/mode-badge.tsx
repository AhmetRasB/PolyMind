// Session header: which mode the chat is in. Plan is the engine's read-only mode.
import { Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { pt } from "./i18n.ts";
import { usePolymindGateway } from "./rpc.ts";
import "./coding.css";

export function ModeBadge(props: { permissionMode?: string | null }) {
  const gateway = usePolymindGateway();
  const plan = () => props.permissionMode === "read-only";
  return (
    <Show when={gateway.advertised("polymind.mode.set")}>
      <span class={["polymind-mode-badge", { "polymind-mode-badge--plan": plan() }]} data-polymind-mode-badge={plan() ? "plan" : "act"} role="status">
        <Icon name={plan() ? "listTodo" : "zap"} />
        {plan() ? pt("mode.header.plan") : pt("mode.header.act")}
      </span>
    </Show>
  );
}
