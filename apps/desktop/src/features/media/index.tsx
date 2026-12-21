import { useEffect, useMemo, useState } from "react";
import clsx from "clsx";
import { AudioLines, Clapperboard, FileAudio, FolderOpen, ImageIcon, Loader2, Music, Play, Sparkles, X, ExternalLink, FileText } from "lucide-react";
import { convertFileSrc } from "@tauri-apps/api/core";
import { api, isTauri } from "@/lib/api";
import type { MediaAsset, MediaJob, MediaKind, MediaModelInfo, MediaRequest } from "@/lib/types";
import { useTx } from "../hubs-shared/i18n";
import { Chip, CopyButton, EmptyState, Field, Notice, PageHeader, Select, Tabs } from "../hubs-shared/ui";
import { fmtTime, openSettings, useAsync, useStatusTopic } from "../hubs-shared/util";

const KINDS: { id: MediaKind; icon: React.ReactNode; tr: string; en: string }[] = [
  { id: "image", icon: <ImageIcon size={14} />, tr: "Görsel", en: "Image" },
  { id: "video", icon: <Clapperboard size={14} />, tr: "Video", en: "Video" },
  { id: "speech", icon: <AudioLines size={14} />, tr: "Konuşma", en: "Speech" },
  { id: "transcription", icon: <FileAudio size={14} />, tr: "Transkripsiyon", en: "Transcription" },
  { id: "music", icon: <Music size={14} />, tr: "Müzik", en: "Music" },
];

function assetUrl(path: string): string {
  if (/^(data:|https?:|blob:)/.test(path)) return path;
  return isTauri ? convertFileSrc(path) : "";
}

async function openPathSafe(path: string, reveal: boolean) {
  try {
    const o = await import("@tauri-apps/plugin-opener");
    if (reveal) await o.revealItemInDir(path); else await o.openPath(path);
  } catch { /* not in tauri */ }
}

