import { useEffect, useRef, useState } from "react";
import { AlertTriangle, Check, FolderOpen, Plus, Trash2 } from "lucide-react";
import { api } from "@/lib/api";
import type { AppSettings, AutoApprove, ModelInfo, Preset } from "@/lib/types";
import { setHubLang, useTx } from "../hubs-shared/i18n";
import { Field, Notice, Select, Toggle } from "../hubs-shared/ui";
import { openExternal, targetToValue, useAsync, valueToTarget } from "../hubs-shared/util";

/** Shared settings loader with debounced-free immediate save. */
function useSettings() {
  const [s, , setS] = useAsync(() => api.getSettings(), null as AppSettings | null);
  const [saved, setSaved] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const save = async (patch: Partial<AppSettings>) => {
    if (!s) return;
    const next = { ...s, ...patch };
    setS(next);
    const res = await api.updateSettings(next);
    if (res) setS(res);
    window.dispatchEvent(new CustomEvent("polymind:settings-changed", { detail: res ?? next }));
    setSaved(true); clearTimeout(timer.current); timer.current = setTimeout(() => setSaved(false), 1200);
  };
  return { s, save, saved };
}
const SavedBadge = ({ show }: { show: boolean }) => (show ? <span className="badge-free fixed top-4 right-6 z-40"><Check size={11} />Saved</span> : null);

