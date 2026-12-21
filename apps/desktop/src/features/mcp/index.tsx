import { useMemo, useState } from "react";
import clsx from "clsx";
import { ChevronDown, ChevronRight, ExternalLink, Pencil, Plug, Plus, RefreshCw, Server, Sparkles, Store, Trash2, Upload } from "lucide-react";
import { api } from "@/lib/api";
import type { McpCatalogEntry, McpServerConfig, McpServerState, McpServerStatus, McpTransport, GatewayConfig } from "@/lib/types";
import { useTx } from "../hubs-shared/i18n";
import { Chip, CodeBlock, Dot, EmptyState, Field, Modal, Notice, PageHeader, SearchInput, Select, Tabs, Toggle } from "../hubs-shared/ui";
import { openExternal, useAsync, useStatusTopic } from "../hubs-shared/util";

export default function McpPage() {
  const tx = useTx();
  const [tab, setTab] = useState<"installed" | "market" | "import">("installed");
  const [servers, reload, setServers] = useAsync(() => api.listMcpServers(), [] as McpServerStatus[]);
  useStatusTopic("mcp", (p: McpServerStatus) => {
    if (!p?.config) return;
    setServers(servers.some((s) => s.config.name === p.config.name) ? servers.map((s) => (s.config.name === p.config.name ? p : s)) : [...servers, p]);
  });
  return (
    <div className="page">
      <PageHeader title="MCP" subtitle={tx("Model Context Protocol sunucuları: modellerinize araç, kaynak ve istem ekleyin.", "Model Context Protocol servers: give your models tools, resources and prompts.")} />
      <Tabs className="mb-5" value={tab} onChange={setTab} tabs={[
        { id: "installed", label: tx("Kurulu", "Installed"), icon: <Server size={14} />, count: servers.length },
        { id: "market", label: tx("Pazar yeri", "Marketplace"), icon: <Store size={14} /> },
        { id: "import", label: tx("İçe aktar", "Import"), icon: <Upload size={14} /> },
      ]} />
      {tab === "installed" && <Installed servers={servers} reload={reload} goMarket={() => setTab("market")} />}
      {tab === "market" && <Market installed={servers} onInstalled={async () => { await reload(); setTab("installed"); }} />}
      {tab === "import" && <Import onDone={async () => { await reload(); setTab("installed"); }} />}
    </div>
  );
}

const stateColor: Record<McpServerState, "ok" | "warn" | "err" | "faint"> = { running: "ok", starting: "warn", error: "err", disabled: "faint", stopped: "faint" };

// ------------------------------------------------------------------ installed
function Installed({ servers, reload, goMarket }: { servers: McpServerStatus[]; reload: () => Promise<void>; goMarket: () => void }) {
  const tx = useTx();
  const [edit, setEdit] = useState<McpServerConfig | null>(null);
  const [gw] = useAsync(() => api.getGatewayConfig(), null as GatewayConfig | null);
  const blank: McpServerConfig = { name: "", transport: { type: "stdio", command: "", args: [], env: {} }, enabled: true, autoApprove: [], timeoutSecs: 60 };
  return (
    <div className="space-y-4">
      <div className="flex justify-end"><button className="btn-primary" onClick={() => setEdit(blank)}><Plus size={14} />{tx("Sunucu ekle", "Add server")}</button></div>
      {servers.length === 0 ? (
        <EmptyState icon={<Plug size={18} />} title={tx("Kurulu MCP sunucusu yok", "No MCP servers installed")} hint={tx("Pazar yerinden tek tıkla kurun veya JSON içe aktarın.", "Install from the marketplace in one click or import JSON.")} action={<button className="btn-primary" onClick={goMarket}>{tx("Pazar yerine git", "Browse marketplace")}</button>} />
      ) : (
        <div className="grid gap-3 grid-cols-[repeat(auto-fill,minmax(420px,1fr))]">{servers.map((s) => <ServerCard key={s.config.name} s={s} reload={reload} onEdit={() => setEdit(s.config)} />)}</div>
      )}
      <PolymindAsServer gw={gw} />
      {edit && <ServerEditor cfg={edit} isNew={!edit.name || !servers.some((s) => s.config.name === edit.name)} onClose={() => setEdit(null)} onSaved={async () => { setEdit(null); await reload(); }} />}
    </div>
  );
}

