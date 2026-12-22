// POLYMIND: the "This computer" / "This screen" marker next to a Devices entry's name. See self-marker.ts.
import { Show } from "solid-js";
import { selfMarkerFor, selfMarkerLabel, selfMarkerTitle } from "./self-marker.ts";
import "./devices.css";

export function SelfMarkerBadge(props: { id: string; selfInstanceId?: string | null }) {
  const marker = () => selfMarkerFor(props.id, props.selfInstanceId);
  return (
    <Show when={marker()}>
      {(current) => (
        <span class="pm-dev-self" data-testid="device-self-marker" data-marker={current()} title={selfMarkerTitle(current())}>
          {selfMarkerLabel(current())}
        </span>
      )}
    </Show>
  );
}
