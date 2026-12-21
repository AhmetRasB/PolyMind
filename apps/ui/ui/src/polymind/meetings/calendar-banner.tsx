// POLYMIND: "Meeting starts in 5 minutes: Join / Record" banner. Mount it anywhere; the Meetings calendar panel does.
import { For, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { cal } from "./calendar-i18n.ts";
import { minutesUntil, type CalEvent } from "./calendar-logic.ts";

export function CalendarBanner(props: {
  events: CalEvent[];
  now: number;
  canRecord: boolean;
  busy: string | null;
  onJoin: (e: CalEvent) => void;
  onRecord: (e: CalEvent) => void;
  onDismiss: (e: CalEvent) => void;
}) {
  return (
    <Show when={props.events.length > 0}>
      <div class="calbanner" role="status" aria-live="polite">
        <For each={props.events} keyed={(e) => e.id}>
          {(e) => {
            const mins = () => minutesUntil(e(), props.now);
            const title = () => e().title || cal("row.noTitle");
            return (
              <div class="calbanner__row">
                <Icon name="calendarClock" />
                <span class="calbanner__text">{mins() > 0 ? cal("banner.title", { n: mins(), title: title() }) : cal("banner.now", { title: title() })}</span>
                <span class="calbanner__actions">
                  <Show when={e().joinUrl}>
                    <button type="button" class="btn btn--sm primary" onClick={() => props.onJoin(e())}>
                      {cal("row.join")}
                    </button>
                  </Show>
                  <Show when={props.canRecord}>
                    <button type="button" class="btn btn--sm" disabled={props.busy === e().id} onClick={() => props.onRecord(e())}>
                      {cal("row.record")}
                    </button>
                  </Show>
                  <button type="button" class="btn btn--sm btn--ghost" aria-label={cal("banner.dismiss")} title={cal("banner.dismiss")} onClick={() => props.onDismiss(e())}>
                    <Icon name="x" />
                  </button>
                </span>
              </div>
            );
          }}
        </For>
      </div>
    </Show>
  );
}
