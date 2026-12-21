import { useState } from "react";
import { Copy, Plus, Trash2 } from "lucide-react";
import { api } from "@/lib/api";
import type { AgentProfile, McpServerStatus, ModelInfo, Preset } from "@/lib/types";
import { useTx } from "../hubs-shared/i18n";
import { Chip, EmptyState, Field, Modal } from "../hubs-shared/ui";
import { Select } from "../hubs-shared/ui";
import { targetLabel, targetToValue, useAsync, valueToTarget } from "../hubs-shared/util";

const TOOLS = ["read_file", "write_file", "edit_file", "list_files", "glob", "grep", "bash", "web_fetch", "web_search", "todo", "ask_model", "spawn_agent", "run_parallel", "council"];
const COLORS = ["#8b7bff", "#22d3ee", "#34d399", "#fbbf24", "#f472b6", "#60a5fa", "#fb923c"];

export function Agents() {
  const tx = useTx();
  const [agents, reload] = useAsync(() => api.listAgents(), [] as AgentProfile[]);
  const [models] = useAsync(() => api.listModels(), [] as ModelInfo[]);
  const [presets] = useAsync(() => api.listPresets(), [] as Preset[]);
  const [mcp] = useAsync(() => api.listMcpServers(), [] as McpServerStatus[]);
  const [edit, setEdit] = useState<AgentProfile | null>(null);
  const blank = (): AgentProfile => ({ id: "", handle: "", name: "", description: "", target: { type: "auto", tags: [] }, systemPrompt: "", tools: [], mcpServers: [], color: COLORS[0], icon: null, builtin: false });
  const dup = (a: AgentProfile): AgentProfile => ({ ...JSON.parse(JSON.stringify(a)), id: "", handle: `${a.handle}-copy`, name: `${a.name} (copy)`, builtin: false });
  return (
    <div className="space-y-4 max-w-3xl">
      <div className="flex items-start justify-between gap-4">
        <p className="text-[13px] text-muted">{tx("Ajan profilleri: @işleyici ile çağırılan, kendi modeli, istemi ve araçları olan uzmanlar.", "Agent profiles: specialists with their own model, prompt and tools, invoked with @handle.")}</p>
        <button className="btn-primary shrink-0" onClick={() => setEdit(blank())}><Plus size={14} />{tx("Yeni ajan", "New agent")}</button>
      </div>
      {agents.length === 0 && <EmptyState title={tx("Henüz ajan yok", "No agents yet")} />}
      <div className="grid gap-3 grid-cols-[repeat(auto-fill,minmax(320px,1fr))]">
        {agents.map((a) => (
          <div key={a.id} className="card p-4 space-y-2">
            <div className="flex items-center gap-2.5">
              <span className="size-8 rounded-lg grid place-items-center text-[13px] font-bold" style={{ background: `color-mix(in srgb, ${a.color ?? COLORS[0]} 20%, transparent)`, color: a.color ?? COLORS[0] }}>@</span>
              <div className="min-w-0 flex-1"><div className="font-semibold truncate">{a.name}</div><div className="text-[12px] text-accent font-mono">@{a.handle}</div></div>
              {a.builtin && <span className="badge">built-in</span>}
            </div>
            <div className="text-[12.5px] text-muted line-clamp-2 min-h-[2.4em]">{a.description}</div>
            <div className="text-[11.5px] text-faint font-mono truncate">{targetLabel(a.target)}</div>
            <div className="flex gap-2 pt-1">
              <button className="btn-secondary !h-7" onClick={() => setEdit(a.builtin ? dup(a) : JSON.parse(JSON.stringify(a)))}>{a.builtin ? <><Copy size={12} />{tx("Çoğalt & düzenle", "Duplicate & edit")}</> : tx("Düzenle", "Edit")}</button>
              {!a.builtin && <button className="btn-ghost !h-7 !text-err ml-auto" onClick={async () => { await api.deleteAgent(a.id); await reload(); }}><Trash2 size={13} /></button>}
            </div>
          </div>
        ))}
      </div>
      {edit && <AgentEditor agent={edit} models={models} presets={presets} mcp={mcp} onClose={() => setEdit(null)} onSaved={async () => { setEdit(null); await reload(); }} />}
    </div>
  );
}

