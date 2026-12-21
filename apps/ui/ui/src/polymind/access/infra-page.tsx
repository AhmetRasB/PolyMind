// POLYMIND: Infrastructure. The local things Polymind depends on, with health and a fix hint per problem.
import { For, Show } from "solid-js";
import { SettingsRow, SettingsSection, SettingsStatus } from "../../components/solid/settings-ui.tsx";
import { useApplication } from "../../lib/reactive/context.ts";
import { checkStatusKind, fixKey, formatBytes, INFRA_GROUPS, INFRA_LINK, type Check } from "./logic.ts";
import { loadOnce } from "./rpc.ts";
import { ACCESS_STRINGS, ta, type AccessStringKey } from "./strings.ts";
import { PageShell } from "./ui.tsx";

type Status = { ts: number; os: string; overall: "ok" | "warn" | "error"; checks: Check[] };

const has = (k: string): k is AccessStringKey => k in ACCESS_STRINGS;

function facts(c: Check): string[] {
  const out: string[] = [];
  const num = (k: string) => (typeof c[k] === "number" ? (c[k] as number) : null);
  const str = (k: string) => (typeof c[k] === "string" && c[k] ? (c[k] as string) : null);
  if (c.id === "db") {
    if (str("path")) {
      out.push(str("path") as string);
    }
    if (num("sizeBytes") !== null) {
      out.push(ta("infSize", { s: formatBytes(num("sizeBytes")) }));
    }
    if (num("sessions") !== null) {
      out.push(ta("infSessions", { n: num("sessions") as number }));
    }
    if (num("latencyMs") !== null) {
      out.push(ta("infLatency", { ms: num("latencyMs") as number }));
    }
    if (c.writable === false) {
      out.push(ta("infNotWritable"));
    }
    if (c.memoryOnly === true) {
      out.push(ta("infMemoryOnly"));
    }
    return out;
  }
  if (str("path")) {
    out.push(str("path") as string);
  }
  if (num("sizeBytes") !== null) {
    out.push(ta("infSize", { s: formatBytes(num("sizeBytes")) }));
  }
  if (c.id === "keychain" && num("keys") !== null) {
    out.push(ta("infKeys", { n: num("keys") as number }));
  }
  if (num("models") !== null && c.status === "ok") {
    out.push(ta("infModels", { n: num("models") as number }));
  }
  if (Array.isArray(c.neededBy) && c.neededBy.length > 0) {
    out.push(ta("infNeededBy", { list: (c.neededBy as string[]).join(", ") }));
  }
  if (c.id === "api" && c.enabled === false) {
    out.push(ta("accApiStopped"));
  } else if (num("port") !== null) {
    out.push(ta("infPort", { p: num("port") as number }));
  }
  if (c.status === "ok" && ["git", "node", "npx", "uv", "docker", "ollama", "lmstudio"].includes(c.id) && str("detail")) {
    out.push(str("detail") as string);
  }
  return out;
}

export function InfraPage() {
  const app = useApplication();
  const o = loadOnce<Status>("polymind.infra.status");
  const byId = (id: string) => o.data()?.checks.find((c) => c.id === id);
  const link = (c: Check) => {
    const r = INFRA_LINK[c.id];
    return r && c.status !== "ok" ? r : null;
  };

  return (
    <PageShell
      name="infrastructure"
      method="polymind.infra.status"
      intro={ta("infIntro")}
      error={o.error()}
      onRetry={() => void o.reload()}
      ready={o.data() !== null}
      actions={
        <button type="button" class="btn btn--sm" disabled={o.loading()} onClick={() => void o.reload()}>
          {ta("infRecheck")}
        </button>
      }
    >
      <Show when={o.data()}>
        {(d) => (
          <>
            <p class="pm-acc-hint" role="status">
              <SettingsStatus kind={checkStatusKind(d().overall)} label={ta(`infOverall_${d().overall}` as AccessStringKey)} />
            </p>
            <For each={INFRA_GROUPS} keyed={(g) => g.id}>
              {(g) => (
                <SettingsSection title={ta(`infGroup_${g().id}` as AccessStringKey)}>
                  <For each={g().checks.map(byId).filter((c): c is Check => !!c)} keyed={(c) => c.id}>
                    {(c) => {
                      const fix = () => {
                        const k = fixKey(c());
                        return has(k) ? ta(k) : null;
                      };
                      const go = () => link(c());
                      return (
                        <SettingsRow
                          title={
                            <span class="pm-acc-title">
                              {ta(`inf_${c().id}` as AccessStringKey)}
                              <SettingsStatus kind={checkStatusKind(c().status)} label={ta(`infStatus_${c().status}` as AccessStringKey)} />
                              <span class="pm-acc-chip">{c().required ? ta("infRequired") : ta("infOptional")}</span>
                            </span>
                          }
                          description={
                            <>
                              <span>{ta(`infd_${c().id}` as AccessStringKey)}</span>
                              <Show when={facts(c()).length > 0}>
                                <span class="pm-acc-meta pm-acc-mono">
                                  <For each={facts(c())} keyed={(f) => f}>
                                    {(f) => <span>{f()}</span>}
                                  </For>
                                </span>
                              </Show>
                              <Show when={fix()}>
                                {(f) => <span class={c().status === "error" ? "pm-acc-meta pm-acc-meta--error" : "pm-acc-meta pm-acc-meta--warn"}>{f()}</span>}
                              </Show>
                            </>
                          }
                          control={
                            <Show when={go()}>
                              {(r) => (
                                <button type="button" class="btn btn--sm" onClick={() => app.navigate(r() as Parameters<typeof app.navigate>[0])}>
                                  {ta(`infGo_${r().replace(/-/g, "_")}` as AccessStringKey)}
                                </button>
                              )}
                            </Show>
                          }
                        />
                      );
                    }}
                  </For>
                </SettingsSection>
              )}
            </For>
          </>
        )}
      </Show>
    </PageShell>
  );
}
