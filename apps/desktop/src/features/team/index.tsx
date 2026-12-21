import { useMemo, useState } from "react";
import { Bot, Cpu } from "lucide-react";
import { api } from "@/lib/api";
import { useData } from "@/lib/store/data";
import { useSettings } from "@/lib/store/settings";
import { useUI } from "@/lib/store/ui";
import { newChat } from "@/lib/store/actions";
import { useT } from "@/lib/i18n";
import { Modal } from "@/components/Modal";
import { ModelPicker } from "@/features/chat/ModelPicker";
import { cn } from "@/lib/utils";
import type { RouteTarget, TeamMode } from "@/lib/types";

const MODES: TeamMode[] = ["parallel", "council", "pipeline", "coordinator"];

export function TeamDialog() {
  const t = useT();
  const open = useUI((u) => u.teamOpen);
  const agents = useSettings((s) => s.agents);
  const models = useSettings((s) => s.models);
  const [task, setTask] = useState("");
  const [members, setMembers] = useState<string[]>([]);
  const [mode, setMode] = useState<TeamMode>("council");
  const [synth, setSynth] = useState<RouteTarget>({ type: "auto", tags: [] });
  const [busy, setBusy] = useState(false);
  const modelOpts = useMemo(() => [...models].sort((a, b) => Number(b.free) - Number(a.free)).slice(0, 16), [models]);
  const toggle = (id: string) => setMembers((m) => (m.includes(id) ? m.filter((x) => x !== id) : [...m, id]));
  const close = () => useUI.getState().setTeamOpen(false);

  const start = async () => {
    if (members.length < 2 || !task.trim()) return;
    setBusy(true);
    try {
      const ui = useUI.getState();
      const cur = ui.activeSessionId ? useData.getState().sessions[ui.activeSessionId] : null;
      const s = await newChat({ kind: "team", title: task.trim().slice(0, 48), projectId: cur?.projectId ?? ui.activeProjectId, cwd: cur?.cwd ?? undefined });
      if (s) await api.runTeam({ sessionId: s.id, task: task.trim(), members, mode, synthesizer: synth });
      setTask(""); close();
    } catch (e) { useUI.getState().toast(String(e), "error"); } finally { setBusy(false); }
  };

  return (
    <Modal open={open} onClose={close} title={t("team.title")} width={620}
      footer={<>
        <span className="text-[12px] text-faint mr-auto self-center">{members.length < 2 ? t("team.minMembers") : `${members.length} ${t("team.members").toLowerCase()}`}</span>
        <button className="btn-secondary" onClick={close}>{t("common.cancel")}</button>
        <button className="btn-primary" disabled={busy || members.length < 2 || !task.trim()} onClick={start}>{t("team.start")}</button>
      </>}>
      <div className="space-y-4">
        <div>
          <div className="label mb-1.5">{t("team.task")}</div>
          <textarea className="textarea" rows={3} value={task} onChange={(e) => setTask(e.target.value)} placeholder={t("team.taskPlaceholder")} />
        </div>
        <div>
          <div className="label mb-1.5">{t("team.mode")}</div>
          <div className="grid grid-cols-2 gap-2">
            {MODES.map((m) => (
              <button key={m} onClick={() => setMode(m)} className={cn("card p-2.5 text-left transition-colors", mode === m ? "border-accent bg-accent/10" : "hover:bg-elev-2")}>
                <div className="text-[13px] font-medium">{t("team.mode." + m)}</div>
                <div className="text-[11.5px] text-muted">{t("team.mode." + m + "Desc")}</div>
              </button>
            ))}
          </div>
        </div>
        <div>
          <div className="label mb-1.5">{t("team.members")}</div>
          <div className="grid grid-cols-2 gap-1.5 max-h-52 overflow-y-auto pr-1">
            {agents.map((a) => (
              <Chip key={a.id} on={members.includes(a.id)} onClick={() => toggle(a.id)} icon={<Bot size={13} className="text-accent-2" />} title={"@" + a.handle} sub={a.name} />
            ))}
            {modelOpts.map((m) => {
              const id = `model:${m.provider}/${m.id}`;
              return <Chip key={id} on={members.includes(id)} onClick={() => toggle(id)} icon={<Cpu size={13} className="text-muted" />} title={m.displayName} sub={m.provider} free={m.free} />;
            })}
          </div>
        </div>
        {(mode === "council" || mode === "coordinator") && (
          <div className="flex items-center gap-2"><span className="label">{t("team.synth")}</span><ModelPicker target={synth} onChange={setSynth} up={false} /></div>
        )}
      </div>
    </Modal>
  );
}

function Chip({ on, onClick, icon, title, sub, free }: { on: boolean; onClick: () => void; icon: React.ReactNode; title: string; sub?: string; free?: boolean }) {
  return (
    <button onClick={onClick} className={cn("flex items-center gap-2 px-2.5 h-10 rounded-lg border text-left transition-colors", on ? "border-accent bg-accent/10" : "border-line hover:bg-elev-2")}>
      {icon}<span className="min-w-0 flex-1"><span className="block text-[13px] truncate">{title}</span>{sub && <span className="block text-[11px] text-faint truncate">{sub}</span>}</span>
      {free && <span className="badge-free">free</span>}
    </button>
  );
}
