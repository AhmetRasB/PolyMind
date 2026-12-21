import { useState } from "react";
import { Download, ExternalLink, Loader2, RefreshCw, Terminal } from "lucide-react";
import { api } from "@/lib/api";
import type { LocalRuntime, ProviderStatus } from "@/lib/types";
import { useTx } from "../hubs-shared/i18n";
import { CodeBlock, Dot, ProviderLogo, Toggle } from "../hubs-shared/ui";
import { openExternal, useAsync, useStatusTopic } from "../hubs-shared/util";

type Cli = { id: string; command: string; installed: boolean; loggedIn: boolean | null; version?: string | null };

const CLI_INFO: Record<string, { name: string; provider: string; install: string; login: string; url: string; desc: [string, string] }> = {
  claude: { name: "Claude Code", provider: "claude-cli", install: "npm install -g @anthropic-ai/claude-code", login: "claude   # ilk açılışta /login", url: "https://docs.claude.com/en/docs/claude-code/setup", desc: ["Claude Pro / Max aboneliğiniz ile Sonnet ve Opus.", "Sonnet & Opus through your Claude Pro / Max plan."] },
  codex: { name: "Codex CLI", provider: "codex-cli", install: "npm install -g @openai/codex", login: "codex login", url: "https://developers.openai.com/codex/cli", desc: ["ChatGPT Plus / Pro hesabınız ile GPT modelleri.", "GPT models through your ChatGPT Plus / Pro account."] },
  gemini: { name: "Gemini CLI", provider: "gemini-cli", install: "npm install -g @google/gemini-cli", login: "gemini   # Google ile giriş yapın", url: "https://github.com/google-gemini/gemini-cli", desc: ["Google hesabınız ile cömert ücretsiz Gemini kotası.", "Generous free Gemini quota with your Google account."] },
};

