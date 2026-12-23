// POLYMIND: Routing tab: global routing preferences and named presets (selectable in the chat model picker).
import { createSignal, For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { SettingsEmpty, SettingsRow, SettingsSection, SettingsToggleRow } from "../../components/solid/settings-ui.tsx";
import { SettingsSelect } from "../../components/solid/settings-select.tsx";
import { aliases, defaults, deletePreset, errorText, fail, prefs, presets, providers, savePreset, saveRouting, say, type PresetView, type RoutingPrefs } from "./store.ts";
import { parseDecimal, presetProblem, presetUsers, providerIdList, sameRouting, splitList, unknownProviderIds } from "./logic.ts";
import { askConfirm } from "./confirm.ts";
import { ta } from "./strings.ts";

// No sorting or filtering by price: Polymind has no pricing UI. A "price" sort saved by an older version stays
// selectable so the form does not show an empty choice.
const SORT_OPTIONS = (current: string) => [
  { value: "free_first", label: ta("sortFreeFirst") },
  ...(current === "price" ? [{ value: "price", label: ta("sortPrice") }] : []),
  { value: "throughput", label: ta("sortThroughput") },
  { value: "latency", label: ta("sortLatency") },
  { value: "quality", label: ta("sortQuality") },
];

/** Editable routing preferences; used for the global setting and inside the preset editor. */
function PrefsEditor(props: { value: RoutingPrefs; onChange: (next: RoutingPrefs) => void; disabled?: boolean }) {
  const set = (p: Partial<RoutingPrefs>) => props.onChange({ ...props.value, ...p });
  /** The row's help, plus a warning when an id in the list is no provider: such a list can block every chat. */
  const listHelp = (ids: readonly string[], help?: string): JSX.Element => {
    const unknown = unknownProviderIds(ids, providers());
    if (unknown.length === 0) {
      return help;
    }
    return (
      <>
        {help ? `${help} ` : ""}
        <span class="pm-acc-meta--error" role="alert">
          {ta("unknownProviders", { ids: unknown.join(", ") })}
        </span>
      </>
    );
  };
  return (
    <>
      <SettingsRow
        title={ta("sort")}
        control={<SettingsSelect aria-label={ta("sort")} disabled={props.disabled} value={props.value.sort} options={SORT_OPTIONS(props.value.sort)} onChange={(e) => set({ sort: e.currentTarget.value as RoutingPrefs["sort"] })} />}
      />
      <SettingsToggleRow title={ta("freeOnly")} description={ta("freeOnlyDesc")} checked={props.value.freeOnly} disabled={props.disabled} onChange={(v) => set({ freeOnly: v })} />
      <SettingsToggleRow title={ta("autoSubscriptions")} description={ta("autoSubscriptionsDesc")} checked={Boolean(props.value.autoSubscriptions)} disabled={props.disabled} onChange={(v) => set({ autoSubscriptions: v })} />
      <SettingsToggleRow title={ta("autoTrial")} description={ta("autoTrialDesc")} checked={Boolean(props.value.autoTrial)} disabled={props.disabled} onChange={(v) => set({ autoTrial: v })} />
      <SettingsToggleRow title={ta("allowFallbacks")} description={ta("allowFallbacksDesc")} checked={props.value.allowFallbacks} disabled={props.disabled} onChange={(v) => set({ allowFallbacks: v })} />
      <SettingsToggleRow title={ta("requireCaps")} description={ta("requireCapsDesc")} checked={props.value.requireCapabilities} disabled={props.disabled} onChange={(v) => set({ requireCapabilities: v })} />
      <SettingsRow
        title={ta("onlyProviders")}
        description={listHelp(props.value.only, ta("onlyProvidersDesc"))}
        control={<input class="settings-input" aria-label={ta("onlyProviders")} placeholder="groq, cerebras" spellcheck={false} disabled={props.disabled} value={props.value.only.join(", ")} onChange={(e) => set({ only: providerIdList(e.currentTarget.value) })} />}
      />
      <SettingsRow
        title={ta("ignoreProviders")}
        description={listHelp(props.value.ignore)}
        control={<input class="settings-input" aria-label={ta("ignoreProviders")} placeholder="groq, cerebras" spellcheck={false} disabled={props.disabled} value={props.value.ignore.join(", ")} onChange={(e) => set({ ignore: providerIdList(e.currentTarget.value) })} />}
      />
      <SettingsRow
        title={ta("orderProviders")}
        description={listHelp(props.value.order)}
        control={<input class="settings-input" aria-label={ta("orderProviders")} placeholder="groq, cerebras" spellcheck={false} disabled={props.disabled} value={props.value.order.join(", ")} onChange={(e) => set({ order: providerIdList(e.currentTarget.value) })} />}
      />
    </>
  );
}

function GlobalRouting() {
  const [draft, setDraft] = createSignal<RoutingPrefs | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const value = () => draft() ?? prefs();
  // Save / Cancel only matter while the form differs from what is stored.
  const dirty = () => {
    const d = draft();
    return d !== null && !sameRouting(d, prefs());
  };
  const save = async () => {
    const d = draft();
    if (!d) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await saveRouting(d);
      setDraft(null);
      say("success", ta("routingSaved"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <SettingsSection title={ta("routingTitle")} description={ta("routingDesc")}>
      <Show when={value()}>{(v) => <PrefsEditor value={v()} disabled={busy()} onChange={setDraft} />}</Show>
      <Show when={dirty()}>
        <div class="pm-acc-panel">
          <div class="pm-acc-actions">
            <span class="pm-acc-hint">{ta("routingUnsaved")}</span>
            <button type="button" class="btn primary" disabled={busy()} onClick={() => void save()}>
              {busy() ? ta("saving") : ta("save")}
            </button>
            <button type="button" class="btn" disabled={busy()} onClick={() => { setDraft(null); setError(null); }}>
              {ta("cancel")}
            </button>
            <Show when={error()}>{(e) => <span class="pm-acc-hint pm-acc-meta--error" role="alert">{e()}</span>}</Show>
          </div>
        </div>
      </Show>
    </SettingsSection>
  );
}

type PresetDraft = { isNew: boolean; slug: string; name: string; description: string; models: string; systemPrompt: string; temperature: string; maxTokens: string; routing: RoutingPrefs };

function blankPrefs(): RoutingPrefs {
  return { sort: "free_first", order: [], only: [], ignore: [], allowFallbacks: true, requireCapabilities: true, maxPriceInput: null, maxPriceOutput: null, freeOnly: false, autoSubscriptions: false, autoTrial: false };
}

function draftOf(p: PresetView | null): PresetDraft {
  return p
    ? { isNew: false, slug: p.slug, name: p.name, description: p.description ?? "", models: p.models.join("\n"), systemPrompt: p.systemPrompt ?? "", temperature: p.temperature != null ? String(p.temperature) : "", maxTokens: p.maxTokens != null ? String(p.maxTokens) : "", routing: p.routing }
    : { isNew: true, slug: "", name: "", description: "", models: "", systemPrompt: "", temperature: "", maxTokens: "", routing: blankPrefs() };
}

function PresetEditor(props: { draft: PresetDraft; onClose: () => void }) {
  const [d, setD] = createSignal(props.draft);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const patch = (p: Partial<PresetDraft>) => {
    setD({ ...d(), ...p });
    setError(null);
  };
  // Plain flag, not the signal: two submits in one tick must save once.
  let saving = false;
  const save = async (event: Event) => {
    event.preventDefault();
    if (saving) {
      return;
    }
    const v = d();
    const models = splitList(v.models); // model ids keep their case
    // Checked here first: a new preset must not silently replace a saved one with the same slug, and a typo in the
    // temperature or token limit must not be dropped without a word.
    const problem = presetProblem({
      isNew: v.isNew,
      slug: v.slug,
      models,
      temperature: v.temperature,
      maxTokens: v.maxTokens,
      existingSlugs: presets().map((p) => p.slug),
    });
    if (problem) {
      setError(ta(problem.key, problem));
      return;
    }
    saving = true;
    setBusy(true);
    setError(null);
    try {
      await savePreset({
        slug: v.slug.trim(),
        name: v.name.trim() || v.slug.trim(),
        description: v.description.trim(),
        models,
        routing: v.routing,
        systemPrompt: v.systemPrompt.trim(),
        temperature: parseDecimal(v.temperature),
        maxTokens: parseDecimal(v.maxTokens),
      });
      say("success", ta("presetSaved"));
      props.onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      saving = false;
      setBusy(false);
    }
  };
  return (
    <form
      class="pm-acc-panel"
      onSubmit={(e) => void save(e)}
      novalidate
      onKeyDown={(e) => {
        // Esc leaves the editor without saving, like Cancel.
        if (e.key === "Escape" && !busy()) {
          e.preventDefault();
          e.stopPropagation();
          props.onClose();
        }
      }}
      autocomplete="off"
    >
      <div class="pm-acc-form pm-acc-form--wide">
        <label class="pm-acc-field">
          <span>{ta("presetSlug")}</span>
          <input class="settings-input" required maxlength={48} pattern="[A-Za-z0-9._\-]+" disabled={!d().isNew || busy()} value={d().slug} onInput={(e) => patch({ slug: e.currentTarget.value })} />
          <span class="pm-acc-hint">{ta("presetSlugHint")}</span>
        </label>
        <label class="pm-acc-field">
          <span>{ta("presetName")}</span>
          <input class="settings-input" disabled={busy()} value={d().name} onInput={(e) => patch({ name: e.currentTarget.value })} />
        </label>
        <label class="pm-acc-field pm-acc-span">
          <span>{ta("presetDescription")}</span>
          <input class="settings-input" disabled={busy()} value={d().description} onInput={(e) => patch({ description: e.currentTarget.value })} />
        </label>
        <label class="pm-acc-field pm-acc-span">
          <span>{ta("presetModels")}</span>
          <textarea class="settings-input" required spellcheck={false} placeholder="groq/openai/gpt-oss-120b" disabled={busy()} value={d().models} onInput={(e) => patch({ models: e.currentTarget.value })} />
        </label>
        <label class="pm-acc-field">
          <span>{ta("presetTemperature")}</span>
          <input class="settings-input" inputmode="decimal" disabled={busy()} value={d().temperature} onInput={(e) => patch({ temperature: e.currentTarget.value })} />
        </label>
        <label class="pm-acc-field">
          <span>{ta("presetMaxTokens")}</span>
          <input class="settings-input" inputmode="numeric" disabled={busy()} value={d().maxTokens} onInput={(e) => patch({ maxTokens: e.currentTarget.value })} />
        </label>
        <label class="pm-acc-field pm-acc-span">
          <span>{ta("presetSystem")}</span>
          <textarea class="settings-input" disabled={busy()} value={d().systemPrompt} onInput={(e) => patch({ systemPrompt: e.currentTarget.value })} />
        </label>
      </div>
      <div class="settings-group">
        <PrefsEditor value={d().routing} disabled={busy()} onChange={(routing) => patch({ routing })} />
      </div>
      <div class="pm-acc-actions">
        <button type="submit" class="btn primary" disabled={busy() || !d().slug.trim() || splitList(d().models).length === 0}>
          {busy() ? ta("saving") : ta("save")}
        </button>
        <button type="button" class="btn" disabled={busy()} onClick={props.onClose}>
          {ta("cancel")}
        </button>
        <Show when={error()}>{(e) => <span class="pm-acc-hint pm-acc-meta--error" role="alert">{e()}</span>}</Show>
      </div>
    </form>
  );
}

function PresetsSection() {
  const [editing, setEditing] = createSignal<PresetDraft | null>(null);
  const [deleting, setDeleting] = createSignal<string | null>(null);
  // Plain flag, not the signal: two clicks in one tick must ask once and delete once.
  let deleteRunning = false;
  const del = async (p: PresetView) => {
    if (deleteRunning) {
      return;
    }
    deleteRunning = true;
    try {
      const users = presetUsers(p.slug, aliases(), defaults());
      // The server puts the default and plan models back by itself; only aliases keep pointing at the deleted preset.
      const question = [
        ta("presetDeleteConfirm", { name: p.name }),
        ...(users.defaultModel ? [ta("presetDeleteDefault")] : []),
        ...(users.planModel ? [ta("presetDeletePlan")] : []),
        ...(users.aliases.length > 0 ? [ta("presetDeleteInUse", { users: users.aliases.join(", ") })] : []),
      ].join(" ");
      if (!(await askConfirm(question, ta("delete")))) {
        return;
      }
      setDeleting(p.slug);
      await deletePreset(p.slug, p.name);
      // The editor of a deleted preset would save it back under the old slug: close it.
      if (editing()?.slug === p.slug && !editing()?.isNew) {
        setEditing(null);
      }
    } catch (e) {
      fail(e);
    } finally {
      deleteRunning = false;
      setDeleting(null);
    }
  };
  return (
    <SettingsSection
      title={ta("presetsTitle")}
      description={ta("presetsDesc")}
      count={presets().length}
      actions={
        <button type="button" class="btn btn--sm" disabled={editing() !== null} onClick={() => setEditing(draftOf(null))}>
          {ta("presetNew")}
        </button>
      }
    >
      <Show when={editing()}>{(d) => <PresetEditor draft={d()} onClose={() => setEditing(null)} />}</Show>
      <Show when={presets().length > 0} fallback={<Show when={!editing()}><SettingsEmpty message={ta("presetsNone")} /></Show>}>
        <div role="list">
          <For each={presets()} keyed={(p) => p.slug}>
            {(p) => (
              <div class="pm-acc-item" role="listitem">
                <div class="settings-row">
                  <div class="settings-row__text">
                    <span class="settings-row__title pm-acc-title">
                      {p().name}
                      <span class="pm-acc-badge">{ta("presetVersion", { n: p().version })}</span>
                    </span>
                    <Show when={p().description}>{(x) => <span class="settings-row__desc">{x()}</span>}</Show>
                    <span class="settings-row__desc pm-acc-meta">
                      <span>{p().models.join(" → ")}</span>
                    </span>
                    <span class="settings-row__desc">{ta("presetUse", { ref: `preset/${p().slug}` })}</span>
                  </div>
                  <div class="settings-row__control">
                    <button type="button" class="btn btn--sm" disabled={editing() !== null} onClick={() => setEditing(draftOf(p()))}>
                      {ta("edit")}
                    </button>
                    <button type="button" class="btn btn--sm btn--ghost danger" disabled={deleting() !== null} onClick={() => void del(p())}>
                      {ta("delete")}
                    </button>
                  </div>
                </div>
              </div>
            )}
          </For>
        </div>
      </Show>
    </SettingsSection>
  );
}

export function RoutingTab() {
  return (
    <div class="pm-acc-stack">
      <GlobalRouting />
      <PresetsSection />
    </div>
  );
}
