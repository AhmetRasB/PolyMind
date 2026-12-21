import { useMemo, useState } from "react";
import clsx from "clsx";
import { ArrowDown, ArrowUp, Eye, Grid2x2, Layers, List, MessageSquare, Plus, RefreshCw, Brain, Wrench, Trash2, GitCompare, Zap, Image as ImageIcon, Mic, Video, Check } from "lucide-react";
import { api } from "@/lib/api";
import type { AppSettings, ModelInfo, ModelStats, Preset, RouteSort, RoutingPrefs } from "@/lib/types";
import { useTx } from "../hubs-shared/i18n";
import { Chip, CopyButton, EmptyState, Field, Modal, PageHeader, SearchInput, Select, Tabs, Toggle } from "../hubs-shared/ui";
import { ListInput } from "../hubs-shared/ui";
import { fmtCtx, openSession, providerOf, targetToValue, useAsync, valueToTarget } from "../hubs-shared/util";
import { ProviderLogo } from "../hubs-shared/ui";

type Tier = "free" | "paid" | "local" | "subscription";
const tierOf = (m: ModelInfo): Tier => (m.pricing.type === "local" ? "local" : m.pricing.type === "subscription" ? "subscription" : m.free ? "free" : "paid");
const ref = (m: ModelInfo) => `${m.provider}/${m.id}`;
type SortKey = "name" | "context" | "free" | "fastest" | "used";

const DEFAULT_ROUTING: RoutingPrefs = { sort: "free_first", order: [], only: [], ignore: [], allowFallbacks: true, requireCapabilities: true, freeOnly: false };

export default function ModelsPage() {
  const tx = useTx();
  const [tab, setTab] = useState<"catalog" | "presets" | "routing">("catalog");
  const [models, reloadModels, , loading] = useAsync(() => api.listModels(), [] as ModelInfo[]);
  const [stats] = useAsync(() => api.modelStats(), [] as ModelStats[]);
  const [presets, reloadPresets] = useAsync(() => api.listPresets(), [] as Preset[]);
  const [refreshing, setRefreshing] = useState(false);

  const refresh = async () => { setRefreshing(true); try { await api.refreshModels(); await reloadModels(); } finally { setRefreshing(false); } };

  return (
    <div className="page">
      <PageHeader
        title={tx("Modeller", "Models")}
        subtitle={tx("Tüm sağlayıcılardaki modelleri keşfedin, karşılaştırın ve yönlendirme kurallarını yönetin.", "Browse models across all providers, compare them and manage routing.")}
        actions={<button className="btn-secondary" onClick={refresh} disabled={refreshing}><RefreshCw size={14} className={clsx(refreshing && "animate-spin")} />{tx("Modelleri yenile", "Refresh models")}</button>}
      />
      <Tabs className="mb-5" value={tab} onChange={setTab} tabs={[
        { id: "catalog", label: tx("Katalog", "Catalog"), count: models.length },
        { id: "presets", label: tx("Presetler", "Presets"), count: presets.length },
        { id: "routing", label: tx("Yönlendirme", "Routing") },
      ]} />
      {tab === "catalog" && <Catalog models={models} stats={stats} presets={presets} loading={loading} reloadPresets={reloadPresets} />}
      {tab === "presets" && <PresetsTab models={models} presets={presets} reload={reloadPresets} />}
      {tab === "routing" && <RoutingTab models={models} presets={presets} />}
    </div>
  );
}

