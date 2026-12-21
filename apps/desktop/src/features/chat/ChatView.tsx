import { useEffect, useRef, useState } from "react";
import { GitFork, Columns2, PanelRight, Users, Folder, Bot, Search, GitBranch } from "lucide-react";
import { useData, useIsRunning } from "@/lib/store/data";
import { useUI } from "@/lib/store/ui";
import { useSettings } from "@/lib/store/settings";
import { forkSession, newCompare, patchSession, setMode } from "@/lib/store/actions";
import { useT } from "@/lib/i18n";
import { Composer, prefillComposer } from "./Composer";
import { MessageList } from "./MessageList";
import { PermissionPrompt } from "./PermissionPrompt";
import { CompareView } from "@/features/compare";
import { Spinner } from "@/components/Spinner";
import { cn, fmtCost, fmtTokens, sessionTitle, basename } from "@/lib/utils";
import { ModelPicker } from "./ModelPicker";

function Header({ sessionId }: { sessionId: string }) {
  const t = useT();
  const s = useData((st) => st.sessions[sessionId]);
  const parent = useData((st) => (s?.parentId ? st.sessions[s.parentId] : null));
  const rightOpen = useUI((u) => u.rightOpen);
  const models = useSettings((st) => st.models);
  const [editing, setEditing] = useState(false);
  const [title, setTitle] = useState("");
  if (!s) return null;
  const commit = () => { setEditing(false); if (title.trim() && title !== s.title) patchSession(sessionId, { title: title.trim() }); };
  return (
    <div className="h-12 shrink-0 flex items-center gap-2 px-4 border-b border-line">
      {parent && <button className="flex items-center gap-1 text-[12px] text-muted hover:text-fg" onClick={() => useUI.getState().selectSession(parent.id)}><GitBranch size={12} />{sessionTitle(parent)} <span className="text-faint">/</span></button>}
      {editing ? (
        <input autoFocus className="input !h-8 max-w-sm" value={title} onChange={(e) => setTitle(e.target.value)} onBlur={commit} onKeyDown={(e) => { if (e.key === "Enter") commit(); if (e.key === "Escape") setEditing(false); }} />
      ) : (
        <button className="font-medium text-[14px] truncate max-w-[40%] hover:bg-elev-2 rounded-md px-1.5 py-0.5" onClick={() => { setTitle(s.title); setEditing(true); }}>{sessionTitle(s)}</button>
      )}
      {s.kind !== "chat" && <span className="badge-accent">{t("session.kind." + s.kind)}</span>}
      {s.kind !== "compare" && <ModelPicker target={s.target} onChange={(tg) => patchSession(sessionId, { target: tg })} up={false} />}
      <div className="flex-1" />
      {(s.totalTokens > 0 || s.costUsd > 0) && (
        <span className="text-[12px] text-faint hidden md:inline" title={`${t("chat.tokens")}: ${s.totalTokens}`}>{fmtTokens(s.totalTokens)} tok · {fmtCost(s.costUsd)}</span>
      )}
      <div className="inline-flex rounded-lg bg-panel border border-line p-0.5" title={s.mode === "plan" ? t("chat.mode.planHint") : t("chat.mode.actHint")}>
        {(["plan", "act"] as const).map((m) => (
          <button key={m} onClick={() => setMode(sessionId, m)} className={cn("h-6 px-2.5 rounded-md text-[12px] font-medium transition-colors", s.mode === m ? (m === "plan" ? "bg-accent-2/20 text-accent-2" : "bg-accent/20 text-accent") : "text-muted hover:text-fg")}>{t("chat.mode." + m)}</button>
        ))}
      </div>
      <button className="btn-icon" title={t("chat.fork")} onClick={() => forkSession(sessionId)}><GitFork size={16} /></button>
      <button className="btn-icon" title={t("chat.compare")} onClick={() => {
        const ms = s.target.type === "model" ? [s.target.model] : models.filter((m) => m.free).slice(0, 2).map((m) => `${m.provider}/${m.id}`);
        newCompare(ms.length ? ms : []);
      }}><Columns2 size={16} /></button>
      <button className="btn-icon" title={t("chat.team")} onClick={() => useUI.getState().setTeamOpen(true)}><Users size={16} /></button>
      <button className={cn("btn-icon", rightOpen && "!text-accent")} title={t("chat.rightPanel")} onClick={() => useUI.getState().toggleRight()}><PanelRight size={16} /></button>
    </div>
  );
}

