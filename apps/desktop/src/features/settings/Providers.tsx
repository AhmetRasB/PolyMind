import { useState } from "react";
import { ArrowDown, ArrowUp, ChevronDown, ChevronRight, ExternalLink, Loader2, Plus, Trash2, Zap } from "lucide-react";
import { api } from "@/lib/api";
import type { ModelInfo, ProviderConfig, ProviderHealth, ProviderStatus, ProviderTier } from "@/lib/types";
import { useTx } from "../hubs-shared/i18n";
import { Dot, Field, KeyInput, Modal, Notice, ProviderLogo, Toggle } from "../hubs-shared/ui";
import { fmtNum, openExternal, useAsync } from "../hubs-shared/util";

const TIERS: ProviderTier[] = ["free", "paid", "local", "subscription"];

export function healthInfo(h: ProviderHealth, tx: (a: string, b: string) => string): { color: "ok" | "warn" | "err" | "faint"; label: string } {
  switch (h) {
    case "ok": return { color: "ok", label: tx("Sağlıklı", "Healthy") };
    case "no_key": return { color: "faint", label: tx("Anahtar yok", "No key") };
    case "auth_error": return { color: "err", label: tx("Yetki hatası", "Auth error") };
    case "rate_limited": return { color: "warn", label: tx("Hız sınırı", "Rate limited") };
    case "down": return { color: "err", label: tx("Erişilemiyor", "Down") };
    case "not_installed": return { color: "faint", label: tx("Kurulu değil", "Not installed") };
    default: return { color: "faint", label: tx("Bilinmiyor", "Unknown") };
  }
}

export default function Providers() {
  const tx = useTx();
  const [list, reload] = useAsync(() => api.listProviders(), [] as ProviderStatus[]);
  const [open, setOpen] = useState<string | null>(null);
  const [custom, setCustom] = useState(false);
  const tierLabel: Record<ProviderTier, string> = { free: tx("Ücretsiz", "Free"), paid: tx("Ücretli (kendi anahtarınız)", "Paid (bring your key)"), local: tx("Yerel", "Local"), subscription: tx("Abonelik (CLI)", "Subscription (CLI)") };
  return (
    <div className="space-y-6 max-w-3xl">
      <div className="flex items-start justify-between gap-4">
        <p className="text-[13px] text-muted">{tx("Sağlayıcıları etkinleştirin, API anahtarlarını ekleyin. Anahtarlar işletim sistemi anahtar zincirinde saklanır; birden fazla anahtar öncelik sırasıyla döndürülür.", "Enable providers and add API keys. Keys live in the OS keychain; multiple keys rotate by priority.")}</p>
        <button className="btn-secondary shrink-0" onClick={() => setCustom(true)}><Plus size={14} />{tx("Özel sağlayıcı", "Custom provider")}</button>
      </div>
      {TIERS.map((tier) => {
        const items = list.filter((p) => p.config.tier === tier);
        if (!items.length) return null;
        return (
          <section key={tier} className="space-y-2">
            <div className="section-title">{tierLabel[tier]} · {items.length}</div>
            <div className="card divide-y divide-line overflow-hidden">
              {items.map((p) => <ProviderRow key={p.config.id} p={p} open={open === p.config.id} onToggleOpen={() => setOpen(open === p.config.id ? null : p.config.id)} reload={reload} />)}
            </div>
          </section>
        );
      })}
      {custom && <CustomProviderModal onClose={() => setCustom(false)} onSaved={async () => { setCustom(false); await reload(); }} />}
    </div>
  );
}

