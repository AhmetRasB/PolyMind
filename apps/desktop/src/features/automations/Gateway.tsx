import { useEffect, useState } from "react";
import { Dices, Plus, Trash2 } from "lucide-react";
import { api } from "@/lib/api";
import type { GatewayConfig, GatewayStatus } from "@/lib/types";
import { useTx } from "../hubs-shared/i18n";
import { CodeBlock, CopyButton, Dot, Field, Notice, Toggle } from "../hubs-shared/ui";
import { useAsync } from "../hubs-shared/util";

const randKey = () => "pm-sk-" + Array.from(crypto.getRandomValues(new Uint8Array(12))).map((b) => b.toString(16).padStart(2, "0")).join("");

export default function Gateway() {
  const tx = useTx();
  const [cfg, , setCfg] = useAsync(() => api.getGatewayConfig(), null as GatewayConfig | null);
  const [st, , setSt] = useAsync(() => api.gatewayStatus(), null as GatewayStatus | null);
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  useEffect(() => { const t = setInterval(() => api.gatewayStatus().then(setSt), 4000); return () => clearInterval(t); }, [setSt]);
  if (!cfg) return null;
  const up = (p: Partial<GatewayConfig>) => { setCfg({ ...cfg, ...p }); setDirty(true); };
  const save = async () => { setSaving(true); try { setSt(await api.saveGatewayConfig(cfg)); setDirty(false); } finally { setSaving(false); } };
  const base = `http://${cfg.host}:${cfg.port}`;
  const key = cfg.apiKeys[0] ?? "<your-key>";
  return (
    <div className="space-y-5 max-w-3xl">
      <div className="card p-5 space-y-4">
        <div className="flex items-center gap-3">
          <div className="flex-1"><div className="font-semibold">{tx("Yerel API geçidi", "Local API gateway")}</div><div className="text-[12.5px] text-muted">{tx("OpenAI ve Anthropic uyumlu uç noktalar; Polymind'ın tüm ücretsiz havuzunu başka araçlara açar.", "OpenAI- and Anthropic-compatible endpoints exposing Polymind's whole free pool to other tools.")}</div></div>
          <Toggle checked={cfg.enabled} onChange={(v) => up({ enabled: v })} />
        </div>
        <div className="flex items-center gap-2 text-[13px] rounded-lg bg-bg/50 border border-line px-3 py-2">
          <Dot color={st?.running ? "ok" : "faint"} pulse={!!st?.running} />
          {st?.running ? <><span className="font-mono">{st.url}</span><CopyButton text={st.url ?? ""} /><span className="text-muted ml-auto">{st.requestsServed} {tx("istek sunuldu", "requests served")}</span></> : <span className="text-muted">{tx("Çalışmıyor", "Not running")}</span>}
          {st?.error && <span className="text-err ml-2">{st.error}</span>}
        </div>
        <div className="grid grid-cols-2 gap-3">
          <Field label="Host"><input className="input font-mono" value={cfg.host} onChange={(e) => up({ host: e.target.value })} /></Field>
          <Field label="Port"><input className="input font-mono" type="number" value={cfg.port} onChange={(e) => up({ port: Number(e.target.value) || 0 })} /></Field>
        </div>
        {cfg.host !== "127.0.0.1" && cfg.host !== "localhost" && <Notice kind="warn">{tx("Host yerel olmadığı için ağdaki herkes erişebilir. API anahtarı kullanın.", "A non-local host exposes the gateway to your network. Keep an API key set.")}</Notice>}
        <label className="flex items-center justify-between text-[13px]"><span><span className="font-medium">{tx("MCP sunucusu (/mcp)", "MCP server (/mcp)")}</span><span className="block text-[12px] text-muted">{tx("Claude Code / Cursor Polymind araçlarını kullanabilsin.", "Lets Claude Code / Cursor use Polymind tools.")}</span></span><Toggle checked={cfg.mcpServer} onChange={(v) => up({ mcpServer: v })} /></label>
        <div className="space-y-2">
          <div className="flex items-center justify-between"><div className="label">{tx("API anahtarları", "API keys")}</div><button className="btn-secondary !h-7" onClick={() => up({ apiKeys: [...cfg.apiKeys, randKey()] })}><Dices size={13} /><Plus size={11} />{tx("Oluştur", "Generate")}</button></div>
          {cfg.apiKeys.length === 0 && <div className="text-[12.5px] text-faint">{tx("Anahtar yok — yerel istekler kimlik doğrulaması olmadan kabul edilir.", "No keys — local requests are accepted without auth.")}</div>}
          {cfg.apiKeys.map((k, i) => (
            <div key={k} className="flex items-center gap-2 h-9 px-3 rounded-lg bg-bg/50 border border-line"><span className="font-mono text-[12.5px] flex-1 truncate">{k}</span><CopyButton text={k} /><button className="btn-icon !size-6 hover:!text-err" onClick={() => up({ apiKeys: cfg.apiKeys.filter((_, j) => j !== i) })}><Trash2 size={13} /></button></div>
          ))}
        </div>
        <div className="flex justify-end"><button className="btn-primary" disabled={!dirty || saving} onClick={save}>{tx("Kaydet & uygula", "Save & apply")}</button></div>
      </div>

      <div className="card p-5 space-y-4">
        <div className="font-semibold">{tx("Kullanım örnekleri", "Usage snippets")}</div>
        <Snip title="OpenAI SDK (Python)" code={`from openai import OpenAI\nclient = OpenAI(base_url="${base}/v1", api_key="${key}")\nr = client.chat.completions.create(model="auto:free", messages=[{"role": "user", "content": "Merhaba"}])\nprint(r.choices[0].message.content)`} />
        <Snip title="Claude Code" code={`export ANTHROPIC_BASE_URL=${base}\nexport ANTHROPIC_AUTH_TOKEN=${key}\nclaude`} />
        <Snip title="curl" code={`curl ${base}/v1/chat/completions \\\n  -H "Authorization: Bearer ${key}" \\\n  -H "Content-Type: application/json" \\\n  -d '{"model":"auto:free","messages":[{"role":"user","content":"Hello"}]}'`} />
      </div>
    </div>
  );
}

function Snip({ title, code }: { title: string; code: string }) {
  return <div><div className="label mb-1.5">{title}</div><CodeBlock code={code} /></div>;
}
