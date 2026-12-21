import { useEffect, useState } from "react";
import { ShieldAlert } from "lucide-react";
import { api } from "@/lib/api";
import { useData } from "@/lib/store/data";
import { useT } from "@/lib/i18n";
import { DiffView } from "@/components/DiffView";
import { cn, isEditable } from "@/lib/utils";
import { toolIcon } from "./ToolCard";
import type { PermissionRequest, RiskLevel } from "@/lib/types";

const riskCls = (r: RiskLevel) =>
  r === "dangerous" ? "badge-err" : r === "read_only" || r === "read_external" || r === "execute_safe" ? "badge-free" : "badge-warn";

export function PermissionPrompt({ sessionId }: { sessionId: string }) {
  const t = useT();
  const all = useData((s) => s.permissions);
  const reqs = all.filter((p) => p.sessionId === sessionId);
  const req: PermissionRequest | undefined = reqs[0];
  const [reasonOpen, setReasonOpen] = useState(false);
  const [reason, setReason] = useState("");

  const respond = (d: Parameters<typeof api.respondPermission>[1]) => {
    if (!req) return;
    useData.setState((s) => ({ permissions: s.permissions.filter((p) => p.id !== req.id) }));
    api.respondPermission(req.id, d);
    setReasonOpen(false); setReason("");
  };

  useEffect(() => {
    if (!req) return;
    const k = (e: KeyboardEvent) => {
      const el = e.target as HTMLTextAreaElement | null;
      if (isEditable(e.target) && (el?.value ?? "").length > 0 && !(el as any)?.dataset?.permReason) return;
      if (e.key === "Enter" && !e.shiftKey && !e.isComposing && !(el as any)?.dataset?.permReason) { e.preventDefault(); respond({ type: "allow" }); }
      else if (e.key === "Escape") { e.preventDefault(); respond({ type: "deny", reason: null }); }
    };
    window.addEventListener("keydown", k, true);
    return () => window.removeEventListener("keydown", k, true);
  });

  if (!req) return null;
  const Icon = toolIcon(req.tool);
  return (
    <div className="mx-auto w-full max-w-3xl px-4 mb-2 anim-in">
      <div className="card border-warn/40 shadow-lg shadow-black/20 overflow-hidden">
        <div className="flex items-center gap-2 px-3 h-9 border-b border-line bg-warn/5">
          <ShieldAlert size={15} className="text-warn" />
          <span className="font-medium text-[13px]">{t("perm.title")}</span>
          <span className={riskCls(req.risk)}>{t("perm.risk." + req.risk)}</span>
          {reqs.length > 1 && <span className="ml-auto text-[12px] text-muted">{t("perm.more", { n: reqs.length - 1 })}</span>}
        </div>
        <div className="px-3 py-2.5 space-y-2">
          <div className="flex items-center gap-2 text-[13px]">
            <Icon size={14} className="text-accent" />
            <span className="font-medium">{req.tool}</span>
            <span className="text-muted truncate font-mono text-[12px]">{req.summary}</span>
          </div>
          {req.diff && <div className="rounded-lg border border-line bg-bg overflow-hidden"><DiffView diff={req.diff} maxHeight={220} /></div>}
          {!req.diff && req.input != null && typeof req.input === "object" && (
            <pre className="m-0 max-h-32 overflow-auto rounded-lg border border-line bg-bg px-3 py-2 font-mono text-[12px] text-muted whitespace-pre-wrap">{JSON.stringify(req.input, null, 2)}</pre>
          )}
          {reasonOpen && (
            <input autoFocus data-perm-reason="1" ref={(el) => { if (el) (el as any).dataset.permReason = "1"; }} className="input" placeholder={t("perm.reason")} value={reason}
              onChange={(e) => setReason(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter") { e.stopPropagation(); respond({ type: "deny", reason: reason || null }); } }} />
          )}
          <div className="flex items-center gap-2">
            <button className="btn-primary" onClick={() => respond({ type: "allow" })}>{t("perm.allow")} <span className="kbd !bg-white/15 !border-white/20 !text-white">↵</span></button>
            <button className="btn-secondary" onClick={() => respond({ type: "allow_session" })}>{t("perm.allowSession")}</button>
            <div className="flex-1" />
            <button className={cn("btn-ghost", reasonOpen && "text-fg")} onClick={() => setReasonOpen((v) => !v)}>{t("perm.denyReason")}</button>
            <button className="btn-danger" onClick={() => respond({ type: "deny", reason: reasonOpen && reason ? reason : null })}>{t("perm.deny")} <span className="kbd">Esc</span></button>
          </div>
        </div>
      </div>
    </div>
  );
}