function ProviderRow({ p, open, onToggleOpen, reload }: { p: ProviderStatus; open: boolean; onToggleOpen: () => void; reload: () => Promise<void> }) {
  const tx = useTx();
  const h = healthInfo(p.health, tx);
  const c = p.config;
  const [label, setLabel] = useState("");
  const [key, setKey] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<ProviderStatus | null>(null);
  const needsKey = c.auth === "api_key";

  const addKey = async () => {
    setErr(null);
    try { await api.addProviderKey(c.id, label.trim() || `key${p.keys.length + 1}`, key.trim()); setLabel(""); setKey(""); await reload(); } catch (e: any) { setErr(String(e?.message ?? e)); }
  };
  const test = async () => { setTesting(true); setTestResult(null); try { setTestResult(await api.testProvider(c.id)); await reload(); } catch (e: any) { setErr(String(e?.message ?? e)); } finally { setTesting(false); } };

  return (
    <div>
      <div className="flex items-center gap-3 px-4 py-3 cursor-pointer hover:bg-elev-2/40" onClick={onToggleOpen}>
        {open ? <ChevronDown size={14} className="text-faint" /> : <ChevronRight size={14} className="text-faint" />}
        <ProviderLogo name={c.displayName} id={c.id} />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2"><span className="font-medium">{c.displayName}</span>{!c.builtin && <span className="badge">custom</span>}</div>
          <div className="text-[12px] text-muted truncate">{c.description}</div>
        </div>
        <div className="hidden md:flex items-center gap-4 text-[12px] text-muted shrink-0">
          <span className="flex items-center gap-1.5" title={h.label}><Dot color={h.color} />{h.label}</span>
          <span className="w-20 text-right">{p.modelCount} {tx("model", "models")}</span>
          <span className="w-24 text-right">{fmtNum(p.requestsToday)} {tx("istek/gün", "req today")}</span>
        </div>
        <div onClick={(e) => e.stopPropagation()}><Toggle checked={p.enabled} onChange={async (v) => { await api.setProviderEnabled(c.id, v); await reload(); }} /></div>
      </div>
      {open && (
        <div className="px-4 pb-4 pt-1 pl-[58px] space-y-3 bg-bg/40">
          {c.freeTier?.notes && <div className="text-[12.5px] text-muted"><span className="text-free font-medium">{tx("Ücretsiz katman", "Free tier")}:</span> {c.freeTier.notes}</div>}
          <div className="flex flex-wrap gap-2">
            {c.signupUrl && <button className="btn-secondary !h-7" onClick={() => openExternal(c.signupUrl!)}>{needsKey ? tx("Anahtar al", "Get a key") : tx("Kurulum / giriş", "Get / sign in")} <ExternalLink size={12} /></button>}
            {c.docsUrl && <button className="btn-ghost !h-7" onClick={() => openExternal(c.docsUrl!)}>{tx("Dokümanlar", "Docs")} <ExternalLink size={12} /></button>}
            <button className="btn-ghost !h-7" disabled={testing} onClick={test}>{testing ? <Loader2 size={12} className="animate-spin" /> : <Zap size={12} />}{tx("Test et", "Test")}</button>
          </div>
          {testResult && <Notice kind={testResult.health === "ok" ? "ok" : "warn"}>{healthInfo(testResult.health, tx).label}{testResult.lastError ? ` — ${testResult.lastError}` : ""}</Notice>}
          {err && <Notice kind="err">{err}</Notice>}

          {needsKey && (
            <div className="space-y-2">
              <div className="label">{tx("API anahtarları", "API keys")} ({p.keys.length})</div>
              {p.keys.length === 0 && <div className="text-[12.5px] text-faint">{tx("Henüz anahtar yok.", "No keys yet.")}</div>}
              {p.keys.map((k, i) => (
                <div key={k.label} className="flex items-center gap-2 h-9 px-3 rounded-lg bg-elev border border-line">
                  <span className="badge">{i + 1}</span><span className="font-medium text-[13px] w-24 truncate">{k.label}</span><span className="font-mono text-[12px] text-muted flex-1 truncate">{k.masked}</span>
                  {k.lastError && <span className="badge-err">{k.lastError}</span>}
                  <button className="btn-icon !size-6" disabled={i === 0} onClick={async () => { await api.setKeyPriority(c.id, k.label, i - 1); await reload(); }}><ArrowUp size={13} /></button>
                  <button className="btn-icon !size-6" disabled={i === p.keys.length - 1} onClick={async () => { await api.setKeyPriority(c.id, k.label, i + 1); await reload(); }}><ArrowDown size={13} /></button>
                  <button className="btn-icon !size-6 hover:!text-err" onClick={async () => { await api.removeProviderKey(c.id, k.label); await reload(); }}><Trash2 size={13} /></button>
                </div>
              ))}
              <div className="flex gap-2">
                <input className="input !w-32" placeholder={tx("Etiket", "Label")} value={label} onChange={(e) => setLabel(e.target.value)} />
                <KeyInput className="flex-1" value={key} onChange={setKey} placeholder={tx("API anahtarı yapıştır…", "Paste API key…")} />
                <button className="btn-primary" disabled={!key.trim()} onClick={addKey}><Plus size={14} />{tx("Ekle", "Add")}</button>
              </div>
            </div>
          )}
          {c.auth === "cli_login" && <div className="text-[12.5px] text-muted">{tx("Bu sağlayıcı yüklü CLI oturumunuzu kullanır. Durum ve giriş talimatları için “Hesaplar (CLI)” sekmesine bakın.", "This provider uses your installed CLI session. See the “Accounts (CLI)” tab for status and login steps.")}</div>}
          {c.auth === "none" && <div className="text-[12.5px] text-muted">{tx("Anahtar gerekmez. Çalışan çalışma zamanları “Yerel modeller” sekmesinde.", "No key needed. Detected runtimes are in the “Local models” tab.")}{c.baseUrl && <span className="font-mono text-faint"> · {c.baseUrl}</span>}</div>}
        </div>
      )}
    </div>
  );
}

