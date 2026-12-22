// POLYMIND: Connected apps. MCP servers, command-line agents, channels, the local API and local model runtimes in one list.
import { createMemo, For, Show } from "solid-js";
import { SettingsRow, SettingsSection, SettingsStatus } from "../../components/solid/settings-ui.tsx";
import { useApplication } from "../../lib/reactive/context.ts";
import { appStateKind } from "./logic.ts";
import { loadOnce } from "./rpc.ts";
import { ta, type AccessStringKey } from "./strings.ts";
import { PageShell } from "./ui.tsx";

type Item = { id: string; kind: string; name: string; state: string; detail: string | null; count: number | null; route: string; query: string | null; sub?: string };
const KINDS = ["mcp", "cli", "channel", "api", "runtime"] as const;

export function AppsPage() {
  const app = useApplication();
  const o = loadOnce<{ items: Item[] }>("polymind.apps.list");
  const items = () => o.data()?.items ?? [];
  const ok = createMemo(() => items().filter((i) => i.state === "ok").length);
  const group = (kind: string) => items().filter((i) => i.kind === kind);

  const meta = (i: Item): string[] => {
    const out: string[] = [];
    if (i.sub) {
      out.push(i.sub);
    }
    if (i.count !== null && i.count !== undefined) {
      out.push(i.kind === "mcp" ? ta("appTools", { n: i.count }) : i.kind === "channel" ? ta("appMessages", { n: i.count }) : ta("appModels", { n: i.count }));
    }
    if (i.detail && i.state !== "error" && i.kind !== "api") {
      out.push(ta("appVersion", { v: i.detail }));
    }
    if (i.detail && i.kind === "api" && i.state === "ok") {
      out.push(i.detail);
    }
    return out;
  };

  // The server names its own API row in English ("Local API"); the UI names it in its language.
  const nameOf = (i: Item): string => (i.kind === "api" && i.id === "api" ? ta("appKind_api") : i.name);
  const open = (i: Item) => app.navigate(i.route as Parameters<typeof app.navigate>[0], i.query ? { search: `?${i.query}` } : undefined);
  const configureLabel = (route: string): string => {
    const key = `appConfigure_${route.replace(/-/g, "_")}` as AccessStringKey;
    return ta(key);
  };

  return (
    <PageShell
      name="apps"
      top
      method="polymind.apps.list"
      intro={ta("appIntro")}
      error={o.error()}
      onRetry={() => void o.reload()}
      ready={o.data() !== null}
      actions={
        <button type="button" class="btn btn--sm" disabled={o.loading()} onClick={() => void o.reload()}>
          {ta("refresh")}
        </button>
      }
    >
      <Show when={items().length > 0} fallback={<p class="pm-acc-hint">{ta("appEmpty")}</p>}>
        <p class="pm-acc-hint" role="status">{ta("appSummary", { ok: ok(), n: items().length })}</p>
      </Show>
      <For each={[...KINDS]} keyed={(k) => k}>
        {(kind) => (
          <Show when={group(kind()).length > 0 || kind() === "mcp" || kind() === "channel"}>
            <SettingsSection title={ta(`appKind_${kind()}` as AccessStringKey)} count={group(kind()).length}>
              <Show
                when={group(kind()).length > 0}
                fallback={<SettingsRow title={ta(`appKindEmpty_${kind()}` as AccessStringKey)} />}
              >
                <For each={group(kind())} keyed={(i) => i.id}>
                  {(i) => (
                    <SettingsRow
                      title={
                        <span class="pm-acc-title">
                          {nameOf(i())}
                          <SettingsStatus kind={appStateKind(i().state)} label={i().kind === "cli" && i().state === "idle" ? ta("appState_signedout") : ta(`appState_${i().state}` as AccessStringKey)} />
                        </span>
                      }
                      description={
                        <>
                          <Show when={meta(i()).length > 0}>
                            <span class="pm-acc-meta">
                              <For each={meta(i())} keyed={(m) => m}>
                                {(m) => <span>{m()}</span>}
                              </For>
                            </span>
                          </Show>
                          <Show when={i().state === "error" && i().detail}>
                            <span class="pm-acc-meta pm-acc-meta--error">{i().detail}</span>
                          </Show>
                        </>
                      }
                      control={
                        <button type="button" class="btn btn--sm" onClick={() => open(i())}>
                          {configureLabel(i().route)}
                        </button>
                      }
                    />
                  )}
                </For>
              </Show>
            </SettingsSection>
          </Show>
        )}
      </For>
    </PageShell>
  );
}
