// POLYMIND: Models tab: default / plan model, @aliases editor and the searchable model catalog with live stats.
import { createMemo, createSignal, For, Show } from "solid-js";
import { Icon } from "../../components/solid/icon.tsx";
import { SettingsEmpty, SettingsRow, SettingsSection } from "../../components/solid/settings-ui.tsx";
import { SettingsSelect } from "../../components/solid/settings-select.tsx";
import {
  aliases,
  clis,
  defaults,
  errorText,
  fail,
  formatCount,
  models,
  refreshModels,
  resetAliases,
  saveAliases,
  say,
  setDefaultModel,
  type AliasInput,
  type AliasView,
  type ModelView,
} from "./store.ts";
import { aliasesUsing, aliasProblem, AUTO_ANY_REF, AUTO_FREE_REF, defaultMenuValue, modelLabels, modelPickable, notReadyReason, searchMatches, usableResolved, verifiedDate, type ModelLabel } from "./logic.ts";
import { localizeName } from "./provider-text.ts";
import { askConfirm } from "./confirm.ts";
import { ta } from "./strings.ts";
import { serverDetailCode } from "../common/server-errors.ts";

function modelLabel(m: ModelView): string {
  return `${localizeName(m.providerName)} / ${localizeName(m.name)}`;
}

function DefaultsSection() {
  const usable = createMemo(() => (models() ?? []).filter((m) => modelPickable(m, clis())));
  const options = (includeSame: boolean) => {
    const cur = defaults();
    const list = usable().map((m) => ({ value: m.ref, label: modelLabel(m) }));
    const extra: { value: string; label: string }[] = [];
    const saved = [cur ? defaultMenuValue(cur.model) : null, cur?.planModel ? defaultMenuValue(cur.planModel) : null];
    for (const ref of saved) {
      if (ref === AUTO_ANY_REF) {
        if (!extra.some((o) => o.value === ref)) {
          extra.push({ value: ref, label: ta("autoAnyModel") });
        }
      } else if (ref && (includeSame || ref !== AUTO_FREE_REF) && !list.some((o) => o.value === ref) && !extra.some((o) => o.value === ref)) {
        // A saved default whose provider is not ready any more: show its name and why, never the raw id.
        const known = (models() ?? []).find((m) => m.ref === ref);
        extra.push({ value: ref, label: ref === AUTO_FREE_REF ? ta("autoModel") : known ? `${modelLabel(known)} (${ta(notReadyReason(known, clis()) ?? "needsSetup")})` : localizeName(ref.split("/").slice(1).join("/") || ref) });
      }
    }
    return [includeSame ? { value: "", label: ta("samePlan") } : { value: AUTO_FREE_REF, label: ta("autoModel") }, ...extra, ...list];
  };
  const [busy, setBusy] = createSignal(false);
  const apply = async (patch: { model?: string; planModel?: string | null }) => {
    setBusy(true);
    try {
      await setDefaultModel(patch);
      say("success", ta("defaultSaved"));
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <SettingsSection title={ta("defaultsTitle")} description={ta("defaultsDesc")}>
      <SettingsRow
        title={ta("defaultModel")}
        description={ta("defaultModelDesc")}
        control={
          <SettingsSelect
            aria-label={ta("defaultModel")}
            disabled={busy()}
            value={defaultMenuValue(defaults()?.model)}
            options={options(false)}
            onChange={(e) => void apply({ model: e.currentTarget.value })}
          />
        }
      />
      <SettingsRow
        title={ta("planModel")}
        description={ta("planModelDesc")}
        control={
          <SettingsSelect
            aria-label={ta("planModel")}
            disabled={busy()}
            value={defaults()?.planModel ? defaultMenuValue(defaults()?.planModel) : ""}
            options={options(true)}
            onChange={(e) => void apply({ planModel: e.currentTarget.value || null })}
          />
        }
      />
    </SettingsSection>
  );
}

type Draft = { key: number; handle: string; kind: AliasView["kind"]; target: string; fallbacks: string; tags: string; resolved: string | null };

let draftKey = 0;
function toDraft(a: AliasView): Draft {
  return { key: ++draftKey, handle: a.handle, kind: a.kind, target: a.target, fallbacks: a.fallbacks.join(", "), tags: a.tags.join(", "), resolved: a.resolved };
}
const split = (s: string) => s.split(/[,\n]/).map((x) => x.trim()).filter(Boolean);

function AliasesSection() {
  const [drafts, setDrafts] = createSignal<Draft[] | null>(null);
  const [dirty, setDirty] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const rows = createMemo(() => (dirty() ? drafts() : null) ?? (aliases() ?? []).map(toDraft));
  const current = () => rows();
  const patch = (key: number, p: Partial<Draft>) => {
    setDrafts(current().map((d) => (d.key === key ? { ...d, ...p } : d)));
    setDirty(true);
    setError(null);
  };
  const remove = (key: number) => {
    setDrafts(current().filter((d) => d.key !== key));
    setDirty(true);
  };
  const add = () => {
    setDrafts([...current(), { key: ++draftKey, handle: "", kind: "model", target: "", fallbacks: "", tags: "", resolved: null }]);
    setDirty(true);
  };
  // Plain flag, not the signal: two clicks in one tick must save once (reset shares it).
  let working = false;
  const save = async () => {
    if (working) {
      return;
    }
    const list: AliasInput[] = current().map((d) => ({ handle: d.handle.trim().replace(/^@/, ""), kind: d.kind, target: d.target.trim(), fallbacks: split(d.fallbacks), tags: split(d.tags) }));
    // Checked here first: the reader gets a translated message, and a mistyped fallback is not dropped without a word.
    const problem = aliasProblem(list);
    if (problem) {
      setError(ta(problem.key, problem));
      return;
    }
    working = true;
    setBusy(true);
    setError(null);
    try {
      await saveAliases(list);
      setDirty(false);
      setDrafts(null);
      say("success", ta("aliasesSaved"));
    } catch (e) {
      const users = serverDetailCode(e) === "unknown_model" ? aliasesUsing((e as { details?: { refs?: unknown } }).details?.refs, list) : [];
      setError([errorText(e), ...(users.length > 0 ? [ta("aliasUsesRefused", { users: users.join(", ") })] : [])].join(" "));
    } finally {
      working = false;
      setBusy(false);
    }
  };
  const reset = async () => {
    if (working) {
      return;
    }
    working = true;
    try {
      if (!(await askConfirm(ta("aliasResetConfirm"), ta("aliasReset")))) {
        return;
      }
      setBusy(true);
      await resetAliases();
      setDirty(false);
      setDrafts(null);
    } catch (e) {
      fail(e);
    } finally {
      working = false;
      setBusy(false);
    }
  };
  return (
    <SettingsSection
      title={ta("aliasesTitle")}
      description={ta("aliasesDesc")}
      count={current().length}
      actions={
        <div class="pm-acc-actions">
          <button type="button" class="btn btn--sm btn--ghost" disabled={busy()} onClick={() => void reset()}>
            {ta("aliasReset")}
          </button>
          <button type="button" class="btn btn--sm" disabled={busy()} onClick={add}>
            {ta("aliasAdd")}
          </button>
        </div>
      }
    >
      <datalist id="pm-acc-model-refs">
        <For each={models() ?? []} keyed={(m) => m.ref}>
          {(m) => <option value={m().ref}>{modelLabel(m())}</option>}
        </For>
      </datalist>
      <div role="list">
        <For each={current()} keyed={(d) => d.key}>
          {(d) => (
            <div class="pm-acc-item pm-acc-alias" role="listitem">
              <label class="pm-acc-field">
                <span>{ta("aliasHandle")}</span>
                <span class="pm-acc-alias__handle">
                  <input class="settings-input" aria-label={ta("aliasHandle")} maxlength={32} value={d().handle} onInput={(e) => patch(d().key, { handle: e.currentTarget.value.replace(/^@/, "") })} />
                </span>
              </label>
              <label class="pm-acc-field">
                <span>{ta("aliasKind")}</span>
                <SettingsSelect
                  aria-label={ta("aliasKind")}
                  value={d().kind}
                  options={[
                    { value: "model", label: ta("aliasKindModel") },
                    { value: "auto", label: ta("aliasKindAuto") },
                    { value: "preset", label: ta("aliasKindPreset") },
                  ]}
                  onChange={(e) => patch(d().key, { kind: e.currentTarget.value as AliasView["kind"] })}
                />
              </label>
              <div class="pm-acc-alias__body">
                <Show when={d().kind === "model"}>
                  <input class="settings-input" aria-label={ta("aliasTarget")} list="pm-acc-model-refs" placeholder="provider/model" spellcheck={false} value={d().target} onInput={(e) => patch(d().key, { target: e.currentTarget.value })} />
                  <input class="settings-input" aria-label={ta("aliasFallbacks")} placeholder={ta("aliasFallbacks")} spellcheck={false} value={d().fallbacks} onInput={(e) => patch(d().key, { fallbacks: e.currentTarget.value })} />
                </Show>
                <Show when={d().kind === "auto"}>
                  <input class="settings-input" aria-label={ta("aliasTags")} placeholder={ta("aliasTags")} value={d().tags} onInput={(e) => patch(d().key, { tags: e.currentTarget.value })} />
                </Show>
                <Show when={d().kind === "preset"}>
                  <input class="settings-input" aria-label={ta("aliasTargetPreset")} placeholder={ta("aliasTargetPreset")} value={d().target} onInput={(e) => patch(d().key, { target: e.currentTarget.value })} />
                </Show>
                <Show when={!dirty()}>
                  <span class="pm-acc-hint">{usableResolved(d().resolved, models(), clis()) ? ta("aliasResolves", { ref: d().resolved! }) : ta("aliasUnresolved")}</span>
                </Show>
              </div>
              <button type="button" class="btn btn--xs btn--ghost danger" aria-label={ta("aliasRemove")} title={ta("aliasRemove")} onClick={() => remove(d().key)}>
                <Icon name="x" />
              </button>
            </div>
          )}
        </For>
      </div>
      <Show when={dirty()}>
        <div class="pm-acc-panel">
          <div class="pm-acc-actions">
            <button type="button" class="btn primary" disabled={busy()} onClick={() => void save()}>
              {busy() ? ta("saving") : ta("save")}
            </button>
            <button type="button" class="btn" disabled={busy()} onClick={() => { setDirty(false); setDrafts(null); setError(null); }}>
              {ta("cancel")}
            </button>
            <span class="pm-acc-hint">{ta("aliasUnsaved")}</span>
            <Show when={error()}>{(e) => <span class="pm-acc-hint pm-acc-meta--error" role="alert">{e()}</span>}</Show>
          </div>
        </div>
      </Show>
    </SettingsSection>
  );
}

type Filter = "usable" | "free" | "local" | "subscription" | "paid" | "tools" | "vision";
const FILTERS: { id: Filter; label: Parameters<typeof ta>[0] }[] = [
  { id: "usable", label: "filterUsable" },
  { id: "free", label: "filterFree" },
  { id: "local", label: "filterLocal" },
  { id: "subscription", label: "filterSub" },
  { id: "paid", label: "filterPaid" },
  { id: "tools", label: "filterTools" },
  { id: "vision", label: "filterVision" },
];
const BADGE_LABEL = { free: "badgeFree", local: "badgeLocal", subscription: "badgeSub", paid: "badgePaid", custom: "customBadge" } as const;
const LABEL_BADGE: Record<ModelLabel, { label: "badgeTrial" | "badgeExperimental" | "badgeBestEffort" | "badgeUnverified"; note?: "trialNote" | "experimentalNote" | "bestEffortNote" }> = {
  trial: { label: "badgeTrial", note: "trialNote" },
  experimental: { label: "badgeExperimental", note: "experimentalNote" },
  "best-effort": { label: "badgeBestEffort", note: "bestEffortNote" },
  unverified: { label: "badgeUnverified" },
};
const PAGE = 60;

function matches(m: ModelView, f: Filter): boolean {
  switch (f) {
    case "usable":
      return modelPickable(m, clis());
    case "tools":
      return m.tools;
    case "vision":
      return m.vision;
    default:
      return m.kind === f;
  }
}

function ModelRow(props: { m: ModelView; isDefault: boolean; isPlan: boolean }) {
  const [busy, setBusy] = createSignal(false);
  const set = async (patch: { model?: string; planModel?: string | null }) => {
    setBusy(true);
    try {
      await setDefaultModel(patch);
      say("success", ta("defaultSaved"));
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };
  const s = () => props.m.stats;
  const pickable = () => modelPickable(props.m, clis());
  return (
    <div class="pm-acc-item pm-acc-model-row" role="listitem">
      <div class="settings-row">
        <div class="settings-row__text">
          <span class="settings-row__title pm-acc-title">
            {localizeName(props.m.name)}
            <span class="pm-acc-badges">
              <Show when={!modelLabels(props.m).includes("trial")}>
                <span class={`pm-acc-badge pm-acc-badge--${props.m.kind}`}>{ta(BADGE_LABEL[props.m.kind])}</span>
              </Show>
              <For each={modelLabels(props.m)}>
                {(l) => (
                  <span class={`pm-acc-badge pm-acc-badge--${l}`} title={LABEL_BADGE[l].note ? ta(LABEL_BADGE[l].note!) : undefined}>
                    {ta(LABEL_BADGE[l].label)}
                  </span>
                )}
              </For>
              <Show when={verifiedDate(props.m)}>{(d) => <span class="pm-acc-badge">{ta("badgeVerified", { date: d() })}</span>}</Show>
              <Show when={props.m.tools}>
                <span class="pm-acc-badge">{ta("badgeTools")}</span>
              </Show>
              <Show when={props.m.vision}>
                <span class="pm-acc-badge">{ta("badgeVision")}</span>
              </Show>
              <Show when={props.m.reasoning}>
                <span class="pm-acc-badge">{ta("badgeReasoning")}</span>
              </Show>
            </span>
          </span>
          <span class="settings-row__desc pm-acc-meta">
            <span>{props.m.ref}</span>
            <Show when={props.m.contextWindow}>{(c) => <span>{ta("context", { n: formatCount(c()) })}</span>}</Show>
            <Show when={notReadyReason(props.m, clis())}>{(why) => <span>{ta(why())}</span>}</Show>
          </span>
          <span class="settings-row__desc pm-acc-meta">
            <Show when={s() && s()!.requests > 0} fallback={<span>{ta("noStats")}</span>}>
              <Show when={s()!.p50TtftMs != null}>
                <span>{ta("statTtft", { ms: Math.round(s()!.p50TtftMs as number) })}</span>
              </Show>
              <Show when={s()!.p50TokensPerSec != null}>
                <span>{ta("statTps", { n: (s()!.p50TokensPerSec as number).toFixed(0) })}</span>
              </Show>
              <Show when={s()!.successRate != null}>
                <span>{ta("statSuccess", { n: Math.round((s()!.successRate as number) * 100) })}</span>
              </Show>
              <span>{ta("statRequests", { n: s()!.requests })}</span>
            </Show>
          </span>
        </div>
        <div class="settings-row__control">
          <button type="button" class={props.isDefault ? "btn btn--sm active" : "btn btn--sm"} disabled={busy() || props.isDefault || !pickable()} title={pickable() ? undefined : ta(notReadyReason(props.m, clis()) ?? "needsSetup")} onClick={() => void set({ model: props.m.ref })}>
            {props.isDefault ? ta("isDefault") : ta("setDefault")}
          </button>
          <button type="button" class={props.isPlan ? "btn btn--sm active" : "btn btn--sm btn--ghost"} disabled={busy() || (!props.isPlan && !pickable())} title={!props.isPlan && !pickable() ? ta(notReadyReason(props.m, clis()) ?? "needsSetup") : undefined} onClick={() => void set({ planModel: props.isPlan ? null : props.m.ref })}>
            {props.isPlan ? ta("isPlan") : ta("setPlan")}
          </button>
        </div>
      </div>
    </div>
  );
}

function CatalogSection() {
  const [query, setQuery] = createSignal("");
  const [active, setActive] = createSignal<Filter[]>([]);
  const [limit, setLimit] = createSignal(PAGE);
  const [refreshing, setRefreshing] = createSignal(false);
  const list = createMemo(() => {
    const q = query();
    const f = active();
    return (models() ?? []).filter((m) => {
      if (!searchMatches(`${m.name} ${localizeName(m.name)} ${m.ref} ${m.providerName} ${localizeName(m.providerName)} ${m.tags.join(" ")}`, q)) {
        return false;
      }
      // kind filters are alternatives (free OR local), capability filters are additive
      const kinds = f.filter((x): x is "free" | "local" | "subscription" | "paid" => x === "free" || x === "local" || x === "subscription" || x === "paid");
      if (kinds.length > 0 && !kinds.some((k) => matches(m, k))) {
        return false;
      }
      return f.filter((x) => !(kinds as Filter[]).includes(x)).every((x) => matches(m, x));
    });
  });
  const toggle = (f: Filter) => {
    setActive(active().includes(f) ? active().filter((x) => x !== f) : [...active(), f]);
    setLimit(PAGE);
  };
  const refresh = async () => {
    setRefreshing(true);
    try {
      const n = await refreshModels();
      say("success", n === 0 ? ta("refreshedNone") : n === 1 ? ta("refreshedOne") : ta("refreshedN", { n }));
    } catch (e) {
      fail(e);
    } finally {
      setRefreshing(false);
    }
  };
  return (
    <SettingsSection
      title={ta("catalogTitle")}
      description={ta("catalogDesc")}
      actions={
        <button type="button" class="btn btn--sm" disabled={refreshing()} onClick={() => void refresh()}>
          <Show when={refreshing()}>
            <span class="pm-acc-spinner" aria-hidden="true" />
          </Show>
          {refreshing() ? ta("refreshing") : ta("refreshModels")}
        </button>
      }
    >
      <div class="pm-acc-panel">
        <div class="pm-acc-toolbar">
          <input class="settings-input" type="search" aria-label={ta("searchModels")} placeholder={ta("searchModels")} value={query()} onInput={(e) => { setQuery(e.currentTarget.value); setLimit(PAGE); }} />
        </div>
        <div class="chip-row">
          <For each={FILTERS} keyed={(f) => f.id}>
            {(f) => (
              <button type="button" class={active().includes(f().id) ? "chip chip-ok" : "chip"} aria-pressed={active().includes(f().id) ? "true" : "false"} onClick={() => toggle(f().id)}>
                {ta(f().label)}
              </button>
            )}
          </For>
        </div>
        <p class="pm-acc-hint">{ta("modelsCount", { shown: Math.min(limit(), list().length), total: list().length })}</p>
      </div>
      <Show when={list().length > 0} fallback={<SettingsEmpty message={ta("noModels")} />}>
        <div role="list">
          <For each={list().slice(0, limit())} keyed={(m) => m.ref}>
            {(m) => <ModelRow m={m()} isDefault={defaults()?.model.ref === m().ref} isPlan={defaults()?.planModel?.ref === m().ref} />}
          </For>
        </div>
        <Show when={list().length > limit()}>
          <div class="pm-acc-more">
            <button type="button" class="btn btn--sm" onClick={() => setLimit(limit() + PAGE)}>
              {ta("showMore", { n: list().length - limit() })}
            </button>
          </div>
        </Show>
      </Show>
    </SettingsSection>
  );
}

export function ModelsTab() {
  return (
    <div class="pm-acc-stack">
      <DefaultsSection />
      <AliasesSection />
      <CatalogSection />
    </div>
  );
}
