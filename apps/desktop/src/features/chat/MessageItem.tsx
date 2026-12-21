import { memo, useState } from "react";
import { Brain, Check, ChevronRight, Copy, FileText, GitFork, Pencil, RefreshCw, AlertTriangle, ArrowRightLeft, Flag, History, X } from "lucide-react";
import { api } from "@/lib/api";
import { useData, type Note } from "@/lib/store/data";
import { useUI } from "@/lib/store/ui";
import { forkSession } from "@/lib/store/actions";
import { useT } from "@/lib/i18n";
import { Markdown } from "@/components/Markdown";
import { Popover } from "@/components/Popover";
import { ToolCard } from "./ToolCard";
import { cn, basename, messageText, shortModel } from "@/lib/utils";
import type { Checkpoint, ContentPart, Message, RestoreMode } from "@/lib/types";

export type ToolResults = Record<string, { content: string; isError: boolean }>;

const Thinking = memo(function Thinking({ text, live }: { text: string; live: boolean }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  return (
    <div className="my-1.5">
      <button className="flex items-center gap-1.5 text-[12px] text-muted hover:text-fg transition-colors" onClick={() => setOpen((v) => !v)}>
        <ChevronRight size={12} className={cn("transition-transform", open && "rotate-90")} />
        <Brain size={13} className={cn(live && "text-accent animate-pulse")} />
        {live ? t("chat.thinking") + "…" : t("chat.thought")}
      </button>
      {open && <div className="mt-1 ml-1.5 pl-3 border-l-2 border-line text-[13px] text-muted whitespace-pre-wrap anim-in">{text}</div>}
    </div>
  );
});

function IconBtn({ title, onClick, children }: { title: string; onClick: () => void; children: React.ReactNode }) {
  return <button title={title} onClick={onClick} className="btn-icon !size-6 !rounded-md">{children}</button>;
}

export const UserMessage = memo(function UserMessage({ sessionId, msg, canEdit }: { sessionId: string; msg: Message; canEdit: boolean }) {
  const t = useT();
  const [editing, setEditing] = useState(false);
  const text = messageText(msg);
  const [draft, setDraft] = useState(text);
  const images = msg.parts.filter((p): p is Extract<ContentPart, { type: "image" }> => p.type === "image");
  const files = msg.parts.filter((p): p is Extract<ContentPart, { type: "file" }> => p.type === "file");
  const resend = async () => {
    const d = draft.trim(); if (!d) return;
    setEditing(false);
    useData.getState().truncateFrom(sessionId, msg.id, d);
    useData.getState().clearNotes(sessionId);
    await api.editAndResend(sessionId, msg.id, d).catch((e) => useUI.getState().toast(String(e), "error"));
  };
  return (
    <div className="group flex justify-end anim-in">
      <div className="max-w-[85%] min-w-0">
        {(images.length > 0 || files.length > 0) && (
          <div className="flex flex-wrap justify-end gap-1.5 mb-1.5">
            {images.map((im, i) => <img key={i} src={`data:${im.mediaType};base64,${im.dataBase64}`} className="h-20 rounded-lg border border-line" />)}
            {files.map((f, i) => <span key={i} className="inline-flex items-center gap-1 h-6 px-2 rounded-md bg-elev-2 text-[12px] text-muted" title={f.path}><FileText size={12} />{basename(f.path)}</span>)}
          </div>
        )}
        {editing ? (
          <div className="card p-2 w-[min(640px,80vw)]">
            <textarea autoFocus className="textarea !bg-transparent !border-0 !ring-0 w-full" rows={Math.min(8, draft.split("\n").length + 1)} value={draft} onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); resend(); } if (e.key === "Escape") setEditing(false); }} />
            <div className="flex justify-end gap-1.5"><button className="btn-ghost" onClick={() => setEditing(false)}>{t("common.cancel")}</button><button className="btn-primary" onClick={resend}>{t("chat.resend")}</button></div>
          </div>
        ) : (
          text && <div className="rounded-2xl rounded-tr-md bg-accent/12 border border-accent/20 px-3.5 py-2 whitespace-pre-wrap break-words text-[14px]">{text}</div>
        )}
        {!editing && canEdit && (
          <div className="flex justify-end gap-0.5 mt-0.5 opacity-0 group-hover:opacity-100 transition-opacity">
            <IconBtn title={t("chat.copyMessage")} onClick={() => navigator.clipboard?.writeText(text)}><Copy size={12} /></IconBtn>
            <IconBtn title={t("chat.edit")} onClick={() => { setDraft(text); setEditing(true); }}><Pencil size={12} /></IconBtn>
          </div>
        )}
      </div>
    </div>
  );
});