// ------------------------------------------------------------------ catalog
function Catalog({ models, stats, presets, loading, reloadPresets }: { models: ModelInfo[]; stats: ModelStats[]; presets: Preset[]; loading: boolean; reloadPresets: () => Promise<void> }) {
  const tx = useTx();
  const [q, setQ] = useState("");
  const [freeOnly, setFreeOnly] = useState(false);
  const [providers, setProviders] = useState<string[]>([]);
  const [capSel, setCapSel] = useState<string[]>([]);
  const [inMod, setInMod] = useState<string[]>([]);
  const [outMod, setOutMod] = useState<string[]>([]);
  const [minCtx, setMinCtx] = useState(0);
  const [tiers, setTiers] = useState<Tier[]>([]);
  const [sort, setSort] = useState<SortKey>("free");
  const [view, setView] = useState<"grid" | "list">("grid");
  const [compare, setCompare] = useState<string[]>([]);
  const [presetFor, setPresetFor] = useState<ModelInfo | null>(null);

  const statMap = useMemo(() => new Map(stats.map((s) => [s.model ?? "", s])), [stats]);
  const provList = useMemo(() => [...new Set(models.map((m) => m.provider))].sort(), [models]);
  const toggle = <X,>(arr: X[], v: X, set: (a: X[]) => void) => set(arr.includes(v) ? arr.filter((x) => x !== v) : [...arr, v]);

  const filtered = useMemo(() => {
    const s = q.trim().toLowerCase();
    const list = models.filter((m) => {
      if (s && !`${m.displayName} ${m.id} ${m.provider} ${m.tags.join(" ")}`.toLowerCase().includes(s)) return false;
      if (freeOnly && !m.free) return false;
      if (providers.length && !providers.includes(m.provider)) return false;
      if (tiers.length && !tiers.includes(tierOf(m))) return false;
      if (capSel.includes("tools") && !m.capabilities.tools) return false;
      if (capSel.includes("vision") && !m.capabilities.vision) return false;
      if (capSel.includes("reasoning") && !m.capabilities.reasoning) return false;
      if (inMod.some((x) => !m.inputModalities.includes(x as any))) return false;
      if (outMod.some((x) => !m.outputModalities.includes(x as any))) return false;
      if (minCtx && (m.contextWindow ?? 0) < minCtx) return false;
      return true;
    });
    const st = (m: ModelInfo) => statMap.get(ref(m));
    list.sort((a, b) => {
      switch (sort) {
        case "name": return a.displayName.localeCompare(b.displayName);
        case "context": return (b.contextWindow ?? 0) - (a.contextWindow ?? 0);
        case "free": return Number(b.free) - Number(a.free) || a.displayName.localeCompare(b.displayName);
        case "fastest": return (st(b)?.p50TokensPerSec ?? -1) - (st(a)?.p50TokensPerSec ?? -1);
        case "used": return (st(b)?.requests ?? 0) - (st(a)?.requests ?? 0);
      }
    });
    return list;
  }, [models, q, freeOnly, providers, tiers, capSel, inMod, outMod, minCtx, sort, statMap]);

  const startChat = async (m: ModelInfo) => {
    const s = await api.createSession({ kind: "chat", title: m.displayName, target: { type: "model", model: ref(m), fallbacks: [] } });
    if (s) openSession(s.id);
  };
  const startCompare = async () => {
    const s = await api.createSession({ kind: "compare", compareModels: compare, title: tx("Karşılaştırma", "Compare") });
    if (s) { setCompare([]); openSession(s.id); }
  };

  const anyFilter = freeOnly || providers.length || tiers.length || capSel.length || inMod.length || outMod.length || minCtx || q;
  const reset = () => { setQ(""); setFreeOnly(false); setProviders([]); setTiers([]); setCapSel([]); setInMod([]); setOutMod([]); setMinCtx(0); };

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-2">
        <SearchInput className="w-72" value={q} onChange={setQ} placeholder={tx("Model, sağlayıcı veya etiket ara…", "Search model, provider or tag…")} />
        <label className="flex items-center gap-2 text-[13px] text-muted ml-1"><Toggle size="sm" checked={freeOnly} onChange={setFreeOnly} />{tx("Sadece ücretsiz", "Free only")}</label>
        <div className="flex-1" />
        <Select className="!w-44" value={sort} onChange={(v) => setSort(v as SortKey)} options={[
          { value: "free", label: tx("Sırala: Ücretsiz önce", "Sort: Free first") }, { value: "name", label: tx("Sırala: Ad", "Sort: Name") },
          { value: "context", label: tx("Sırala: Bağlam", "Sort: Context") }, { value: "fastest", label: tx("Sırala: En hızlı", "Sort: Fastest") }, { value: "used", label: tx("Sırala: En çok kullanılan", "Sort: Most used") },
        ]} />
        <div className="flex rounded-lg border border-line overflow-hidden">
          <button className={clsx("size-8 grid place-items-center", view === "grid" ? "bg-elev-2 text-fg" : "text-muted")} onClick={() => setView("grid")}><Grid2x2 size={14} /></button>
          <button className={clsx("size-8 grid place-items-center", view === "list" ? "bg-elev-2 text-fg" : "text-muted")} onClick={() => setView("list")}><List size={14} /></button>
        </div>
      </div>

      <div className="card p-3 space-y-2.5">
        <FilterRow label={tx("Katman", "Tier")}>
          {(["free", "paid", "local", "subscription"] as Tier[]).map((t) => <Chip key={t} active={tiers.includes(t)} onClick={() => toggle(tiers, t, setTiers)}>{{ free: tx("Ücretsiz", "Free"), paid: tx("Ücretli", "Paid"), local: tx("Yerel", "Local"), subscription: tx("Abonelik", "Subscription") }[t]}</Chip>)}
        </FilterRow>
        <FilterRow label={tx("Sağlayıcı", "Provider")}>
          {provList.map((p) => <Chip key={p} active={providers.includes(p)} onClick={() => toggle(providers, p, setProviders)}>{p}</Chip>)}
        </FilterRow>
        <FilterRow label={tx("Yetenek", "Capability")}>
          <Chip active={capSel.includes("tools")} onClick={() => toggle(capSel, "tools", setCapSel)}><Wrench size={12} />{tx("Araçlar", "Tools")}</Chip>
          <Chip active={capSel.includes("vision")} onClick={() => toggle(capSel, "vision", setCapSel)}><Eye size={12} />{tx("Görsel girdi", "Vision")}</Chip>
          <Chip active={capSel.includes("reasoning")} onClick={() => toggle(capSel, "reasoning", setCapSel)}><Brain size={12} />{tx("Akıl yürütme", "Reasoning")}</Chip>
        </FilterRow>
        <FilterRow label={tx("Girdi / çıktı", "Input / output")}>
          {(["image", "audio", "video", "file"] as const).map((x) => <Chip key={x} active={inMod.includes(x)} onClick={() => toggle(inMod, x, setInMod)}>{modIcon(x)}{tx("Girdi: ", "In: ")}{x}</Chip>)}
          {(["image", "audio"] as const).map((x) => <Chip key={"o" + x} active={outMod.includes(x)} onClick={() => toggle(outMod, x, setOutMod)}>{modIcon(x)}{tx("Çıktı: ", "Out: ")}{x}</Chip>)}
        </FilterRow>
        <FilterRow label={tx("Bağlam ≥", "Context ≥")}>
          {[0, 32000, 128000, 200000, 1000000].map((n) => <Chip key={n} active={minCtx === n} onClick={() => setMinCtx(n)}>{n ? fmtCtx(n) : tx("Hepsi", "Any")}</Chip>)}
          {anyFilter ? <button className="btn-ghost !h-7 ml-auto" onClick={reset}>{tx("Filtreleri temizle", "Clear filters")}</button> : null}
        </FilterRow>
      </div>

      <div className="text-[12px] text-faint">{filtered.length} / {models.length} {tx("model", "models")}</div>

      {filtered.length === 0 && !loading ? (
        <EmptyState icon={<Layers size={18} />} title={tx("Eşleşen model yok", "No matching models")} hint={tx("Filtreleri gevşetin veya Ayarlar'dan bir sağlayıcı etkinleştirin.", "Relax the filters or enable a provider in Settings.")} />
      ) : (
        <div className={view === "grid" ? "grid gap-3 grid-cols-[repeat(auto-fill,minmax(310px,1fr))]" : "space-y-2"}>
          {filtered.map((m) => (
            <ModelCard key={ref(m)} m={m} view={view} stat={statMap.get(ref(m))} selected={compare.includes(ref(m))}
              onSelect={() => setCompare((c) => (c.includes(ref(m)) ? c.filter((x) => x !== ref(m)) : c.length >= 4 ? c : [...c, ref(m)]))}
              onChat={() => startChat(m)} onPreset={() => setPresetFor(m)} />
          ))}
        </div>
      )}

      {compare.length > 0 && (
        <div className="sticky bottom-0 -mx-2 pt-2">
          <div className="card shadow-2xl px-4 py-2.5 flex items-center gap-3 border-accent/40">
            <GitCompare size={16} className="text-accent" />
            <div className="text-[13px] flex-1 truncate">{compare.length}/4 {tx("model seçildi", "models selected")}: <span className="text-muted">{compare.join(", ")}</span></div>
            <button className="btn-ghost" onClick={() => setCompare([])}>{tx("Temizle", "Clear")}</button>
            <button className="btn-primary" disabled={compare.length < 2} onClick={startCompare}>{tx("Karşılaştır", "Compare")}</button>
          </div>
        </div>
      )}

      <AddToPreset model={presetFor} presets={presets} onClose={() => setPresetFor(null)} onDone={reloadPresets} />
    </div>
  );
}