function AgentEditor({ agent, models, presets, mcp, onClose, onSaved }: { agent: AgentProfile; models: ModelInfo[]; presets: Preset[]; mcp: McpServerStatus[]; onClose: () => void; onSaved: () => Promise<void> }) {
  const tx = useTx();
  const [a, setA] = useState(agent);
  const up = (p: Partial<AgentProfile>) => setA((x) => ({ ...x, ...p }));
  const tog = (arr: string[], v: string) => (arr.includes(v) ? arr.filter((x) => x !== v) : [...arr, v]);
  const handle = a.handle.replace(/^@/, "").replace(/[^a-zA-Z0-9_-]/g, "");
  const opts = [{ value: "auto", label: "Auto" }, { value: "auto:free", label: "Auto (free)" }, ...presets.map((p) => ({ value: `preset:${p.slug}`, label: `Preset · ${p.name}` })), ...models.map((m) => ({ value: `model:${m.provider}/${m.id}`, label: `${m.provider}/${m.id}` }))];
  return (
    <Modal open title={a.id ? tx("Ajanı düzenle", "Edit agent") : tx("Yeni ajan", "New agent")} onClose={onClose} width={640}
      footer={<><button className="btn-ghost" onClick={onClose}>{tx("İptal", "Cancel")}</button><button className="btn-primary" disabled={!a.name.trim() || !handle} onClick={async () => { await api.saveAgent({ ...a, handle, id: a.id || `agent_${handle}` }); await onSaved(); }}>{tx("Kaydet", "Save")}</button></>}>
      <div className="grid grid-cols-2 gap-3">
        <Field label={tx("Ad", "Name")}><input className="input" value={a.name} onChange={(e) => up({ name: e.target.value })} /></Field>
        <Field label={tx("İşleyici (handle)", "Handle")} hint={handle ? tx(`Sohbette: @${handle} bunu yap…`, `In chat: @${handle} do this…`) : undefined}>
          <div className="relative"><span className="absolute left-3 top-1/2 -translate-y-1/2 text-accent">@</span><input className="input pl-7 font-mono" value={a.handle} onChange={(e) => up({ handle: e.target.value })} /></div>
        </Field>
      </div>
      <Field label={tx("Açıklama", "Description")}><input className="input" value={a.description} onChange={(e) => up({ description: e.target.value })} /></Field>
      <Field label={tx("Hedef model", "Target model")}><Select value={targetToValue(a.target)} onChange={(v) => up({ target: valueToTarget(v) })} options={opts} /></Field>
      <Field label={tx("Sistem istemi", "System prompt")}><textarea className="textarea" rows={5} value={a.systemPrompt} onChange={(e) => up({ systemPrompt: e.target.value })} /></Field>
      <Field label={tx("İzinli araçlar (boş = hepsi)", "Tool allowlist (empty = all)")}><div className="flex flex-wrap gap-1.5">{TOOLS.map((t) => <Chip key={t} active={a.tools.includes(t)} onClick={() => up({ tools: tog(a.tools, t) })}>{t}</Chip>)}</div></Field>
      <Field label={tx("MCP sunucuları", "MCP servers")}>
        <div className="flex flex-wrap gap-1.5">{mcp.length === 0 ? <span className="text-[12px] text-faint">{tx("Kurulu MCP sunucusu yok", "No MCP servers installed")}</span> : mcp.map((s) => <Chip key={s.config.name} active={a.mcpServers.includes(s.config.name)} onClick={() => up({ mcpServers: tog(a.mcpServers, s.config.name) })}>{s.config.name}</Chip>)}</div>
      </Field>
      <Field label={tx("Renk", "Color")}><div className="flex gap-2">{COLORS.map((c) => <button key={c} onClick={() => up({ color: c })} className="size-6 rounded-full border-2" style={{ background: c, borderColor: a.color === c ? "white" : "transparent" }} />)}</div></Field>
    </Modal>
  );
}