function ServerCard({ s, reload, onEdit }: { s: McpServerStatus; reload: () => Promise<void>; onEdit: () => void }) {
  const tx = useTx();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const c = s.config;
  const target = c.transport.type === "stdio" ? `${c.transport.command} ${c.transport.args.join(" ")}` : c.transport.url;
  const stateLabel: Record<McpServerState, string> = { running: tx("Çalışıyor", "Running"), starting: tx("Başlıyor…", "Starting…"), error: tx("Hata", "Error"), disabled: tx("Devre dışı", "Disabled"), stopped: tx("Durdu", "Stopped") };
  const toggleApprove = async (tool: string) => {
    const next = c.autoApprove.includes(tool) ? c.autoApprove.filter((t) => t !== tool) : [...c.autoApprove, tool];
    await api.saveMcpServer({ ...c, autoApprove: next }); await reload();
  };
  return (
    <div className="card p-4 space-y-2.5">
      <div className="flex items-center gap-2.5">
        <Dot color={stateColor[s.state]} pulse={s.state === "starting"} />
        <div className="min-w-0 flex-1"><div className="font-semibold truncate">{c.name}</div><div className="text-[11.5px] text-faint font-mono truncate">{target}</div></div>
        <span className="badge">{c.transport.type}</span>
        <Toggle checked={c.enabled} onChange={async (v) => { await api.setMcpServerEnabled(c.name, v); await reload(); }} />
      </div>
      <div className="flex items-center gap-2 text-[12px] text-muted">
        <span>{stateLabel[s.state]}</span><span>·</span>
        <button className="hover:text-fg flex items-center gap-1" onClick={() => setOpen(!open)} disabled={!s.tools.length}>{open ? <ChevronDown size={12} /> : <ChevronRight size={12} />}{s.tools.length} {tx("araç", "tools")}</button>
        {s.resources > 0 && <><span>·</span><span>{s.resources} {tx("kaynak", "resources")}</span></>}
        {s.prompts > 0 && <><span>·</span><span>{s.prompts} {tx("istem", "prompts")}</span></>}
        <div className="flex-1" />
        <button className="btn-icon !size-7" title={tx("Yeniden başlat", "Restart")} disabled={busy || !c.enabled} onClick={async () => { setBusy(true); try { await api.restartMcpServer(c.name); await reload(); } finally { setBusy(false); } }}><RefreshCw size={13} className={clsx((busy || s.state === "starting") && "animate-spin")} /></button>
        <button className="btn-icon !size-7" title={tx("Düzenle", "Edit")} onClick={onEdit}><Pencil size={13} /></button>
        <button className="btn-icon !size-7 hover:!text-err" title={tx("Sil", "Delete")} onClick={async () => { if (confirm(tx(`${c.name} silinsin mi?`, `Delete ${c.name}?`))) { await api.deleteMcpServer(c.name); await reload(); } }}><Trash2 size={13} /></button>
      </div>
      {s.state === "error" && (
        <div className="rounded-lg border border-err/40 bg-err/10 p-2.5 space-y-1">
          <div className="text-[12.5px] text-err font-medium">{s.error}</div>
          {s.stderrTail.length > 0 && <pre className="text-[11px] font-mono text-muted whitespace-pre-wrap">{s.stderrTail.slice(-4).join("\n")}</pre>}
        </div>
      )}
      {open && (
        <div className="border-t border-line pt-2 space-y-1">
          <div className="flex justify-between text-[11px] text-faint uppercase tracking-wider font-semibold"><span>{tx("Araç", "Tool")}</span><span>{tx("Otomatik onay", "Auto-approve")}</span></div>
          {s.tools.map((t) => (
            <div key={t.name} className="flex items-center gap-3 py-1">
              <div className="min-w-0 flex-1"><div className="font-mono text-[12.5px]">{t.name}</div><div className="text-[12px] text-muted truncate">{t.description}</div></div>
              <Toggle size="sm" checked={c.autoApprove.includes(t.name)} onChange={() => toggleApprove(t.name)} />
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

function ServerEditor({ cfg, isNew, onClose, onSaved }: { cfg: McpServerConfig; isNew: boolean; onClose: () => void; onSaved: () => Promise<void> }) {
  const tx = useTx();
  const [name, setName] = useState(cfg.name);
  const [type, setType] = useState<McpTransport["type"]>(cfg.transport.type);
  const t = cfg.transport;
  const [command, setCommand] = useState(t.type === "stdio" ? t.command : "");
  const [args, setArgs] = useState(t.type === "stdio" ? t.args.join(" ") : "");
  const [env, setEnv] = useState(t.type === "stdio" ? Object.entries(t.env).map(([k, v]) => `${k}=${v}`).join("\n") : "");
  const [url, setUrl] = useState(t.type !== "stdio" ? t.url : "");
  const [headers, setHeaders] = useState(t.type !== "stdio" ? Object.entries(t.headers).map(([k, v]) => `${k}: ${v}`).join("\n") : "");
  const [timeout, setTimeoutS] = useState(String(cfg.timeoutSecs ?? 60));
  const [err, setErr] = useState<string | null>(null);
  const parseKv = (s: string, sep: string) => Object.fromEntries(s.split("\n").map((l) => { const i = l.indexOf(sep); return i > 0 ? [l.slice(0, i).trim(), l.slice(i + 1).trim()] : null; }).filter(Boolean) as [string, string][]);
  const valid = name.trim() && (type === "stdio" ? command.trim() : /^https?:\/\//.test(url.trim()));
  const save = async () => {
    setErr(null);
    const transport: McpTransport = type === "stdio"
      ? { type, command: command.trim(), args: args.match(/"[^"]*"|\S+/g)?.map((a) => a.replace(/^"|"$/g, "")) ?? [], env: parseKv(env, "=") }
      : { type, url: url.trim(), headers: parseKv(headers, ":") };
    try { await api.saveMcpServer({ ...cfg, name: name.trim(), transport, timeoutSecs: Number(timeout) || null }); await onSaved(); } catch (e: any) { setErr(String(e?.message ?? e)); }
  };
  return (
    <Modal open title={isNew ? tx("MCP sunucusu ekle", "Add MCP server") : tx("MCP sunucusunu düzenle", "Edit MCP server")} onClose={onClose}
      footer={<><button className="btn-ghost" onClick={onClose}>{tx("İptal", "Cancel")}</button><button className="btn-primary" disabled={!valid} onClick={save}>{tx("Kaydet", "Save")}</button></>}>
      <div className="grid grid-cols-2 gap-3">
        <Field label={tx("Ad", "Name")}><input className="input" value={name} disabled={!isNew} onChange={(e) => setName(e.target.value)} /></Field>
        <Field label={tx("Aktarım", "Transport")}><Select value={type} onChange={(v) => setType(v as McpTransport["type"])} options={[{ value: "stdio", label: "stdio (local process)" }, { value: "streamable_http", label: "Streamable HTTP" }, { value: "sse", label: "SSE" }]} /></Field>
      </div>
      {type === "stdio" ? (<>
        <Field label={tx("Komut", "Command")}><input className="input font-mono" value={command} onChange={(e) => setCommand(e.target.value)} placeholder="npx" /></Field>
        <Field label={tx("Argümanlar", "Arguments")}><input className="input font-mono" value={args} onChange={(e) => setArgs(e.target.value)} placeholder="-y @modelcontextprotocol/server-memory" /></Field>
        <Field label={tx("Ortam değişkenleri (KEY=value, satır başına)", "Environment (KEY=value per line)")}><textarea className="textarea font-mono" rows={3} value={env} onChange={(e) => setEnv(e.target.value)} /></Field>
      </>) : (<>
        <Field label="URL"><input className="input font-mono" value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://host/mcp" /></Field>
        <Field label={tx("Başlıklar (Ad: değer)", "Headers (Name: value)")}><textarea className="textarea font-mono" rows={3} value={headers} onChange={(e) => setHeaders(e.target.value)} placeholder="Authorization: Bearer …" /></Field>
      </>)}
      <Field label={tx("Zaman aşımı (sn)", "Timeout (s)")}><input className="input !w-28" type="number" min="1" value={timeout} onChange={(e) => setTimeoutS(e.target.value)} /></Field>
      {err && <Notice kind="err">{err}</Notice>}
    </Modal>
  );
}

function PolymindAsServer({ gw }: { gw: GatewayConfig | null }) {
  const tx = useTx();
  const port = gw?.port ?? 11500;
  const url = `http://${gw?.host ?? "127.0.0.1"}:${port}/mcp`;
  const claude = `claude mcp add --transport http polymind ${url}`;
  const json = JSON.stringify({ mcpServers: { polymind: { url } } }, null, 2);
  return (
    <div className="card p-5 space-y-3 border-accent/30">
      <div className="flex items-center gap-2"><Sparkles size={16} className="text-accent" /><h3 className="font-semibold">{tx("Polymind'ı MCP sunucusu olarak kullan", "Use Polymind as an MCP server")}</h3></div>
      <p className="text-[13px] text-muted">{tx("Claude Code, Cursor veya Codex içinden Polymind'ın ücretsiz model havuzuna ve araçlarına (ask_model, list_models, council, generate_image) erişin.", "Reach Polymind's free model pool and tools (ask_model, list_models, council, generate_image) from Claude Code, Cursor or Codex.")}</p>
      {gw && !gw.mcpServer && <Notice kind="warn">{tx("Gateway'de MCP sunucusu kapalı. Otomasyonlar › Gateway sekmesinden açın.", "MCP server is off in the gateway. Enable it in Automations › Gateway.")}</Notice>}
      <div className="grid md:grid-cols-2 gap-3">
        <div><div className="label mb-1.5">Claude Code</div><CodeBlock code={claude} /></div>
        <div><div className="label mb-1.5">Cursor / Cline / Claude Desktop</div><CodeBlock code={json} /></div>
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ marketplace
function Market({ installed, onInstalled }: { installed: McpServerStatus[]; onInstalled: () => Promise<void> }) {
  const tx = useTx();
  const [catalog] = useAsync(() => api.mcpCatalog(), [] as McpCatalogEntry[]);
  const [q, setQ] = useState("");
  const [cat, setCat] = useState("all");
  const [alt, setAlt] = useState(false);
  const [target, setTarget] = useState<McpCatalogEntry | null>(null);
  const cats = useMemo(() => ["all", ...new Set(catalog.map((c) => c.category))], [catalog]);
  const list = catalog.filter((c) => (cat === "all" || c.category === cat) && (!alt || c.replaces) && `${c.name} ${c.description} ${c.tags.join(" ")} ${c.replaces ?? ""}`.toLowerCase().includes(q.toLowerCase()));
  const isInstalled = (id: string) => installed.some((s) => s.config.catalogId === id);
  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-2">
        <SearchInput className="w-72" value={q} onChange={setQ} placeholder={tx("Sunucu ara…", "Search servers…")} />
        <div className="flex flex-wrap gap-1.5 flex-1">
          {cats.map((c) => <Chip key={c} active={cat === c} onClick={() => setCat(c)}>{c === "all" ? tx("Hepsi", "All") : c}</Chip>)}
        </div>
        <Chip active={alt} onClick={() => setAlt(!alt)}><Sparkles size={12} />{tx("Ücretli araçlara ücretsiz alternatif", "Free alternatives")}</Chip>
      </div>
      <div className="grid gap-3 grid-cols-[repeat(auto-fill,minmax(320px,1fr))]">
        {list.map((e) => (
          <div key={e.id} className={clsx("card p-4 flex flex-col gap-2", e.replaces && "border-accent/40")}>
            <div className="flex items-start gap-2"><div className="font-semibold flex-1">{e.name}</div>{e.free && <span className="badge-free">{tx("Ücretsiz", "Free")}</span>}</div>
            {e.replaces && <div className="text-[12px] text-accent flex items-center gap-1"><Sparkles size={12} />{tx("Ücretsiz alternatif:", "Free alternative to")} <b>{e.replaces}</b></div>}
            <div className="text-[12.5px] text-muted flex-1">{e.description}</div>
            <div className="flex flex-wrap gap-1">
              <span className="badge">{e.category}</span>
              {e.requires.map((r) => <span key={r} className="badge-warn">{r}</span>)}
              {e.requiresKey && <span className="badge-warn">{tx("anahtar gerekir", "needs key")}</span>}
              {e.license && <span className="badge">{e.license}</span>}
            </div>
            <div className="flex items-center gap-2 pt-1">
              {isInstalled(e.id) ? <span className="badge-free h-7 px-2.5">{tx("Kurulu", "Installed")}</span> : <button className="btn-primary !h-7" onClick={() => setTarget(e)}><Plus size={13} />{tx("Kur", "Install")}</button>}
              {e.homepage && <button className="btn-ghost !h-7" onClick={() => openExternal(e.homepage!)}>{tx("Ana sayfa", "Homepage")} <ExternalLink size={12} /></button>}
            </div>
          </div>
        ))}
      </div>
      {list.length === 0 && <EmptyState title={tx("Sonuç yok", "No results")} />}
      {target && <InstallModal entry={target} onClose={() => setTarget(null)} onDone={onInstalled} />}
    </div>
  );
}

function InstallModal({ entry, onClose, onDone }: { entry: McpCatalogEntry; onClose: () => void; onDone: () => Promise<void> }) {
  const tx = useTx();
  const [vals, setVals] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const keys = Object.keys(entry.params);
  const install = async () => { setBusy(true); setErr(null); try { await api.installMcpFromCatalog(entry.id, vals); await onDone(); } catch (e: any) { setErr(String(e?.message ?? e)); setBusy(false); } };
  return (
    <Modal open title={`${tx("Kur", "Install")}: ${entry.name}`} onClose={onClose}
      footer={<><button className="btn-ghost" onClick={onClose}>{tx("İptal", "Cancel")}</button><button className="btn-primary" disabled={busy || keys.some((k) => !vals[k]?.trim())} onClick={install}>{busy ? tx("Kuruluyor…", "Installing…") : tx("Kur", "Install")}</button></>}>
      <p className="text-[13px] text-muted">{entry.description}</p>
      {entry.requires.length > 0 && <Notice kind="warn">{tx("Gereksinimler:", "Requires:")} {entry.requires.join(", ")}</Notice>}
      {keys.map((k) => <Field key={k} label={k} hint={entry.params[k]}><input className="input font-mono" type={/token|key|secret/i.test(k) ? "password" : "text"} value={vals[k] ?? ""} onChange={(e) => setVals({ ...vals, [k]: e.target.value })} /></Field>)}
      {keys.length === 0 && <div className="text-[13px] text-muted">{tx("Ek ayar gerekmiyor.", "No extra settings needed.")}</div>}
      <CodeBlock code={entry.transport.type === "stdio" ? `${entry.transport.command} ${entry.transport.args.join(" ")}` : entry.transport.url} />
      {err && <Notice kind="err">{err}</Notice>}
    </Modal>
  );
}

// ------------------------------------------------------------------ import
function Import({ onDone }: { onDone: () => Promise<void> }) {
  const tx = useTx();
  const [json, setJson] = useState("");
  const [msg, setMsg] = useState<{ kind: "ok" | "err"; text: string } | null>(null);
  const sample = `{\n  "mcpServers": {\n    "memory": { "command": "npx", "args": ["-y", "@modelcontextprotocol/server-memory"] }\n  }\n}`;
  const go = async () => {
    setMsg(null);
    try { const r = await api.importMcpJson(json); setMsg({ kind: "ok", text: tx(`${r.length} sunucu içe aktarıldı.`, `${r.length} server(s) imported.`) }); setTimeout(onDone, 700); } catch (e: any) { setMsg({ kind: "err", text: String(e?.message ?? e) }); }
  };
  return (
    <div className="max-w-2xl space-y-3">
      <p className="text-[13px] text-muted">{tx("Claude Desktop, Cursor veya Cline yapılandırmanızdaki “mcpServers” JSON'unu yapıştırın.", "Paste the “mcpServers” JSON from your Claude Desktop, Cursor or Cline config.")}</p>
      <textarea className="textarea font-mono !text-[12px]" rows={12} value={json} onChange={(e) => setJson(e.target.value)} placeholder={sample} />
      {msg && <Notice kind={msg.kind}>{msg.text}</Notice>}
      <div className="flex gap-2"><button className="btn-primary" disabled={!json.trim()} onClick={go}><Upload size={14} />{tx("İçe aktar", "Import")}</button><button className="btn-ghost" onClick={() => setJson(sample)}>{tx("Örnek", "Sample")}</button></div>
    </div>
  );
}