function modIcon(x: string) { return x === "image" ? <ImageIcon size={12} /> : x === "audio" ? <Mic size={12} /> : x === "video" ? <Video size={12} /> : null; }

function FilterRow({ label, children }: { label: string; children: React.ReactNode }) {
  return <div className="flex items-start gap-3"><div className="w-24 shrink-0 pt-1 text-[11px] uppercase tracking-wider text-faint font-semibold">{label}</div><div className="flex flex-wrap gap-1.5 flex-1 items-center">{children}</div></div>;
}

function ModelCard({ m, view, stat, selected, onSelect, onChat, onPreset }: { m: ModelInfo; view: "grid" | "list"; stat?: ModelStats; selected: boolean; onSelect: () => void; onChat: () => void; onPreset: () => void }) {
  const tx = useTx();
  const tier = tierOf(m);
  const badge = tier === "free" ? <span className="badge-free">{tx("Ücretsiz", "Free")}</span> : tier === "local" ? <span className="badge-accent">{tx("Yerel", "Local")}</span> : tier === "subscription" ? <span className="badge-warn">{tx("Abonelik", "Subscription")}</span> : <span className="badge">{tx("Ücretli", "Paid")}</span>;
  const caps = (
    <div className="flex items-center gap-1.5 text-faint">
      {m.capabilities.tools && <span title={tx("Araç kullanımı", "Tool use")}><Wrench size={13} /></span>}
      {m.capabilities.vision && <span title={tx("Görsel girdi", "Vision")}><Eye size={13} /></span>}
      {m.capabilities.reasoning && <span title={tx("Akıl yürütme", "Reasoning")}><Brain size={13} /></span>}
      {m.inputModalities.includes("audio") && <span title="Audio"><Mic size={13} /></span>}
      {m.inputModalities.includes("video") && <span title="Video"><Video size={13} /></span>}
    </div>
  );
  const perf = stat && (stat.p50TtftMs || stat.p50TokensPerSec) ? (
    <div className="flex items-center gap-3 text-[11.5px] text-muted">
      {stat.p50TtftMs != null && <span title="p50 TTFT"><Zap size={11} className="inline -mt-0.5 text-warn" /> {Math.round(stat.p50TtftMs)} ms</span>}
      {stat.p50TokensPerSec != null && <span>{Math.round(stat.p50TokensPerSec)} tok/s</span>}
    </div>
  ) : null;
  const actions = (
    <div className="flex items-center gap-1.5">
      <button className="btn-primary !h-7 !px-2.5 !text-[12px]" onClick={onChat}><MessageSquare size={12} />{tx("Sohbet başlat", "Start chat")}</button>
      <button className={clsx("btn-secondary !h-7 !px-2.5 !text-[12px]", selected && "!border-accent !text-accent")} onClick={onSelect}>{selected ? <Check size={12} /> : <GitCompare size={12} />}{tx("Karşılaştır", "Compare")}</button>
      <button className="btn-icon !size-7" title={tx("Preset'e ekle", "Add to preset")} onClick={onPreset}><Plus size={14} /></button>
    </div>
  );
  if (view === "list") {
    return (
      <div className={clsx("card px-4 py-2.5 flex items-center gap-4", selected && "border-accent/60")}>
        <ProviderLogo name={m.provider} size={26} />
        <div className="min-w-0 w-64"><div className="font-medium truncate">{m.displayName}</div><div className="text-[11.5px] text-faint font-mono truncate flex items-center gap-1">{ref(m)}<CopyButton text={ref(m)} /></div></div>
        {badge}<span className="badge">{fmtCtx(m.contextWindow)}</span>{caps}
        <div className="flex-1">{perf}</div>{actions}
      </div>
    );
  }
  return (
    <div className={clsx("card p-4 flex flex-col gap-2.5 hover:border-line/80 transition-colors", selected && "border-accent/60")}>
      <div className="flex items-start gap-3">
        <ProviderLogo name={m.provider} size={34} />
        <div className="min-w-0 flex-1">
          <div className="font-semibold truncate">{m.displayName}</div>
          <div className="text-[11.5px] text-faint font-mono truncate flex items-center gap-0.5">{ref(m)}<CopyButton text={ref(m)} /></div>
        </div>
        {badge}
      </div>
      <div className="flex items-center gap-3">
        <span className="badge" title={tx("Bağlam penceresi", "Context window")}>{fmtCtx(m.contextWindow)} ctx</span>
        {caps}
        <div className="flex-1" />{perf}
      </div>
      <div className="flex flex-wrap gap-1 min-h-5">{m.tags.map((t) => <span key={t} className="badge">{t}</span>)}</div>
      <div className="mt-auto pt-1">{actions}</div>
    </div>
  );
}

