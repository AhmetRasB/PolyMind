import { useEffect, useMemo, useState } from "react";
import { Bot, Check, Circle, FileDiff, ListChecks, ScrollText, X, CircleDot } from "lucide-react";
import { api } from "@/lib/api";
import { useData } from "@/lib/store/data";
import { useUI, type RightTab } from "@/lib/store/ui";
import { useT } from "@/lib/i18n";
import { DiffView } from "@/components/DiffView";
import { Spinner } from "@/components/Spinner";
import { cn, sessionTitle, shortModel, timeAgo } from "@/lib/utils";
import { toolIcon, summarizeTool } from "./ToolCard";
import type { CheckpointDiff } from "@/lib/types";

const TABS: { id: RightTab; icon: typeof FileDiff; key: string }[] = [
  { id: "files", icon: FileDiff, key: "panel.files" },
  { id: "todos", icon: ListChecks, key: "panel.todos" },
  { id: "agents", icon: Bot, key: "panel.agents" },
  { id: "tools", icon: ScrollText, key: "panel.tools" },
];

export function RightPanel({ sessionId }: { sessionId: string | null }) {
  const t = useT();
  const tab = useUI((s) => s.rightTab);
  return (
    <div className="h-full flex flex-col bg-panel border-l border-line">
      <div className="h-12 shrink-0 flex items-center gap-0.5 px-2 border-b border-line">
        {TABS.map((x) => (
          <button key={x.id} title={t(x.key)} onClick={() => useUI.getState().setRightTab(x.id)}
            className={cn("h-8 px-2.5 rounded-lg flex items-center gap-1.5 text-[12.5px] transition-colors", tab === x.id ? "bg-elev-2 text-fg" : "text-muted hover:text-fg")}>
            <x.icon size={14} />{tab === x.id && t(x.key)}
          </button>
        ))}
        <div className="flex-1" />
        <button className="btn-icon !size-7" onClick={() => useUI.getState().toggleRight(false)}><X size={14} /></button>
      </div>
      <div className="flex-1 min-h-0 overflow-y-auto">
        {!sessionId ? null : tab === "files" ? <FilesTab sessionId={sessionId} /> : tab === "todos" ? <TodosTab sessionId={sessionId} /> : tab === "agents" ? <AgentsTab sessionId={sessionId} /> : <ToolsTab sessionId={sessionId} />}
      </div>
    </div>
  );
}

function FilesTab({ sessionId }: { sessionId: string }) {
  const t = useT();
  const cps = useData((s) => s.checkpoints[sessionId]) ?? [];
  const focus = useUI((s) => s.diffCheckpointId);
  const cpId = focus && cps.some((c) => c.id === focus) ? focus : cps[cps.length - 1]?.id;
  const [diff, setDiff] = useState<CheckpointDiff | null>(null);
  const [loading, setLoading] = useState(false);
  const [open, setOpen] = useState<Record<string, boolean>>({});
  useEffect(() => {
    if (!cpId) { setDiff(null); return; }
    let dead = false; setLoading(true);
    api.diffCheckpoint(cpId).then((d) => { if (!dead) { setDiff(d); setOpen(Object.fromEntries((d?.files ?? []).slice(0, 2).map((f) => [f.path, true]))); } }).finally(() => !dead && setLoading(false));
    return () => { dead = true; };
  }, [cpId]);
  if (!cps.length) return <Empty text={t("panel.noChanges")} />;
  return (
    <div className="p-3 space-y-2">
      <select className="input !h-8" value={cpId} onChange={(e) => useUI.getState().openDiff(e.target.value)}>
        {cps.map((c, i) => <option key={c.id} value={c.id}>{c.label ?? `${t("panel.pickCheckpoint")} ${i + 1}`} · {t("chat.filesChanged", { n: c.filesChanged })}</option>)}
      </select>
      {loading && <div className="flex items-center gap-2 text-muted text-[12px] py-3"><Spinner />{t("panel.loadingDiff")}</div>}
      {diff?.files.map((f) => (
        <div key={f.path} className="card overflow-hidden">
          <button className="w-full flex items-center gap-2 px-2.5 h-8 text-left hover:bg-elev-2/60" onClick={() => setOpen((o) => ({ ...o, [f.path]: !o[f.path] }))}>
            <span className={cn("text-[11px] font-semibold uppercase w-4", f.status === "added" ? "text-ok" : f.status === "deleted" ? "text-err" : "text-warn")}>{f.status[0]}</span>
            <span className="font-mono text-[12px] truncate">{f.path}</span>
          </button>
          {open[f.path] && <div className="border-t border-line"><DiffView diff={f.diff} maxHeight={360} /></div>}
        </div>
      ))}
    </div>
  );
}

