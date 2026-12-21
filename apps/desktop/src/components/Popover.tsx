import { useEffect, useRef, type ReactNode } from "react";
import { cn } from "@/lib/utils";

/** Minimal anchored popover: render inside a `relative` wrapper. Closes on outside click / Esc. */
export function Popover({ open, onClose, children, className, align = "left", up = false }: {
  open: boolean; onClose: () => void; children: ReactNode; className?: string; align?: "left" | "right"; up?: boolean;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const down = (e: MouseEvent) => { if (ref.current && !ref.current.contains(e.target as Node)) onClose(); };
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); onClose(); } };
    const tm = setTimeout(() => document.addEventListener("mousedown", down), 0);
    document.addEventListener("keydown", key, true);
    return () => { clearTimeout(tm); document.removeEventListener("mousedown", down); document.removeEventListener("keydown", key, true); };
  }, [open, onClose]);
  if (!open) return null;
  return (
    <div
      ref={ref}
      className={cn("absolute z-50 min-w-48 rounded-xl border border-line bg-elev shadow-2xl shadow-black/40 anim-in",
        up ? "bottom-full mb-2" : "top-full mt-1.5", align === "right" ? "right-0" : "left-0", className)}
    >
      {children}
    </div>
  );
}