function AddToPreset({ model, presets, onClose, onDone }: { model: ModelInfo | null; presets: Preset[]; onClose: () => void; onDone: () => Promise<void> }) {
  const tx = useTx();
  const [slug, setSlug] = useState<string>("");
  const [newName, setNewName] = useState("");
  if (!model) return null;
  const submit = async () => {
    const r = ref(model);
    if (slug && slug !== "__new") {
      const p = presets.find((x) => x.slug === slug)!;
      if (!p.models.includes(r)) await api.savePreset({ ...p, models: [...p.models, r] });
    } else {
      const name = newName.trim() || model.displayName;
      await api.savePreset({ slug: slugify(name), name, description: null, models: [r], routing: { ...DEFAULT_ROUTING }, systemPrompt: null, temperature: null, maxTokens: null, version: 1, updatedAt: Date.now() });
    }
    await onDone(); onClose();
  };
  return (
    <Modal open title={tx("Preset'e ekle", "Add to preset")} onClose={onClose} width={440}
      footer={<><button className="btn-ghost" onClick={onClose}>{tx("İptal", "Cancel")}</button><button className="btn-primary" onClick={submit}>{tx("Ekle", "Add")}</button></>}>
      <div className="text-[13px] text-muted"><span className="font-mono text-fg">{ref(model)}</span></div>
      <Select value={slug || "__new"} onChange={setSlug} options={[...presets.map((p) => ({ value: p.slug, label: p.name })), { value: "__new", label: tx("+ Yeni preset", "+ New preset") }]} />
      {(slug === "__new" || slug === "" || !presets.length) && <Field label={tx("Yeni preset adı", "New preset name")}><input className="input" value={newName} onChange={(e) => setNewName(e.target.value)} placeholder={model.displayName} /></Field>}
    </Modal>
  );
}