export function CliAccounts() {
  const tx = useTx();
  const [bridges, reload, , loading] = useAsync(() => api.detectCliBridges() as Promise<Cli[]>, [] as Cli[]);
  const [provs, reloadProv] = useAsync(() => api.listProviders(), [] as ProviderStatus[]);
  const [busy, setBusy] = useState(false);
  const rescan = async () => { setBusy(true); await Promise.all([reload(), reloadProv()]); setBusy(false); };
  return (
    <div className="space-y-4 max-w-3xl">
      <div className="flex items-start justify-between gap-4">
        <p className="text-[13px] text-muted">{tx("Zaten giriş yaptığınız resmi CLI'ları bağlayın; abonelik kotanız Polymind içinde kullanılır. Parola veya token paylaşılmaz.", "Connect the official CLIs you are already signed in to; your subscription quota is used inside Polymind. No passwords or tokens are shared.")}</p>
        <button className="btn-secondary shrink-0" onClick={rescan} disabled={busy}><RefreshCw size={14} className={busy ? "animate-spin" : ""} />{tx("Yeniden tara", "Rescan")}</button>
      </div>
      {loading && <div className="text-muted text-[13px]"><Loader2 size={14} className="inline animate-spin mr-1" />{tx("Taranıyor…", "Scanning…")}</div>}
      {bridges.map((b) => {
        const info = CLI_INFO[b.id] ?? { name: b.id, provider: `${b.id}-cli`, install: "", login: b.command, url: "", desc: ["", ""] as [string, string] };
        const prov = provs.find((p) => p.config.id === info.provider);
        const ready = b.installed && b.loggedIn !== false;
        return (
          <div key={b.id} className="card p-4 space-y-3">
            <div className="flex items-center gap-3">
              <ProviderLogo name={info.name} id={b.id} size={36} />
              <div className="flex-1 min-w-0">
                <div className="font-semibold flex items-center gap-2">{info.name}{b.version && <span className="badge">v{b.version}</span>}</div>
                <div className="text-[12.5px] text-muted">{tx(info.desc[0], info.desc[1])}</div>
              </div>
              <div className="flex items-center gap-4 text-[12.5px]">
                <span className="flex items-center gap-1.5"><Dot color={b.installed ? "ok" : "faint"} />{b.installed ? tx("Kurulu", "Installed") : tx("Kurulu değil", "Not installed")}</span>
                <span className="flex items-center gap-1.5"><Dot color={b.loggedIn ? "ok" : b.loggedIn === false ? "warn" : "faint"} />{b.loggedIn ? tx("Giriş yapıldı", "Signed in") : b.loggedIn === false ? tx("Giriş gerekli", "Login needed") : "—"}</span>
                {prov && <Toggle checked={prov.enabled} disabled={!ready} onChange={async (v) => { await api.setProviderEnabled(prov.config.id, v); await reloadProv(); }} />}
              </div>
            </div>
            {!ready && (
              <div className="space-y-2 rounded-lg bg-bg/50 border border-line p-3">
                {!b.installed && <><div className="label flex items-center gap-1.5"><Download size={12} />{tx("1. Kur", "1. Install")}</div><CodeBlock code={info.install} /></>}
                <div className="label flex items-center gap-1.5"><Terminal size={12} />{b.installed ? tx("Giriş yap", "Sign in") : tx("2. Giriş yap", "2. Sign in")}</div>
                <CodeBlock code={info.login} />
                {info.url && <button className="btn-ghost !h-7" onClick={() => openExternal(info.url)}>{tx("Kurulum rehberi", "Setup guide")} <ExternalLink size={12} /></button>}
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}

const SUGGEST = ["qwen3:8b", "qwen3:14b", "llama3.2:3b", "llama3.3:70b", "gemma3:12b", "deepseek-r1:8b", "phi4:14b", "mistral:7b", "qwen2.5-coder:7b"];

export function LocalModels() {
  const tx = useTx();
  const [rts, reload, , loading] = useAsync(() => api.detectLocalRuntimes(), [] as LocalRuntime[]);
  const [model, setModel] = useState("");
  const [prog, setProg] = useState<{ model: string; status: string; progress: number; done: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  useStatusTopic("pull", (p) => {
    setProg({ model: p.model, status: p.status, progress: p.progress ?? 0, done: !!p.done });
    if (p.done) reload();
  });
  const pull = async (name: string) => { if (!name.trim()) return; setProg({ model: name, status: "starting", progress: 0, done: false }); await api.pullLocalModel("ollama", name.trim()); setModel(""); };
  const rescan = async () => { setBusy(true); await reload(); setBusy(false); };
  return (
    <div className="space-y-4 max-w-3xl">
      <div className="flex items-start justify-between gap-4">
        <p className="text-[13px] text-muted">{tx("Bilgisayarınızda çalışan yerel çalışma zamanları otomatik algılanır. Verileriniz makinenizden çıkmaz.", "Local runtimes on your machine are detected automatically. Your data never leaves the machine.")}</p>
        <button className="btn-secondary shrink-0" onClick={rescan} disabled={busy}><RefreshCw size={14} className={busy ? "animate-spin" : ""} />{tx("Yeniden tara", "Rescan")}</button>
      </div>
      {loading && <div className="text-muted text-[13px]"><Loader2 size={14} className="inline animate-spin mr-1" />{tx("Taranıyor…", "Scanning…")}</div>}
      {rts.map((r) => (
        <div key={r.id} className="card p-4 space-y-3">
          <div className="flex items-center gap-3">
            <ProviderLogo name={r.name} id={r.id} size={34} />
            <div className="flex-1 min-w-0"><div className="font-semibold">{r.name}</div><div className="text-[12px] text-faint font-mono">{r.baseUrl}</div></div>
            <span className="flex items-center gap-1.5 text-[12.5px]"><Dot color={r.running ? "ok" : r.installed ? "warn" : "faint"} pulse={r.running} />{r.running ? tx("Çalışıyor", "Running") : r.installed ? tx("Kurulu, kapalı", "Installed, stopped") : tx("Kurulu değil", "Not installed")}</span>
            {!r.installed && <button className="btn-secondary !h-7" onClick={() => openExternal(r.installUrl)}>{tx("Kur", "Install")} <ExternalLink size={12} /></button>}
          </div>
          {r.models.length > 0 && <div className="flex flex-wrap gap-1.5">{r.models.map((m) => <span key={m} className="badge !h-6 font-mono">{m}</span>)}</div>}
          {r.id === "ollama" && r.running && (
            <div className="space-y-2 pt-1 border-t border-line">
              <div className="label pt-2">{tx("Model indir (pull)", "Pull a model")}</div>
              <div className="flex gap-2"><input className="input font-mono" placeholder="qwen3:8b" value={model} onChange={(e) => setModel(e.target.value)} onKeyDown={(e) => e.key === "Enter" && pull(model)} /><button className="btn-primary" disabled={!model.trim() || (!!prog && !prog.done)} onClick={() => pull(model)}><Download size={14} />{tx("İndir", "Pull")}</button></div>
              <div className="flex flex-wrap gap-1.5">{SUGGEST.filter((s) => !r.models.includes(s)).map((s) => <button key={s} className="badge !h-6 hover:bg-elev-2 hover:text-fg cursor-pointer font-mono" onClick={() => setModel(s)}>{s}</button>)}</div>
              {prog && (
                <div className="space-y-1">
                  <div className="flex justify-between text-[12px] text-muted"><span className="font-mono">{prog.model} · {prog.done ? tx("tamamlandı", "done") : prog.status}</span><span>{Math.round(prog.progress * 100)}%</span></div>
                  <div className="h-1.5 rounded bg-elev-2 overflow-hidden"><div className="h-full bg-accent transition-all" style={{ width: `${prog.progress * 100}%` }} /></div>
                </div>
              )}
            </div>
          )}
        </div>
      ))}
    </div>
  );
}
