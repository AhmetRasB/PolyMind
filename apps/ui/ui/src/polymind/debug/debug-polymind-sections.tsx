// POLYMIND: sections the Debug page adds on top of the upstream ones.
import { For, Show } from "solid-js";
import {
  SettingsEmpty,
  SettingsRow as Row,
  SettingsSection as Section,
  SettingsStatus as Status,
} from "../../components/solid/settings-ui.tsx";
import { formatTimeMs } from "../../lib/format.ts";
import type { PolymindDebugSnapshot } from "./debug-snapshot.ts";
import { td } from "./strings.ts";
import "./debug-sections.css";

export function PolymindDebugSections(props: { snapshot: PolymindDebugSnapshot | null }) {
  return (
    <Show when={props.snapshot}>
      {(snapshot) => (
        <>
          <Section
            title={td("errorsTitle")}
            description={td("errorsSubtitle")}
            count={snapshot().rpc.errors.length}
          >
            <Row
              info
              title={td("requestStats", {
                calls: snapshot().rpc.calls,
                failed: snapshot().rpc.failed,
              })}
              description={
                snapshot().rpc.tracked ? undefined : td("errorsNotTracked")
              }
              control={
                <Status
                  kind={snapshot().rpc.failed > 0 ? "warn" : "ok"}
                  label={snapshot().rpc.failed > 0 ? String(snapshot().rpc.failed) : "0"}
                />
              }
            />
            <For
              each={snapshot().rpc.errors}
              fallback={<SettingsEmpty message={td("errorsEmpty")} />}
            >
              {(error) => (
                <Row
                  info
                  stacked
                  title={<span class="mono">{error.method}</span>}
                  description={`${formatTimeMs(error.ts, undefined, "")} · ${error.code}`}
                  control={<span class="mono debug-error-message">{error.message}</span>}
                />
              )}
            </For>
            <Show when={snapshot().rpc.unknownMethods.length > 0}>
              <Row info title={td("unknownTitle")} />
              <For each={snapshot().rpc.unknownMethods}>
                {(unknown) => (
                  <Row
                    info
                    title={<span class="mono">{unknown.method}</span>}
                    description={formatTimeMs(unknown.lastAt, undefined, "")}
                    control={<Status kind="muted" label={unknown.count === 1 ? td("unknownCountOne") : td("unknownCount", { count: unknown.count })} />}
                  />
                )}
              </For>
            </Show>
          </Section>
          <Section title={td("logsTitle")}>
            <Row
              info
              title={
                snapshot().logs.captureInstalled
                  ? td("logsValue", {
                      buffered: snapshot().logs.buffered,
                      capacity: snapshot().logs.capacity,
                    })
                  : td("logsNotInstalled")
              }
              description={
                snapshot().logs.dropped > 0
                  ? snapshot().logs.dropped === 1
                    ? td("logsDroppedOne")
                    : td("logsDropped", { count: snapshot().logs.dropped })
                  : undefined
              }
              control={
                <Status
                  kind={snapshot().logs.captureInstalled ? "ok" : "warn"}
                  label={td("logLevelCounts", {
                    error: snapshot().logs.levels.error ?? 0,
                    warn: snapshot().logs.levels.warn ?? 0,
                  })}
                />
              }
            />
          </Section>
        </>
      )}
    </Show>
  );
}