const slugify = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || `preset-${Date.now().toString(36)}`;

// ------------------------------------------------------------------ presets
function PresetsTab({ models, presets, reload }: { models: ModelInfo[]; presets: Preset[]; reload: () => Promise<void> }) {
  const tx = useTx();
  const [editing, setEditing] = useState<Preset | null>(null);
  const blank = (): Preset => ({ slug: "", name: "", description: "", models: [], routing: { ...DEFAULT_ROUTING }, systemPrompt: "", temperature: null, maxTokens: null, version: 0, updatedAt: Date.now() });
  return (
    <div className="space-y-3">
      <div className="flex justify-between items-center">
        <p className="text-[13px] text-muted max-w-2xl">{tx("Preset: sıralı model listesi (ilki birincil, kalanlar yedek) + yönlendirme tercihleri. @preset:isim ile veya hedef olarak seçilebilir.", "A preset is an ordered model list (first = primary, rest = fallbacks) plus routing preferences. Use it as a target anywhere.")}</p>
        <button className="btn-primary" onClick={() => setEditing(blank())}><Plus size={14} />{tx("Yeni preset", "New preset")}</button>
      </div>
      {presets.length === 0 ? <EmptyState icon={<Layers size={18} />} title={tx("Henüz preset yok", "No presets yet")} /> : (
        <div className="grid gap-3 grid-cols-[repeat(auto-fill,minmax(360px,1fr))]">
          {presets.map((p) => (
            <div key={p.slug} className="card p-4 space-y-2.5">
              <div className="flex items-center gap-2"><div className="font-semibold flex-1 truncate">{p.name}</div><span className="badge">v{p.version}</span><span className="text-[11px] text-faint font-mono">@preset:{p.slug}</span></div>
              {p.description && <div className="text-[13px] text-muted">{p.description}</div>}
              <ol className="space-y-1">{p.models.map((mm, i) => <li key={mm} className="flex items-center gap-2 text-[12.5px]"><span className={clsx("badge", i === 0 && "!bg-accent/15 !text-accent")}>{i === 0 ? tx("birincil", "primary") : `#${i + 1}`}</span><span className="font-mono truncate">{mm}</span></li>)}</ol>
              <div className="flex flex-wrap gap-1"><span className="badge">sort: {p.routing.sort}</span>{p.routing.freeOnly && <span className="badge-free">free only</span>}{p.temperature != null && <span className="badge">temp {p.temperature}</span>}{p.maxTokens != null && <span className="badge">max {p.maxTokens}</span>}</div>
              <div className="flex gap-2 pt-1">
                <button className="btn-secondary !h-7" onClick={() => setEditing(clonePreset(p))}>{tx("Düzenle", "Edit")}</button>
                <button className="btn-ghost !h-7" onClick={async () => { const s = await api.createSession({ kind: "chat", title: p.name, target: { type: "preset", slug: p.slug } }); if (s) openSession(s.id); }}><MessageSquare size={12} />{tx("Sohbet", "Chat")}</button>
                <button className="btn-ghost !h-7 !text-err ml-auto" onClick={async () => { await api.deletePreset(p.slug); await reload(); }}><Trash2 size={13} /></button>
              </div>
            </div>
          ))}
        </div>
      )}
      {editing && <PresetEditor preset={editing} models={models} onClose={() => setEditing(null)} onSaved={async () => { setEditing(null); await reload(); }} />}
    </div>
  );
}
const clonePreset = (p: Preset): Preset => JSON.parse(JSON.stringify(p));

