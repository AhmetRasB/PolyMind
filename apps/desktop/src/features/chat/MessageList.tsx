import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowDown } from "lucide-react";
import { useData, useIsRunning } from "@/lib/store/data";
import { useT } from "@/lib/i18n";
import { AssistantMessage, CheckpointMarker, NoteBanner, SystemMessage, UserMessage, type ToolResults } from "./MessageItem";
import type { Message } from "@/lib/types";

const PAGE = 120;

export function buildResults(messages: Message[]): ToolResults {
  const r: ToolResults = {};
  for (const m of messages) for (const p of m.parts) if (p.type === "tool_result") r[p.callId] = { content: p.content, isError: p.isError };
  return r;
}

export function MessageList({ sessionId }: { sessionId: string }) {
  const t = useT();
  const messages = useData((s) => s.messages[sessionId]);
  const notes = useData((s) => s.notes[sessionId]);
  const checkpoints = useData((s) => s.checkpoints[sessionId]);
  const running = useIsRunning(sessionId);
  const [limit, setLimit] = useState(PAGE);
  const scroller = useRef<HTMLDivElement>(null);
  const stuck = useRef(true);
  const [showJump, setShowJump] = useState(false);

  useEffect(() => { setLimit(PAGE); stuck.current = true; }, [sessionId]);
  const all = messages ?? [];
  const results = useMemo(() => buildResults(all), [all]);
  const visible = useMemo(() => all.slice(Math.max(0, all.length - limit)).filter((m) => m.role !== "tool"), [all, limit]);
  const hidden = Math.max(0, all.length - limit);
  const cpByMsg = useMemo(() => { const m: Record<string, typeof checkpoints> = {}; for (const c of checkpoints ?? []) (m[c.messageId] ??= []).push(c); return m; }, [checkpoints]);

  useLayoutEffect(() => {
    const el = scroller.current; if (!el) return;
    if (stuck.current) el.scrollTop = el.scrollHeight;
  });
  const onScroll = () => {
    const el = scroller.current; if (!el) return;
    const near = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
    stuck.current = near; setShowJump(!near);
  };
  const lastAssistantId = [...all].reverse().find((m) => m.role === "assistant")?.id;
  const lastId = all[all.length - 1]?.id;

  return (
    <div className="relative flex-1 min-h-0">
      <div ref={scroller} onScroll={onScroll} className="h-full overflow-y-auto">
        <div className="mx-auto max-w-3xl px-4 py-5 space-y-4">
          {hidden > 0 && <button className="btn-ghost mx-auto" onClick={() => setLimit((l) => l + PAGE)}>{t("chat.showEarlier", { n: hidden })}</button>}
          {visible.map((m, i) => {
            const prev = visible[i - 1];
            const body = m.role === "user" ? <UserMessage sessionId={sessionId} msg={m} canEdit={!running && !m.id.startsWith("tmp-")} />
              : m.role === "assistant" ? <AssistantMessage sessionId={sessionId} msg={m} results={results} showHeader={!prev || prev.role === "user" || prev.role === "system"}
                  streaming={running && m.id === lastId} isLast={!running && m.id === lastAssistantId && lastId === m.id} />
              : <SystemMessage msg={m} />;
            return (
              <div key={m.id} className="cv-auto">
                {body}
                {(cpByMsg[m.id] ?? []).map((c) => <CheckpointMarker key={c.id} cp={c} sessionId={sessionId} />)}
              </div>
            );
          })}
          {running && all[all.length - 1]?.role !== "assistant" && (
            <div className="text-muted text-[13px]"><span className="caret" /></div>
          )}
          {(notes ?? []).map((n) => <NoteBanner key={n.id} note={n} sessionId={sessionId} />)}
        </div>
      </div>
      {showJump && (
        <button className="absolute bottom-3 left-1/2 -translate-x-1/2 btn-secondary shadow-lg anim-in"
          onClick={() => { const el = scroller.current; if (el) el.scrollTo({ top: el.scrollHeight, behavior: "smooth" }); }}>
          <ArrowDown size={13} />{t("chat.jumpLatest")}
        </button>
      )}
    </div>
  );
}