function CustomProviderModal({ onClose, onSaved }: { onClose: () => void; onSaved: () => Promise<void> }) {
  const tx = useTx();
  const [name, setName] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [key, setKey] = useState("");
  const [headers, setHeaders] = useState("");
  const [modelIds, setModelIds] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const valid = name.trim() && /^https?:\/\//.test(baseUrl.trim());
  const save = async () => {
    setErr(null);
    try {
      const idv = name.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
      const extra: Record<string, string> = {};
      for (const line of headers.split("\n")) { const i = line.indexOf(":"); if (i > 0) extra[line.slice(0, i).trim()] = line.slice(i + 1).trim(); }
      const defaultModels: ModelInfo[] = modelIds.split(/[,\n]/).map((s) => s.trim()).filter(Boolean).map((mid) => ({
        id: mid, provider: idv, displayName: mid, description: null, contextWindow: null, maxOutput: null,
        capabilities: { tools: true, vision: false, reasoning: false, streaming: true, jsonMode: true }, inputModalities: ["text"], outputModalities: ["text"], pricing: { type: "unknown" }, free: false, tags: [],
      }));
      const cfg: ProviderConfig = { id: idv, displayName: name.trim(), kind: "openai_compatible", tier: "paid", baseUrl: baseUrl.trim().replace(/\/$/, ""), auth: key ? "api_key" : "none", extraHeaders: extra, defaultModels, builtin: false, description: tx("Özel OpenAI uyumlu sağlayıcı", "Custom OpenAI-compatible provider") };
      await api.saveCustomProvider(cfg);
      if (key.trim()) await api.addProviderKey(idv, "default", key.trim());
      await onSaved();
    } catch (e: any) { setErr(String(e?.message ?? e)); }
  };
  return (
    <Modal open title={tx("Özel sağlayıcı ekle", "Add custom provider")} onClose={onClose}
      footer={<><button className="btn-ghost" onClick={onClose}>{tx("İptal", "Cancel")}</button><button className="btn-primary" disabled={!valid} onClick={save}>{tx("Kaydet", "Save")}</button></>}>
      <Field label={tx("Ad", "Name")}><input className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder="My vLLM server" /></Field>
      <Field label="Base URL (OpenAI-compatible)" hint="https://host/v1"><input className="input font-mono" value={baseUrl} onChange={(e) => setBaseUrl(e.target.value)} placeholder="https://api.example.com/v1" /></Field>
      <Field label={tx("API anahtarı (opsiyonel)", "API key (optional)")}><KeyInput value={key} onChange={setKey} /></Field>
      <Field label={tx("Ek başlıklar (satır başına “Ad: değer”)", "Extra headers (one “Name: value” per line)")}><textarea className="textarea font-mono" rows={2} value={headers} onChange={(e) => setHeaders(e.target.value)} /></Field>
      <Field label={tx("Model kimlikleri (virgülle)", "Model ids (comma separated)")}><input className="input font-mono" value={modelIds} onChange={(e) => setModelIds(e.target.value)} placeholder="llama-3.3-70b, qwen3-32b" /></Field>
      {err && <Notice kind="err">{err}</Notice>}
    </Modal>
  );
}