function PresetEditor({ preset, models, onClose, onSaved }: { preset: Preset; models: ModelInfo[]; onClose: () => void; onSaved: () => Promise<void> }) {
  const tx = useTx();
  const isNew = preset.version === 0;
  const [p, setP] = useState(preset);
  const [pick, setPick] = useState("");
  const up = (patch: Partial<Preset>) => setP((x) => ({ ...x, ...patch }));
  const upR = (patch: Partial<RoutingPrefs>) => setP((x) => ({ ...x, routing: { ...x.routing, ...patch } }));
  const move = (i: number, d: number) => { const a = [...p.models]; const j = i + d; if (j < 0 || j >= a.length) return; [a[i], a[j]] = [a[j], a[i]]; up({ models: a }); };
  const save = async () => { await api.savePreset({ ...p, slug: isNew ? slugify(p.name) : p.slug }); await onSaved(); };
  const avail = models.map((m) => ref(m)).filter((r) => !p.models.includes(r));
  return (
    <Modal open title={isNew ? tx("Yeni preset", "New preset") : `${tx("Preset düzenle", "Edit preset")} (v${p.version})`} onClose={onClose} width={640}
      footer={<><button className="btn-ghost" onClick={onClose}>{tx("İptal", "Cancel")}</button><button className="btn-primary" disabled={!p.name.trim() || !p.models.length} onClick={save}>{tx("Kaydet", "Save")}</button></>}>
      <div className="grid grid-cols-2 gap-3">
        <Field label={tx("Ad", "Name")}><input className="input" value={p.name} onChange={(e) => up({ name: e.target.value })} /></Field>
        <Field label={tx("Açıklama", "Description")}><input className="input" value={p.description ?? ""} onChange={(e) => up({ description: e.target.value })} /></Field>
      </div>
      <Field label={tx("Modeller (ilk = birincil, sonrakiler yedek)", "Models (first = primary, rest = fallbacks)")}>
        <div className="space-y-1">
          {p.models.map((mm, i) => (
            <div key={mm} className="flex items-center gap-2 h-8 px-2 rounded-lg bg-bg border border-line">
              <span className="badge">{i + 1}</span><span className="font-mono text-[12.5px] flex-1 truncate">{mm}</span>
              <button className="btn-icon !size-6" onClick={() => move(i, -1)}><ArrowUp size={13} /></button>
              <button className="btn-icon !size-6" onClick={() => move(i, 1)}><ArrowDown size={13} /></button>
              <button className="btn-icon !size-6" onClick={() => up({ models: p.models.filter((x) => x !== mm) })}><Trash2 size={13} /></button>
            </div>
          ))}
          <div className="flex gap-2"><Select className="flex-1" value={pick} onChange={setPick} options={[{ value: "", label: tx("Model ekle…", "Add model…") }, ...avail.map((a) => ({ value: a, label: a }))]} />
            <button className="btn-secondary" disabled={!pick} onClick={() => { up({ models: [...p.models, pick] }); setPick(""); }}><Plus size={14} /></button></div>
        </div>
      </Field>
      <div className="grid grid-cols-2 gap-3">
        <Field label={tx("Sıralama", "Sort")}><Select value={p.routing.sort} onChange={(v) => upR({ sort: v as RouteSort })} options={SORT_OPTS(tx)} /></Field>
        <div className="flex items-end gap-6 pb-2">
          <label className="flex items-center gap-2 text-[13px]"><Toggle size="sm" checked={p.routing.allowFallbacks} onChange={(v) => upR({ allowFallbacks: v })} />{tx("Yedeklere izin ver", "Allow fallbacks")}</label>
          <label className="flex items-center gap-2 text-[13px]"><Toggle size="sm" checked={p.routing.freeOnly} onChange={(v) => upR({ freeOnly: v })} />{tx("Sadece ücretsiz", "Free only")}</label>
        </div>
        <Field label={tx("Sadece bu sağlayıcılar (only)", "Only providers")}><ListInput value={p.routing.only} onChange={(v) => upR({ only: v })} placeholder="groq, gemini" /></Field>
        <Field label={tx("Yok say (ignore)", "Ignore providers")}><ListInput value={p.routing.ignore} onChange={(v) => upR({ ignore: v })} placeholder="mistral" /></Field>
        <Field label="Temperature"><input className="input" type="number" step="0.1" min="0" max="2" value={p.temperature ?? ""} onChange={(e) => up({ temperature: e.target.value === "" ? null : Number(e.target.value) })} /></Field>
        <Field label="Max tokens"><input className="input" type="number" min="1" value={p.maxTokens ?? ""} onChange={(e) => up({ maxTokens: e.target.value === "" ? null : Number(e.target.value) })} /></Field>
      </div>
      <Field label={tx("Sistem istemi", "System prompt")}><textarea className="textarea" rows={3} value={p.systemPrompt ?? ""} onChange={(e) => up({ systemPrompt: e.target.value || null })} /></Field>
    </Modal>
  );
}
const SORT_OPTS = (tx: (a: string, b: string) => string): { value: string; label: string }[] => [
  { value: "free_first", label: tx("Ücretsiz önce", "Free first") }, { value: "price", label: tx("Fiyat", "Price") }, { value: "throughput", label: tx("Verim (tok/s)", "Throughput") },
  { value: "latency", label: tx("Gecikme", "Latency") }, { value: "quality", label: tx("Kalite", "Quality") },
];