export default function MediaPage() {
  const tx = useTx();
  const [kind, setKind] = useState<MediaKind>("image");
  const [allModels] = useAsync(() => api.listMediaModels(), [] as MediaModelInfo[]);
  const models = useMemo(() => allModels.filter((m) => m.kind === kind), [allModels, kind]);
  const [selected, setSelected] = useState<string[]>([]);
  const [prompt, setPrompt] = useState("");
  const [negative, setNegative] = useState("");
  const [size, setSize] = useState("1024x1024");
  const [count, setCount] = useState(1);
  const [duration, setDuration] = useState(8);
  const [seed, setSeed] = useState("");
  const [voice, setVoice] = useState("");
  const [inputPath, setInputPath] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [jobs, reloadJobs, setJobs] = useAsync(() => api.listMediaJobs(200), [] as MediaJob[]);
  const [filter, setFilter] = useState<"all" | MediaKind>("all");

  // reset selection when kind changes: preselect free & no key
  useEffect(() => {
    setSelected(models.filter((m) => m.free && !m.needsKey).slice(0, 2).map((m) => m.model));
    const sizes = models.flatMap((m) => m.sizes);
    setSize(sizes.includes("1024x1024") ? "1024x1024" : sizes[0] ?? "");
    setVoice("");
  }, [kind, models.length]);

  useStatusTopic("media_job", (j: MediaJob) => {
    setJobs((prev: MediaJob[]) => (prev.some((x) => x.id === j.id) ? prev.map((x) => (x.id === j.id ? j : x)) : [j, ...prev]));
  });

  const voices = useMemo(() => [...new Set(models.filter((m) => selected.includes(m.model)).flatMap((m) => m.voices))], [models, selected]);
  const sizes = useMemo(() => [...new Set(models.flatMap((m) => m.sizes))], [models]);
  const needsFile = kind === "transcription";
  const canFile = kind === "transcription" || kind === "video";
  const canGo = selected.length > 0 && (needsFile ? !!inputPath : !!prompt.trim());

  const pickFile = async () => {
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const r = await open({ multiple: false, directory: false });
      if (typeof r === "string") setInputPath(r);
    } catch { /* browser */ }
  };

  const generate = async () => {
    setBusy(true); setErr(null);
    const req: MediaRequest = {
      kind, prompt: prompt.trim(), models: selected,
      negativePrompt: kind === "image" && negative.trim() ? negative.trim() : null,
      size: kind === "image" || kind === "video" ? size || null : null,
      count: kind === "image" ? count : null, voice: kind === "speech" ? voice || voices[0] || null : null,
      durationSecs: kind === "video" || kind === "music" ? duration : null,
      seed: seed.trim() && !isNaN(Number(seed)) ? Number(seed) : null, inputPath: inputPath || null, language: null,
    };
    try { const created = await api.generateMedia(req); setJobs((prev: MediaJob[]) => [...created.filter((c) => !prev.some((p) => p.id === c.id)), ...prev]); }
    catch (e: any) { setErr(String(e?.message ?? e)); } finally { setBusy(false); }
  };

  const batches = useMemo(() => {
    const m = new Map<string, MediaJob[]>();
    for (const j of jobs) if (filter === "all" || j.kind === filter) (m.get(j.batchId) ?? m.set(j.batchId, []).get(j.batchId)!).push(j);
    return [...m.entries()].sort((a, b) => Math.max(...b[1].map((j) => j.createdAt)) - Math.max(...a[1].map((j) => j.createdAt)));
  }, [jobs, filter]);

  const toggleModel = (m: MediaModelInfo) => setSelected((s) => (s.includes(m.model) ? s.filter((x) => x !== m.model) : [...s, m.model]));

  return (
    <div className="page">
      <PageHeader title={tx("Medya Stüdyosu", "Media Studio")} subtitle={tx("Aynı istemi birden çok modelde çalıştırın, sonuçları yan yana karşılaştırın.", "Run one prompt across several models and compare results side by side.")} />
      <Tabs className="mb-5" value={kind} onChange={setKind} tabs={KINDS.map((k) => ({ id: k.id, label: tx(k.tr, k.en), icon: k.icon }))} />

      <div className="card p-5 space-y-4 mb-6">
        {kind !== "transcription" && (
          <Field label={kind === "speech" ? tx("Metin", "Text") : tx("İstem", "Prompt")}>
            <textarea className="textarea" rows={3} value={prompt} onChange={(e) => setPrompt(e.target.value)} placeholder={{ image: tx("Gün batımında bir Boğaz manzarası, yağlı boya…", "A Bosphorus sunset, oil painting…"), video: tx("Dalgalara vuran ışık, sinematik çekim…", "Light on waves, cinematic shot…"), speech: tx("Seslendirilecek metni yazın…", "Text to speak…"), music: tx("Sakin lo-fi, piyano ve yağmur sesi…", "Calm lo-fi with piano and rain…"), transcription: "" }[kind]} />
          </Field>
        )}
        {kind === "image" && <Field label={tx("Negatif istem", "Negative prompt")}><input className="input" value={negative} onChange={(e) => setNegative(e.target.value)} placeholder={tx("bulanık, düşük kalite…", "blurry, low quality…")} /></Field>}
        {canFile && (
          <Field label={kind === "transcription" ? tx("Ses / video dosyası", "Audio / video file") : tx("Girdi görseli (görselden videoya, opsiyonel)", "Input image (image-to-video, optional)")}>
            <div className="flex gap-2"><input className="input font-mono" value={inputPath} onChange={(e) => setInputPath(e.target.value)} placeholder="C:\\path\\file" /><button className="btn-secondary" onClick={pickFile}><FolderOpen size={14} />{tx("Seç", "Browse")}</button></div>
          </Field>
        )}
        <div className="flex flex-wrap gap-4 items-end">
          {(kind === "image" || kind === "video") && sizes.length > 0 && <Field label={tx("Boyut", "Size")}><Select className="!w-36" value={size} onChange={setSize} options={sizes.map((s) => ({ value: s, label: s }))} /></Field>}
          {kind === "image" && <Field label={tx("Adet", "Count")}><input className="input !w-20" type="number" min={1} max={4} value={count} onChange={(e) => setCount(Math.max(1, Math.min(4, Number(e.target.value) || 1)))} /></Field>}
          {(kind === "video" || kind === "music") && <Field label={tx("Süre (sn)", "Duration (s)")}><input className="input !w-24" type="number" min={1} max={60} value={duration} onChange={(e) => setDuration(Number(e.target.value) || 5)} /></Field>}
          {kind === "speech" && <Field label={tx("Ses", "Voice")}><Select className="!w-52" value={voice} onChange={setVoice} options={[{ value: "", label: tx("Varsayılan", "Default") }, ...voices.map((v) => ({ value: v, label: v }))]} /></Field>}
          {kind !== "transcription" && kind !== "speech" && <Field label="Seed"><input className="input !w-28" value={seed} onChange={(e) => setSeed(e.target.value)} placeholder={tx("rastgele", "random")} /></Field>}
        </div>

        <Field label={`${tx("Modeller", "Models")} (${selected.length})`} hint={tx("Birden çok model seçin; her biri ayrı sütunda sonuç üretir. Anahtar gereken modeller için Ayarlar'dan anahtar ekleyin.", "Pick several models; each produces its own column. Add a key in Settings for models that need one.")}>
          <div className="flex flex-wrap gap-1.5">
            {models.map((m) => {
              const blocked = m.needsKey;
              return (
                <span key={m.model} className="inline-flex items-center gap-1">
                  <Chip active={selected.includes(m.model)} disabled={blocked} onClick={() => toggleModel(m)} title={m.description ?? m.model}>
                    {m.displayName}
                    {m.free && !blocked && <span className="text-free text-[10px]">{m.local ? "local" : "free"}</span>}
                    {m.priceHint && !m.free && <span className="text-faint text-[10px]">{m.priceHint}</span>}
                  </Chip>
                  {blocked && <button className="text-[11px] text-accent hover:underline" onClick={() => openSettings("providers")}>{tx("anahtar ekle", "add key")}</button>}
                </span>
              );
            })}
            {models.length === 0 && <span className="text-[12.5px] text-faint">{tx("Bu tür için model yok.", "No models for this kind.")}</span>}
          </div>
        </Field>
        {err && <Notice kind="err">{err}</Notice>}
        <div className="flex justify-end"><button className="btn-primary !h-9 !px-5" disabled={!canGo || busy} onClick={generate}>{busy ? <Loader2 size={14} className="animate-spin" /> : <Sparkles size={14} />}{tx("Üret", "Generate")}{selected.length > 1 ? ` (${selected.length})` : ""}</button></div>
      </div>

      <div className="flex items-center justify-between mb-3">
        <h2 className="font-semibold">{tx("Sonuçlar & geçmiş", "Results & history")}</h2>
        <div className="flex gap-1.5"><Chip active={filter === "all"} onClick={() => setFilter("all")}>{tx("Hepsi", "All")}</Chip>{KINDS.map((k) => <Chip key={k.id} active={filter === k.id} onClick={() => setFilter(k.id)}>{tx(k.tr, k.en)}</Chip>)}</div>
      </div>
      {batches.length === 0 ? <EmptyState icon={<ImageIcon size={18} />} title={tx("Henüz üretim yok", "Nothing generated yet")} hint={tx("Yukarıdan bir istem yazıp modelleri seçin.", "Write a prompt above and pick models.")} /> : (
        <div className="space-y-5">
          {batches.map(([bid, js]) => (
            <div key={bid} className="card p-4 space-y-3">
              <div className="flex items-center gap-2 text-[12.5px]"><span className="badge">{js[0].kind}</span><span className="text-muted truncate flex-1">{js[0].prompt || "—"}</span><span className="text-faint">{fmtTime(js[0].createdAt)}</span></div>
              <div className="grid gap-3" style={{ gridTemplateColumns: `repeat(${Math.min(js.length, 4)}, minmax(0, 1fr))` }}>
                {js.slice().reverse().map((j) => <JobColumn key={j.id} j={j} onCancel={async () => { await api.cancelMediaJob(j.id); await reloadJobs(); }} />)}
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

function JobColumn({ j, onCancel }: { j: MediaJob; onCancel: () => void }) {
  const tx = useTx();
  const active = j.status === "queued" || j.status === "running";
  const pct = Math.round((j.progress ?? 0) * 100);
  return (
    <div className="rounded-lg border border-line bg-bg/40 p-3 space-y-2 min-w-0">
      <div className="flex items-center gap-2"><span className="font-mono text-[12px] truncate flex-1" title={j.model}>{j.model}</span>
        {active ? <button className="btn-icon !size-6" title={tx("İptal", "Cancel")} onClick={onCancel}><X size={13} /></button> : <span className={clsx("badge", j.status === "succeeded" && "!bg-ok/15 !text-ok", j.status === "failed" && "!bg-err/15 !text-err")}>{j.status}</span>}
      </div>
      {active && <div className="space-y-1"><div className="h-1.5 rounded bg-elev-2 overflow-hidden"><div className="h-full bg-accent transition-all" style={{ width: `${j.status === "queued" ? 3 : Math.max(pct, 5)}%` }} /></div><div className="text-[11.5px] text-faint">{j.status === "queued" ? tx("Sırada…", "Queued…") : `${pct}%`}</div></div>}
      {j.status === "failed" && <div className="text-[12px] text-err">{j.error ?? "error"}</div>}
      {j.status === "cancelled" && <div className="text-[12px] text-faint">{tx("İptal edildi", "Cancelled")}</div>}
      {j.assets.map((a, i) => <AssetView key={i} a={a} kind={j.kind} />)}
    </div>
  );
}

function AssetView({ a, kind }: { a: MediaAsset; kind: MediaKind }) {
  const tx = useTx();
  const url = assetUrl(a.path);
  const isFile = !/^data:/.test(a.path);
  return (
    <div className="space-y-1.5">
      {a.mime.startsWith("image/") && (url ? <img src={url} alt="" className="w-full rounded-lg border border-line" /> : <div className="aspect-square rounded-lg bg-elev-2 grid place-items-center text-faint"><ImageIcon size={22} /></div>)}
      {a.mime.startsWith("video/") && (url ? <video src={url} controls className="w-full rounded-lg" /> : <div className="aspect-video rounded-lg bg-elev-2 grid place-items-center text-faint"><Play size={22} /></div>)}
      {a.mime.startsWith("audio/") && (url ? <audio src={url} controls className="w-full" /> : <div className="h-12 rounded-lg bg-elev-2 grid place-items-center text-faint text-[12px]"><span className="flex items-center gap-1.5"><AudioLines size={14} />{a.durationSecs ?? ""}s {kind}</span></div>)}
      {a.text && <div className="relative rounded-lg bg-elev-2 p-2.5 pr-8 text-[12.5px] whitespace-pre-wrap max-h-48 overflow-y-auto"><FileText size={12} className="inline mr-1 text-faint" />{a.text}<CopyButton text={a.text} className="absolute top-1 right-1" /></div>}
      {isFile && isTauri && (
        <div className="flex gap-1"><button className="btn-ghost !h-6 !px-2 !text-[11px]" onClick={() => openPathSafe(a.path, false)}><ExternalLink size={11} />{tx("Aç", "Open")}</button><button className="btn-ghost !h-6 !px-2 !text-[11px]" onClick={() => openPathSafe(a.path, true)}><FolderOpen size={11} />{tx("Klasörde göster", "Reveal")}</button></div>
      )}
    </div>
  );
}
