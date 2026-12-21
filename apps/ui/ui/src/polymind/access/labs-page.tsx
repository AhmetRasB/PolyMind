// POLYMIND: Labs. Experimental switches that really change how the engine behaves, saved in the config.
import { createSignal, For, Show } from "solid-js";
import { SettingsSelect } from "../../components/solid/settings-select.tsx";
import { SettingsRow, SettingsSection, SettingsStatus, SettingsToggleRow } from "../../components/solid/settings-ui.tsx";
import { call, createNotice, loadOnce } from "./rpc.ts";
import { ta, type AccessStringKey } from "./strings.ts";
import { ConfirmButton, PageShell } from "./ui.tsx";

type Flag = { id: string; kind: "bool" | "select"; group: string; options: string[]; default: unknown; value: unknown; changed: boolean };

const GROUPS = ["safety", "tokens"] as const;

export function LabsPage() {
  const o = loadOnce<{ flags: Flag[] }>("polymind.labs.list");
  const n = createNotice();
  const [busy, setBusy] = createSignal<string | null>(null);
  const flags = () => o.data()?.flags ?? [];

  const apply = async (method: "polymind.labs.set" | "polymind.labs.reset", params: Record<string, unknown>, key: string) => {
    setBusy(key);
    try {
      const r = await call<{ flags: Flag[] }>(method, params);
      o.set(r);
      n.say("success", ta("labSaved"));
    } catch (e) {
      n.fail(e);
      void o.reload(true);
    } finally {
      setBusy(null);
    }
  };

  const optionLabel = (f: Flag, v: string): string => {
    if (f.id === "maxTurns") {
      return ta("labSteps", { n: v });
    }
    return ta(`labOpt_${v}` as AccessStringKey);
  };
  const defaultLabel = (f: Flag): string => (f.kind === "bool" ? (f.default ? ta("on") : ta("off")) : optionLabel(f, String(f.default)));

  return (
    <PageShell
      name="labs"
      method="polymind.labs.list"
      intro={ta("labIntro")}
      notice={n.notice()}
      onClearNotice={n.clear}
      error={o.error()}
      onRetry={() => void o.reload()}
      ready={o.data() !== null}
      actions={
        <Show when={flags().some((f) => f.changed)}>
          <ConfirmButton label={ta("labResetAll")} message={ta("labResetAllConfirm")} onConfirm={() => apply("polymind.labs.reset", {}, "*")} />
        </Show>
      }
    >
      <For each={[...GROUPS]} keyed={(g) => g}>
        {(g) => (
          <SettingsSection title={ta(`labGroup_${g()}` as AccessStringKey)}>
            <For each={flags().filter((f) => f.group === g())} keyed={(f) => f.id}>
              {(f) => {
                const title = (
                  <span class="pm-acc-title">
                    {ta(`lab${f().id}_title` as AccessStringKey)}
                    <Show when={f().changed}>
                      <SettingsStatus kind="accent" dot={false} label={ta("labChanged")} />
                    </Show>
                  </span>
                );
                const desc = (
                  <>
                    <span>{ta(`lab${f().id}_desc` as AccessStringKey)}</span>
                    <span class="pm-acc-meta">
                      <span>{`${ta("labDefault")}: ${defaultLabel(f())}`}</span>
                      <Show when={f().changed}>
                        <button type="button" class="btn btn--sm btn--ghost" disabled={busy() !== null} onClick={() => void apply("polymind.labs.reset", { id: f().id }, f().id)}>
                          {ta("labReset")}
                        </button>
                      </Show>
                    </span>
                  </>
                );
                return (
                  <Show
                    when={f().kind === "select"}
                    fallback={
                      <SettingsToggleRow
                        title={title}
                        description={desc}
                        checked={f().value === true}
                        disabled={busy() !== null}
                        saving={busy() === f().id}
                        onChange={(on) => void apply("polymind.labs.set", { id: f().id, value: on }, f().id)}
                      />
                    }
                  >
                    <SettingsRow
                      title={title}
                      description={desc}
                      control={
                        <SettingsSelect
                          value={String(f().value)}
                          aria-label={ta(`lab${f().id}_title` as AccessStringKey)}
                          disabled={busy() !== null}
                          options={f().options.map((v) => ({ value: v, label: optionLabel(f(), v) }))}
                          onChange={(e) => {
                            const raw = e.currentTarget.value;
                            void apply("polymind.labs.set", { id: f().id, value: f().id === "maxTurns" ? Number(raw) : raw }, f().id);
                          }}
                        />
                      }
                    />
                  </Show>
                );
              }}
            </For>
          </SettingsSection>
        )}
      </For>
    </PageShell>
  );
}