// ------------------------------------------------------------------ routing
function RoutingTab({ models, presets }: { models: ModelInfo[]; presets: Preset[] }) {
  const tx = useTx();
  const [settings, , setSettings] = useAsync(() => api.getSettings(), null as AppSettings | null);
  const [saved, setSaved] = useState(false);
  if (!settings) return null;
  const save = async (patch: Partial<AppSettings>) => { const next = { ...settings, ...patch }; setSettings(next); await api.updateSettings(next); setSaved(true); setTimeout(() => setSaved(false), 1200); };
  const r = settings.routing;
  const setR = (patch: Partial<RoutingPrefs>) => save({ routing: { ...r, ...patch } });
  const targetOpts = [
    { value: "auto", label: "Auto" }, { value: "auto:free", label: "Auto (free)" },
    ...presets.map((p) => ({ value: `preset:${p.slug}`, label: `Preset · ${p.name}` })),
    ...models.map((m) => ({ value: `model:${ref(m)}`, label: ref(m) })),
  ];
  return (
    <div className="max-w-2xl space-y-5">
      <div className="card p-5 space-y-4">
        <div className="flex items-center justify-between"><h3 className="font-semibold">{tx("Varsayılan hedefler", "Default targets")}</h3>{saved && <span className="badge-free"><Check size={11} />{tx("Kaydedildi", "Saved")}</span>}</div>
        <Field label={tx("Yeni sohbetlerin varsayılan hedefi", "Default target for new chats")}>
          <Select value={targetToValue(settings.defaultTarget)} onChange={(v) => save({ defaultTarget: valueToTarget(v) })} options={targetOpts} />
        </Field>
        <Field label={tx("Plan modu modeli", "Plan-mode model")} hint={tx("Boşsa varsayılan hedef kullanılır.", "If empty the default target is used.")}>
          <Select value={settings.defaultPlanTarget ? targetToValue(settings.defaultPlanTarget) : ""} onChange={(v) => save({ defaultPlanTarget: v ? valueToTarget(v) : null })} options={[{ value: "", label: tx("— varsayılanı kullan —", "— use default —") }, ...targetOpts]} />
        </Field>
      </div>
      <div className="card p-5 space-y-4">
        <h3 className="font-semibold">{tx("Global yönlendirme tercihleri", "Global routing preferences")}</h3>
        <Field label={tx("Sıralama", "Sort")}><Select value={r.sort} onChange={(v) => setR({ sort: v as RouteSort })} options={SORT_OPTS(tx)} /></Field>
        <div className="grid grid-cols-2 gap-3">
          <Field label={tx("Sağlayıcı sırası (order)", "Provider order")}><ListInput value={r.order} onChange={(v) => setR({ order: v })} placeholder="cerebras, groq, gemini" /></Field>
          <div />
          <Field label={tx("Sadece bu sağlayıcılar", "Only providers")}><ListInput value={r.only} onChange={(v) => setR({ only: v })} /></Field>
          <Field label={tx("Yok say", "Ignore providers")}><ListInput value={r.ignore} onChange={(v) => setR({ ignore: v })} /></Field>
        </div>
        <div className="space-y-2.5">
          {([["allowFallbacks", tx("Hata durumunda yedek modellere geç", "Fall back to other models on error")], ["requireCapabilities", tx("Gerekli yetenekleri (araç, görsel) zorunlu kıl", "Require needed capabilities (tools, vision)")], ["freeOnly", tx("Sadece ücretsiz modeller", "Free models only")]] as const).map(([k, label]) => (
            <label key={k} className="flex items-center justify-between text-[13px]">{label}<Toggle checked={r[k]} onChange={(v) => setR({ [k]: v } as Partial<RoutingPrefs>)} /></label>
          ))}
        </div>
      </div>
    </div>
  );
}