// ------------------------------------------------------------------ aliases
export function Aliases() {
  const tx = useTx();
  const { s, save, saved } = useSettings();
  const [models] = useAsync(() => api.listModels(), [] as ModelInfo[]);
  const [presets] = useAsync(() => api.listPresets(), [] as Preset[]);
  const [handle, setHandle] = useState("");
  if (!s) return null;
  const opts = [{ value: "auto", label: "Auto" }, { value: "auto:free", label: "Auto (free)" }, ...presets.map((p) => ({ value: `preset:${p.slug}`, label: `Preset · ${p.name}` })), ...models.map((m) => ({ value: `model:${m.provider}/${m.id}`, label: `${m.provider}/${m.id}` }))];
  const clean = handle.replace(/^@/, "").replace(/[^a-zA-Z0-9_-]/g, "");
  return (
    <div className="space-y-4 max-w-3xl">
      <SavedBadge show={saved} />
      <p className="text-[13px] text-muted">{tx("Takma adlar: sohbette @claude, @gpt, @free gibi kısa adlarla bir modele veya preset'e yönlendirin.", "Aliases: route @claude, @gpt, @free … to a model or preset from chat.")}</p>
      <div className="card divide-y divide-line">
        {s.aliases.length === 0 && <div className="p-4 text-[13px] text-faint">{tx("Takma ad yok.", "No aliases.")}</div>}
        {s.aliases.map((a, i) => (
          <div key={a.handle} className="flex items-center gap-3 px-4 py-2">
            <span className="font-mono text-accent w-36 truncate">@{a.handle}</span><span className="text-faint">→</span>
            <Select className="flex-1" value={targetToValue(a.target)} onChange={(v) => save({ aliases: s.aliases.map((x, j) => (j === i ? { ...x, target: valueToTarget(v) } : x)) })}
              options={opts.some((o) => o.value === targetToValue(a.target)) ? opts : [{ value: targetToValue(a.target), label: targetToValue(a.target) }, ...opts]} />
            <button className="btn-icon hover:!text-err" onClick={() => save({ aliases: s.aliases.filter((_, j) => j !== i) })}><Trash2 size={14} /></button>
          </div>
        ))}
        <div className="flex items-center gap-3 px-4 py-3 bg-bg/40">
          <div className="relative w-36"><span className="absolute left-3 top-1/2 -translate-y-1/2 text-accent">@</span><input className="input pl-7 font-mono" placeholder="handle" value={handle} onChange={(e) => setHandle(e.target.value)} /></div>
          <button className="btn-primary" disabled={!clean || s.aliases.some((a) => a.handle === clean)} onClick={() => { save({ aliases: [...s.aliases, { handle: clean, target: { type: "auto", tags: ["free"] } }] }); setHandle(""); }}><Plus size={14} />{tx("Ekle", "Add")}</button>
        </div>
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ permissions
export function Permissions() {
  const tx = useTx();
  const { s, save, saved } = useSettings();
  if (!s) return null;
  const aa = s.autoApprove;
  const set = (p: Partial<AutoApprove>) => save({ autoApprove: { ...aa, ...p } });
  const rows: [keyof AutoApprove, string, string][] = [
    ["readProject", tx("Proje dosyalarını oku", "Read project files"), tx("Çalışma klasöründeki dosyaları onay istemeden okur.", "Reads files in the working folder without asking.")],
    ["readAll", tx("Tüm dosyaları oku", "Read all files"), tx("Proje dışındaki dosyalar da okunabilir.", "Also allows reading files outside the project.")],
    ["editProject", tx("Proje dosyalarını düzenle", "Edit project files"), tx("Çalışma klasöründe dosya oluşturur/değiştirir (checkpoint önerilir).", "Creates/modifies files in the working folder (checkpoints recommended).")],
    ["editAll", tx("Tüm dosyaları düzenle", "Edit all files"), tx("Proje dışındaki dosyalar da değiştirilebilir. Dikkatli olun.", "Also modifies files outside the project. Be careful.")],
    ["executeSafe", tx("Güvenli komutları çalıştır", "Run safe commands"), tx("ls, git status, cat gibi salt-okunur komutlar.", "Read-only commands such as ls, git status, cat.")],
    ["executeAll", tx("Tüm komutları çalıştır", "Run all commands"), tx("Her terminal komutu onaysız çalışır.", "Every terminal command runs without approval.")],
    ["browser", tx("Tarayıcı kullan", "Use the browser"), tx("Tarayıcı araçları (gezinme, tıklama) otomatik onaylanır.", "Browser tools (navigate, click) are auto-approved.")],
    ["network", tx("Ağ erişimi (fetch/arama)", "Network access (fetch/search)"), tx("Web getirme ve arama araçları otomatik onaylanır.", "Web fetch and search tools are auto-approved.")],
    ["mcp", tx("MCP araçları", "MCP tools"), tx("Tüm MCP araçları onaysız çağrılır; tek tek izin için MCP sayfasını kullanın.", "All MCP tools run without asking; use the MCP page for per-tool control.")],
  ];
  return (
    <div className="space-y-4 max-w-3xl">
      <SavedBadge show={saved} />
      <p className="text-[13px] text-muted">{tx("Otomatik onay: hangi eylemler için izin penceresi gösterilmesin? Tehlikeli eylemler (silme, git push -f vb.) YOLO dışında her zaman sorulur.", "Auto-approve: which actions skip the permission prompt? Dangerous actions (deletes, force-push …) always ask except in YOLO mode.")}</p>
      <div className="card divide-y divide-line">
        {rows.map(([k, title, desc]) => (
          <div key={k} className="flex items-center gap-4 px-4 py-3">
            <div className="flex-1"><div className="font-medium text-[13.5px]">{title}</div><div className="text-[12.5px] text-muted">{desc}</div></div>
            <Toggle checked={aa[k] as boolean} disabled={aa.yolo} onChange={(v) => set({ [k]: v } as Partial<AutoApprove>)} />
          </div>
        ))}
      </div>
      <div className="card divide-y divide-line">
        <div className="flex items-center gap-4 px-4 py-3"><div className="flex-1"><div className="font-medium text-[13.5px]">{tx("Bildirimler", "Notifications")}</div><div className="text-[12.5px] text-muted">{tx("Onay gerektiğinde veya görev bittiğinde masaüstü bildirimi gönder.", "Send a desktop notification when approval is needed or a task finishes.")}</div></div><Toggle checked={aa.notify} onChange={(v) => set({ notify: v })} /></div>
        <div className="flex items-center gap-4 px-4 py-3"><div className="flex-1"><div className="font-medium text-[13.5px]">{tx("Checkpoint'ler", "Checkpoints")}</div><div className="text-[12.5px] text-muted">{tx("Her yazma/komuttan sonra gölge git deposuna anlık görüntü al; geri yüklenebilir.", "Snapshot to a shadow git repo after each write/exec; restorable.")}</div></div><Toggle checked={s.checkpointsEnabled} onChange={(v) => save({ checkpointsEnabled: v })} /></div>
      </div>
      <div className="rounded-xl border border-err/50 bg-err/10 p-4 space-y-2">
        <div className="flex items-center gap-4">
          <AlertTriangle className="text-err shrink-0" size={20} />
          <div className="flex-1"><div className="font-semibold text-err">YOLO {tx("modu", "mode")}</div><div className="text-[12.5px] text-muted">{tx("TÜM eylemleri sormadan onaylar: dosya silme, komut çalıştırma, ağ ve MCP dahil. Yalnızca yedeklenmiş, güvenli ortamlarda kullanın.", "Approves EVERYTHING without asking: file deletion, commands, network and MCP included. Use only in backed-up, safe environments.")}</div></div>
          <Toggle checked={aa.yolo} onChange={(v) => set({ yolo: v })} />
        </div>
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ general
export function General() {
  const tx = useTx();
  const { s, save, saved } = useSettings();
  const [info] = useAsync(() => api.appInfo(), null as { version: string; dataDir: string; platform: string } | null);
  const [instr, setInstr] = useState<string | null>(null);
  useEffect(() => { if (s && instr === null) setInstr(s.globalInstructions); }, [s, instr]);
  if (!s) return null;
  const pickDir = async () => {
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const r = await open({ directory: true, multiple: false });
      if (typeof r === "string") save({ mediaOutputDir: r });
    } catch { /* browser: use text input */ }
  };
  return (
    <div className="space-y-5 max-w-3xl">
      <SavedBadge show={saved} />
      <div className="card p-5 space-y-4">
        <div className="grid grid-cols-2 gap-4">
          <Field label={tx("Tema", "Theme")}><Select value={s.theme} onChange={(v) => save({ theme: v as AppSettings["theme"] })} options={[{ value: "dark", label: tx("Koyu", "Dark") }, { value: "light", label: tx("Açık", "Light") }, { value: "system", label: tx("Sistem", "System") }]} /></Field>
          <Field label={tx("Dil", "Language")}><Select value={s.language} onChange={(v) => { setHubLang(v as "tr" | "en"); save({ language: v as "tr" | "en" }); }} options={[{ value: "tr", label: "Türkçe" }, { value: "en", label: "English" }]} /></Field>
        </div>
        <label className="flex items-center justify-between text-[13px]"><span><span className="font-medium">{tx("Enter ile gönder", "Send with Enter")}</span><span className="block text-[12px] text-muted">{tx("Kapalıysa Ctrl/Cmd+Enter gönderir, Enter satır ekler.", "When off, Ctrl/Cmd+Enter sends and Enter adds a newline.")}</span></span><Toggle checked={s.sendWithEnter} onChange={(v) => save({ sendWithEnter: v })} /></label>
      </div>
      <div className="card p-5 space-y-3">
        <Field label={tx("Genel talimatlar", "Global instructions")} hint={tx("Her sohbetin sistem istemine eklenir (AGENTS.md / CLAUDE.md / .clinerules ek olarak).", "Added to every chat's system prompt (in addition to AGENTS.md / CLAUDE.md / .clinerules).")}>
          <textarea className="textarea" rows={6} value={instr ?? ""} onChange={(e) => setInstr(e.target.value)} onBlur={() => instr !== null && instr !== s.globalInstructions && save({ globalInstructions: instr })} placeholder={tx("Örn: Her zaman Türkçe yanıt ver. Kod yorumları İngilizce olsun.", "e.g. Always answer concisely. Prefer TypeScript.")} />
        </Field>
      </div>
      <div className="card p-5 space-y-3">
        <Field label={tx("Medya çıktı klasörü", "Media output folder")}>
          <div className="flex gap-2"><input className="input font-mono" value={s.mediaOutputDir ?? ""} placeholder={tx("Varsayılan (uygulama veri klasörü)", "Default (app data folder)")} onChange={(e) => save({ mediaOutputDir: e.target.value || null })} /><button className="btn-secondary" onClick={pickDir}><FolderOpen size={14} />{tx("Seç", "Browse")}</button></div>
        </Field>
        <Field label={tx("Veri klasörü", "Data folder")}><input className="input font-mono" readOnly value={info?.dataDir ?? "…"} /></Field>
      </div>
      <div className="card p-5 space-y-2">
        <div className="flex items-center gap-2"><span className="font-semibold text-[15px]">Polymind</span>{info && <span className="badge">v{info.version}</span>}{info && <span className="badge">{info.platform}</span>}</div>
        <p className="text-[13px] text-muted">{tx("Açık kaynak, faturalandırmasız yapay zekâ çalışma tezgâhı. Ücretsiz API'leri, kendi hesaplarınızı ve yerel modelleri tek yerde birleştirir.", "An open-source, billing-free AI workbench. Pools free APIs, your own accounts and local models in one place.")}</p>
        <Notice kind="info">{tx("Fiyatlandırma/kredi yok. Sağlayıcılar yalnızca kendi kayıt sayfalarına yönlendirir.", "No pricing or credits. Providers only link to their own sign-up pages.")}</Notice>
        <button className="btn-ghost !h-7 !px-0" onClick={() => openExternal("https://github.com/")}>{tx("Kaynak kodu", "Source code")} →</button>
      </div>
    </div>
  );
}