function TeamStrip({ sessionId }: { sessionId: string }) {
  const t = useT();
  const sessions = useData((s) => s.sessions);
  const runs = useData((s) => s.runs);
  const kids = Object.values(sessions).filter((x) => x.parentId === sessionId && (x.kind === "sub_agent" || x.kind === "team"));
  if (!kids.length) return null;
  const busy = new Set(Object.values(runs).map((r) => r.sessionId));
  return (
    <div className="shrink-0 flex items-center gap-2 px-4 py-1.5 border-b border-line bg-panel/60 overflow-x-auto">
      <span className="section-title shrink-0">{t("team.progress")}</span>
      {kids.map((k) => (
        <button key={k.id} className="inline-flex items-center gap-1.5 h-6 px-2 rounded-md bg-elev border border-line text-[12px] hover:bg-elev-2 shrink-0" onClick={() => useUI.getState().selectSession(k.id)}>
          {busy.has(k.id) ? <Spinner size={11} /> : <Bot size={12} className="text-ok" />}{sessionTitle(k)}
        </button>
      ))}
    </div>
  );
}

function EmptyState({ sessionId }: { sessionId: string }) {
  const t = useT();
  const s = useData((st) => st.sessions[sessionId]);
  const chips = [
    { icon: Folder, label: t("empty.chip.explain"), text: t("empty.chip.explainText") },
    { icon: Users, label: t("empty.chip.compare"), text: t("empty.chip.compareText") },
    { icon: Search, label: t("empty.chip.plan"), text: t("empty.chip.planText") },
    { icon: GitBranch, label: t("empty.chip.review"), text: t("empty.chip.reviewText") },
  ];
  return (
    <div className="flex-1 min-h-0 overflow-y-auto grid place-items-center">
      <div className="w-full pb-16">
        <div className="text-center mb-7 px-4">
          <div className="mx-auto mb-4 size-12 rounded-2xl bg-gradient-to-br from-accent to-accent-2 grid place-items-center text-white font-bold text-xl shadow-lg shadow-accent/30">P</div>
          <h1 className="text-[26px] font-semibold tracking-tight">{t("empty.title")}</h1>
          <p className="text-muted mt-1.5 text-[14px]">{t("empty.subtitle")}</p>
          {s?.cwd && <div className="inline-flex items-center gap-1.5 mt-3 text-[12px] text-faint"><Folder size={12} />{basename(s.cwd)}</div>}
        </div>
        <Composer sessionId={sessionId} variant="hero" />
        <div className="flex flex-wrap justify-center gap-2 mt-4 px-4 max-w-3xl mx-auto">
          {chips.map((c) => (
            <button key={c.label} className="btn-secondary !h-8 !text-[12.5px] hover:border-accent/50" onClick={() => prefillComposer(c.text)}><c.icon size={13} className="text-accent" />{c.label}</button>
          ))}
        </div>
      </div>
    </div>
  );
}

export function ChatView({ sessionId }: { sessionId: string }) {
  const session = useData((s) => s.sessions[sessionId]);
  const messages = useData((s) => s.messages[sessionId]);
  const loaded = useData((s) => s.loaded[sessionId]);
  const running = useIsRunning(sessionId);
  const prev = useRef<string | null>(null);

  useEffect(() => { if (prev.current !== sessionId) { prev.current = sessionId; useData.getState().loadMessages(sessionId); } }, [sessionId]);
  if (!session) return <div className="h-full grid place-items-center"><Spinner size={18} /></div>;
  const empty = loaded && (messages?.length ?? 0) === 0 && !running;

  return (
    <div className="h-full flex flex-col min-w-0">
      <Header sessionId={sessionId} />
      <TeamStrip sessionId={sessionId} />
      {session.kind === "compare" ? (
        <CompareView sessionId={sessionId} />
      ) : empty ? (
        <EmptyState sessionId={sessionId} />
      ) : (
        <>
          <MessageList sessionId={sessionId} />
          <PermissionPrompt sessionId={sessionId} />
          <Composer sessionId={sessionId} />
        </>
      )}
    </div>
  );
}