export const AssistantMessage = memo(function AssistantMessage({ sessionId, msg, results, showHeader, streaming, isLast }: {
  sessionId: string; msg: Message; results: ToolResults; showHeader: boolean; streaming: boolean; isLast: boolean;
}) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  const lastIdx = msg.parts.length - 1;
  return (
    <div className="group anim-in">
      {showHeader && (
        <div className="flex items-center gap-1.5 mb-1 text-[12px]">
          <span className="size-5 rounded-md bg-accent/15 text-accent grid place-items-center text-[10px] font-bold">{(msg.agent ?? shortModel(msg.model) ?? "A").slice(0, 1).toUpperCase()}</span>
          {msg.agent && <span className="font-medium">{msg.agent}</span>}
          {msg.model && <span className="badge">{shortModel(msg.model)}</span>}
        </div>
      )}
      <div className="space-y-1.5 min-w-0">
        {msg.parts.map((p, i) => {
          const live = streaming && i === lastIdx;
          if (p.type === "text") return p.text ? <Markdown key={i} text={p.text} streaming={live} /> : null;
          if (p.type === "thinking") return <Thinking key={i} text={p.text} live={live} />;
          if (p.type === "tool_call") return <ToolCard key={p.id} callId={p.id} name={p.name} args={p.arguments} result={results[p.id]} />;
          return null;
        })}
        {streaming && msg.parts.length === 0 && <div className="text-muted text-[13px] flex items-center gap-1.5"><span className="caret" /></div>}
      </div>
      {!streaming && (
        <div className="flex gap-0.5 mt-1 opacity-0 group-hover:opacity-100 transition-opacity">
          <IconBtn title={t("chat.copyMessage")} onClick={() => { navigator.clipboard?.writeText(messageText(msg)); setCopied(true); setTimeout(() => setCopied(false), 1200); }}>{copied ? <Check size={12} /> : <Copy size={12} />}</IconBtn>
          <IconBtn title={t("chat.forkHere")} onClick={() => forkSession(sessionId, msg.id)}><GitFork size={12} /></IconBtn>
          {isLast && <IconBtn title={t("chat.regenerate")} onClick={() => { useData.getState().dropTrailingAssistant(sessionId); api.regenerate(sessionId); }}><RefreshCw size={12} /></IconBtn>}
        </div>
      )}
    </div>
  );
});

export function SystemMessage({ msg }: { msg: Message }) {
  return <div className="text-center text-[12px] text-faint py-1">{messageText(msg)}</div>;
}

export function NoteBanner({ note, sessionId }: { note: Note; sessionId: string }) {
  const t = useT();
  if (note.kind === "fallback") {
    const [from, rest] = note.text.split(" → ");
    const [to, reason] = (rest ?? "").split(": ");
    return (
      <div className="flex items-center gap-2 text-[12px] text-warn bg-warn/8 border border-warn/20 rounded-lg px-3 py-1.5 anim-in">
        <ArrowRightLeft size={13} /><span>{t("chat.fallback", { from: shortModel(from), to: shortModel(to) })}</span>{reason && <span className="text-muted truncate">· {reason}</span>}
      </div>
    );
  }
  if (note.kind === "error") {
    return (
      <div className="flex items-center gap-2 text-[13px] text-err bg-err/10 border border-err/30 rounded-lg px-3 py-2 anim-in">
        <AlertTriangle size={14} className="shrink-0" /><span className="font-medium">{t("chat.runError")}</span><span className="truncate text-err/80 flex-1">{note.text}</span>
        <button className="btn-danger !h-7" onClick={() => { useData.getState().dropTrailingAssistant(sessionId); useData.getState().clearNotes(sessionId); api.regenerate(sessionId); }}><RefreshCw size={12} />{t("common.retry")}</button>
      </div>
    );
  }
  return <div className="text-center text-[12px] text-faint py-0.5">{note.text === "cancelled" ? t("chat.cancelled") : note.text}</div>;
}

export function CheckpointMarker({ cp, sessionId }: { cp: Checkpoint; sessionId: string }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const restore = async (mode: RestoreMode) => {
    setOpen(false);
    await api.restoreCheckpoint(cp.id, mode).catch((e) => useUI.getState().toast(String(e), "error"));
    if (mode !== "files") await useData.getState().loadMessages(sessionId, true);
    useUI.getState().toast(t("chat.restored"), "ok");
  };
  return (
    <div className="flex items-center gap-2 text-[12px] text-faint my-1">
      <div className="flex-1 border-t border-dashed border-line" />
      <Flag size={11} /><span>{t("chat.checkpoint")}</span><span>·</span><span>{t("chat.filesChanged", { n: cp.filesChanged })}</span>
      <button className="btn-ghost !h-6 !px-2 !text-[12px]" onClick={() => useUI.getState().openDiff(cp.id)}>{t("chat.compareChanges")}</button>
      <div className="relative">
        <button className="btn-ghost !h-6 !px-2 !text-[12px]" onClick={() => setOpen((v) => !v)}><History size={12} />{t("chat.restore")}</button>
        <Popover open={open} onClose={() => setOpen(false)} up className="w-52 p-1">
          {(["files", "task", "files_and_task"] as RestoreMode[]).map((m) => (
            <button key={m} className="w-full text-left px-2.5 py-1.5 rounded-lg hover:bg-elev-2 text-[13px] text-fg" onClick={() => restore(m)}>
              {t(m === "files" ? "chat.restore.files" : m === "task" ? "chat.restore.task" : "chat.restore.both")}
            </button>
          ))}
        </Popover>
      </div>
      <div className="flex-1 border-t border-dashed border-line" />
    </div>
  );
}
export { X };