function TodosTab({ sessionId }: { sessionId: string }) {
  const t = useT();
  const todos = useData((s) => s.todos[sessionId]) ?? [];
  if (!todos.length) return <Empty text={t("panel.noTodos")} />;
  const done = todos.filter((x) => x.status === "done").length;
  return (
    <div className="p-3 space-y-1">
      <div className="text-[12px] text-muted mb-2">{done}/{todos.length}</div>
      <div className="h-1 rounded bg-elev-2 mb-3 overflow-hidden"><div className="h-full bg-ok transition-all" style={{ width: `${(done / todos.length) * 100}%` }} /></div>
      {todos.map((x) => (
        <div key={x.id} className="flex items-start gap-2 py-1 text-[13px]">
          {x.status === "done" ? <Check size={15} className="text-ok mt-0.5 shrink-0" /> : x.status === "in_progress" ? <CircleDot size={15} className="text-accent mt-0.5 shrink-0 animate-pulse" /> : <Circle size={15} className="text-faint mt-0.5 shrink-0" />}
          <span className={cn(x.status === "done" && "text-faint line-through")}>{x.text}</span>
        </div>
      ))}
    </div>
  );
}

function AgentsTab({ sessionId }: { sessionId: string }) {
  const t = useT();
  const sessions = useData((s) => s.sessions);
  const runs = useData((s) => s.runs);
  const spawns = useData((s) => s.spawns);
  const kids = useMemo(() => Object.values(sessions).filter((x) => x.parentId === sessionId && x.kind !== "chat").sort((a, b) => b.createdAt - a.createdAt), [sessions, sessionId]);
  const busy = new Set(Object.values(runs).map((r) => r.sessionId));
  if (!kids.length) return <Empty text={t("panel.noAgents")} />;
  return (
    <div className="p-3 space-y-2">
      {kids.map((k) => {
        const sp = spawns[k.id];
        const run = Object.values(runs).find((r) => r.sessionId === k.id);
        return (
          <button key={k.id} onClick={() => useUI.getState().selectSession(k.id)} className="card w-full text-left p-3 hover:border-accent/50 transition-colors">
            <div className="flex items-center gap-2">
              {busy.has(k.id) ? <Spinner /> : <Check size={14} className="text-ok" />}
              <span className="font-medium text-[13px] truncate">{sp?.agent ?? sessionTitle(k)}</span>
              <span className="badge ml-auto">{shortModel(sp?.model ?? run?.model ?? (k.target.type === "model" ? k.target.model : "auto"))}</span>
            </div>
            {(sp?.task || k.title) && <div className="text-[12px] text-muted mt-1 line-clamp-2">{sp?.task ?? k.title}</div>}
            <div className="text-[11px] text-faint mt-1">{timeAgo(k.createdAt)}</div>
          </button>
        );
      })}
    </div>
  );
}

function ToolsTab({ sessionId }: { sessionId: string }) {
  const t = useT();
  const messages = useData((s) => s.messages[sessionId]) ?? [];
  const tools = useData((s) => s.tools);
  const calls = useMemo(() => messages.flatMap((m) => m.parts.filter((p) => p.type === "tool_call").map((p: any) => ({ ...p, at: m.createdAt }))).reverse(), [messages]);
  if (!calls.length) return <Empty text={t("panel.noTools")} />;
  return (
    <div className="p-2">
      {calls.map((c) => {
        const live = tools[c.id]; const Icon = toolIcon(c.name);
        return (
          <div key={c.id} className="flex items-center gap-2 px-2 h-8 rounded-lg hover:bg-elev-2/60 text-[12.5px]">
            <Icon size={13} className="text-accent shrink-0" />
            <span className="font-medium shrink-0">{c.name}</span>
            <span className="truncate text-muted font-mono text-[11.5px] flex-1">{live?.summary || summarizeTool(c.name, c.arguments)}</span>
            {live?.status === "running" ? <Spinner size={12} /> : live?.status === "error" ? <X size={13} className="text-err" /> : <Check size={13} className="text-ok" />}
          </div>
        );
      })}
    </div>
  );
}

const Empty = ({ text }: { text: string }) => <div className="p-8 text-center text-[13px] text-faint">{text}</div>;
