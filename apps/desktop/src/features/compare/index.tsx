import { useMemo, useState } from "react";
import { Plus, X } from "lucide-react";
import { useData } from "@/lib/store/data";
import { useSettings } from "@/lib/store/settings";
import { patchSession } from "@/lib/store/actions";
import { useT } from "@/lib/i18n";
import { Popover } from "@/components/Popover";
import { Composer } from "@/features/chat/Composer";
import { PermissionPrompt } from "@/features/chat/PermissionPrompt";
import { ModelList } from "@/features/chat/ModelPicker";
import { AssistantMessage, UserMessage } from "@/features/chat/MessageItem";
import { buildResults } from "@/features/chat/MessageList";
import { Spinner } from "@/components/Spinner";
import { cn, messageText, shortModel, providerOf } from "@/lib/utils";
import type { Message } from "@/lib/types";

export function CompareView({ sessionId }: { sessionId: string }) {
  const t = useT();
  const session = useData((s) => s.sessions[sessionId]);
  const messages = useData((s) => s.messages[sessionId]) ?? [];
  const runs = useData((s) => s.runs);
  const models = useSettings((s) => s.models);
  const [adding, setAdding] = useState(false);
  const cols = session?.compareModels ?? [];
  const results = useMemo(() => buildResults(messages), [messages]);

  const turns = useMemo(() => {
    const out: { user: Message; answers: Record<string, Message[]> }[] = [];
    for (const m of messages) {
      if (m.role === "user") out.push({ user: m, answers: {} });
      else if (m.role === "assistant" && out.length) { const k = m.model ?? ""; (out[out.length - 1].answers[k] ??= []).push(m); }
    }
    return out;
  }, [messages]);

  if (!session) return null;
  const setCols = (next: string[]) => patchSession(sessionId, { compareModels: next });
  const runningModels = new Set(Object.values(runs).filter((r) => r.sessionId === sessionId).map((r) => r.model ?? ""));
  const nameOf = (m: string) => models.find((x) => `${x.provider}/${x.id}` === m)?.displayName ?? shortModel(m);
  const template = `repeat(${Math.max(cols.length, 1)}, minmax(280px, 1fr))`;

  return (
    <>
      <div className="flex-1 min-h-0 overflow-auto">
        <div className="min-w-fit px-4 pb-6">
          <div className="sticky top-0 z-10 grid gap-3 py-2 bg-bg/90 backdrop-blur" style={{ gridTemplateColumns: template + " auto" }}>
            {cols.map((m) => (
              <div key={m} className="card flex items-center gap-2 h-9 px-3">
                {runningModels.has(m) ? <Spinner size={12} /> : <span className="size-2 rounded-full bg-ok" />}
                <span className="font-medium text-[13px] truncate">{nameOf(m)}</span>
                <span className="text-[11px] text-faint truncate">{providerOf(m)}</span>
                <div className="flex-1" />
                {cols.length > 1 && <button className="btn-icon !size-6" title={t("common.remove")} onClick={() => setCols(cols.filter((x) => x !== m))}><X size={13} /></button>}
              </div>
            ))}
            <div className="relative col-span-1 flex items-center">
              <button className="btn-secondary !h-9" onClick={() => setAdding((v) => !v)}><Plus size={14} />{t("compare.addModel")}</button>
              <Popover open={adding} onClose={() => setAdding(false)} className="w-[340px]">
                <ModelList includeRouting={false} multiSelected={cols} onPick={(tg) => { if (tg.type === "model" && !cols.includes(tg.model)) setCols([...cols, tg.model]); setAdding(false); }} />
              </Popover>
            </div>
          </div>
          {turns.length === 0 && <div className="text-center text-muted text-[13px] py-20">{t("compare.empty")}</div>}
          {turns.map((turn, ti) => (
            <div key={turn.user.id} className="mb-6">
              <div className="mb-3 max-w-3xl ml-auto mr-0"><UserMessage sessionId={sessionId} msg={turn.user} canEdit={false} /></div>
              <div className="grid gap-3 items-start" style={{ gridTemplateColumns: template }}>
                {cols.map((m) => {
                  const list = turn.answers[m] ?? [];
                  const isLastTurn = ti === turns.length - 1;
                  const live = isLastTurn && runningModels.has(m);
                  return (
                    <div key={m} className={cn("card p-3 min-h-20 min-w-0", live && "border-accent/40")}>
                      {list.length === 0 && live && <span className="caret text-muted" />}
                      {list.map((a, i) => <AssistantMessage key={a.id} sessionId={sessionId} msg={a} results={results} showHeader={false} streaming={live && i === list.length - 1} isLast={false} />)}
                      {list.length === 0 && !live && <span className="text-faint text-[12px]">—</span>}
                    </div>
                  );
                })}
              </div>
            </div>
          ))}
        </div>
      </div>
      <PermissionPrompt sessionId={sessionId} />
      <Composer sessionId={sessionId} compare />
    </>
  );
}
export { messageText };
