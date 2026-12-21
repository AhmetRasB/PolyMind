import { useEffect, type ReactNode } from "react";
import { X } from "lucide-react";
import { useT } from "@/lib/i18n";
import { cn } from "@/lib/utils";

export function Modal({ open, onClose, title, children, width = 520, footer }: {
  open: boolean; onClose: () => void; title?: ReactNode; children: ReactNode; width?: number; footer?: ReactNode;
}) {
  useEffect(() => {
    if (!open) return;
    const k = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [open, onClose]);
  if (!open) return null;
  return (
    <div className="fixed inset-0 z-[60] grid place-items-center bg-black/55 backdrop-blur-[2px] anim-in" onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="card shadow-2xl shadow-black/50 max-h-[86vh] flex flex-col" style={{ width: `min(${width}px, 94vw)` }}>
        {title && (
          <div className="flex items-center justify-between px-5 pt-4 pb-2">
            <h2 className="text-[15px] font-semibold">{title}</h2>
            <button className="btn-icon !size-7" onClick={onClose}><X size={15} /></button>
          </div>
        )}
        <div className={cn("px-5 py-3 overflow-y-auto")}>{children}</div>
        {footer && <div className="px-5 pb-4 pt-2 flex justify-end gap-2">{footer}</div>}
      </div>
    </div>
  );
}

export function ConfirmDialog({ open, title, body, confirmLabel, danger, onConfirm, onClose }: {
  open: boolean; title: string; body?: string; confirmLabel?: string; danger?: boolean; onConfirm: () => void; onClose: () => void;
}) {
  const t = useT();
  return (
    <Modal open={open} onClose={onClose} title={title} width={420}
      footer={<>
        <button className="btn-secondary" onClick={onClose}>{t("common.cancel")}</button>
        <button className={danger ? "btn-danger" : "btn-primary"} autoFocus onClick={() => { onConfirm(); onClose(); }}>{confirmLabel ?? t("common.confirm")}</button>
      </>}>
      {body && <p className="text-[13px] text-muted">{body}</p>}
    </Modal>
  );
}
