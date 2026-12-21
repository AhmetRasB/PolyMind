import { useEffect, useState, type ReactNode } from "react";
import clsx from "clsx";
import { Check, Copy, Eye, EyeOff, Search, X } from "lucide-react";
import { copyText } from "./util";

export function Toggle({ checked, onChange, disabled, size = "md" }: { checked: boolean; onChange: (v: boolean) => void; disabled?: boolean; size?: "sm" | "md" }) {
  return (
    <button
      type="button" role="switch" aria-checked={checked} disabled={disabled}
      onClick={() => onChange(!checked)}
      className={clsx("relative shrink-0 rounded-full transition-colors disabled:opacity-50", size === "sm" ? "h-4 w-7" : "h-5 w-9", checked ? "bg-accent" : "bg-elev-2 border border-line")}
    >
      <span className={clsx("absolute top-0.5 rounded-full bg-white transition-all", size === "sm" ? "size-3" : "size-4", checked ? (size === "sm" ? "left-3.5" : "left-[18px]") : "left-0.5")} />
    </button>
  );
}

export function Select({ value, onChange, options, className, disabled }: { value: string; onChange: (v: string) => void; options: { value: string; label: string }[]; className?: string; disabled?: boolean }) {
  return (
    <select disabled={disabled} className={clsx("input pr-7 appearance-none bg-no-repeat cursor-pointer", className)} value={value} onChange={(e) => onChange(e.target.value)}
      style={{ backgroundImage: "url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='10' height='6' fill='none' stroke='%239a9aa8' stroke-width='1.5'%3E%3Cpath d='m1 1 4 4 4-4'/%3E%3C/svg%3E\")", backgroundPosition: "right 10px center" }}>
      {options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
    </select>
  );
}

export function Tabs<T extends string>({ tabs, value, onChange, className }: { tabs: { id: T; label: string; icon?: ReactNode; count?: number }[]; value: T; onChange: (v: T) => void; className?: string }) {
  return (
    <div className={clsx("flex items-center gap-1 border-b border-line", className)}>
      {tabs.map((t) => (
        <button key={t.id} onClick={() => onChange(t.id)}
          className={clsx("relative inline-flex items-center gap-1.5 h-9 px-3 text-[13px] font-medium transition-colors", value === t.id ? "text-fg" : "text-muted hover:text-fg")}>
          {t.icon}{t.label}
          {t.count != null && <span className="badge">{t.count}</span>}
          {value === t.id && <span className="absolute inset-x-2 -bottom-px h-0.5 rounded bg-accent" />}
        </button>
      ))}
    </div>
  );
}

export function Modal({ open, onClose, title, children, footer, width = 520 }: { open: boolean; onClose: () => void; title: string; children: ReactNode; footer?: ReactNode; width?: number }) {
  useEffect(() => {
    if (!open) return;
    const h = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [open, onClose]);
  if (!open) return null;
  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/55 backdrop-blur-[2px] p-6" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="card shadow-2xl flex flex-col max-h-[88vh] w-full" style={{ maxWidth: width }}>
        <div className="flex items-center justify-between px-5 h-12 border-b border-line shrink-0">
          <h3 className="font-semibold text-[14px]">{title}</h3>
          <button className="btn-icon -mr-2" onClick={onClose}><X size={16} /></button>
        </div>
        <div className="p-5 overflow-y-auto space-y-4">{children}</div>
        {footer && <div className="flex justify-end gap-2 px-5 py-3 border-t border-line shrink-0">{footer}</div>}
      </div>
    </div>
  );
}

export function EmptyState({ icon, title, hint, action }: { icon?: ReactNode; title: string; hint?: string; action?: ReactNode }) {
  return (
    <div className="flex flex-col items-center justify-center text-center py-14 text-muted gap-2">
      {icon && <div className="size-11 grid place-items-center rounded-xl bg-elev border border-line text-faint">{icon}</div>}
      <div className="text-fg font-medium">{title}</div>
      {hint && <div className="text-[13px] max-w-sm">{hint}</div>}
      {action && <div className="mt-2">{action}</div>}
    </div>
  );
}

export function StatCard({ label, value, sub, icon }: { label: string; value: ReactNode; sub?: ReactNode; icon?: ReactNode }) {
  return (
    <div className="card p-4">
      <div className="flex items-center justify-between text-muted text-[12px]"><span>{label}</span>{icon}</div>
      <div className="text-2xl font-semibold tracking-tight mt-1.5 truncate">{value}</div>
      {sub && <div className="text-[12px] text-faint mt-0.5 truncate">{sub}</div>}
    </div>
  );
}

export function SearchInput({ value, onChange, placeholder, className }: { value: string; onChange: (v: string) => void; placeholder?: string; className?: string }) {
  return (
    <div className={clsx("relative", className)}>
      <Search size={14} className="absolute left-3 top-1/2 -translate-y-1/2 text-faint" />
      <input className="input pl-8" value={value} placeholder={placeholder} onChange={(e) => onChange(e.target.value)} />
      {value && <button className="absolute right-2 top-1/2 -translate-y-1/2 text-faint hover:text-fg" onClick={() => onChange("")}><X size={13} /></button>}
    </div>
  );
}

export function KeyInput({ value, onChange, placeholder, className }: { value: string; onChange: (v: string) => void; placeholder?: string; className?: string }) {
  const [show, setShow] = useState(false);
  return (
    <div className={clsx("relative", className)}>
      <input className="input pr-9 font-mono" type={show ? "text" : "password"} autoComplete="off" spellCheck={false} value={value} placeholder={placeholder} onChange={(e) => onChange(e.target.value)} />
      <button type="button" className="absolute right-2 top-1/2 -translate-y-1/2 text-faint hover:text-fg" onClick={() => setShow(!show)}>{show ? <EyeOff size={14} /> : <Eye size={14} />}</button>
    </div>
  );
}

const HUES = ["#8b7bff", "#22d3ee", "#34d399", "#fbbf24", "#f472b6", "#60a5fa", "#fb923c", "#a3e635", "#c084fc", "#2dd4bf"];
export function hueFor(s: string): string {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) >>> 0;
  return HUES[h % HUES.length];
}
export function ProviderLogo({ name, id, size = 28 }: { name: string; id?: string; size?: number }) {
  const c = hueFor(id ?? name);
  return (
    <div className="grid place-items-center rounded-lg font-semibold shrink-0 select-none"
      style={{ width: size, height: size, background: `color-mix(in srgb, ${c} 18%, transparent)`, color: c, fontSize: size * 0.42 }}>
      {name.trim().charAt(0).toUpperCase()}
    </div>
  );
}

export function CopyButton({ text, label, className }: { text: string; label?: string; className?: string }) {
  const [done, setDone] = useState(false);
  return (
    <button type="button" className={clsx(label ? "btn-ghost !h-7 !px-2" : "btn-icon !size-6", className)} title="Copy"
      onClick={(e) => { e.stopPropagation(); copyText(text); setDone(true); setTimeout(() => setDone(false), 1200); }}>
      {done ? <Check size={13} className="text-ok" /> : <Copy size={13} />}{label}
    </button>
  );
}

export function Chip({ active, onClick, children, disabled, title }: { active?: boolean; onClick?: () => void; children: ReactNode; disabled?: boolean; title?: string }) {
  return (
    <button type="button" disabled={disabled} title={title} onClick={onClick}
      className={clsx("inline-flex items-center gap-1 h-7 px-2.5 rounded-full text-[12px] border transition-colors disabled:opacity-40 disabled:pointer-events-none",
        active ? "bg-accent/15 border-accent/50 text-accent" : "bg-elev border-line text-muted hover:text-fg hover:bg-elev-2")}>
      {children}
    </button>
  );
}

export function Field({ label, hint, children, className }: { label: string; hint?: string; children: ReactNode; className?: string }) {
  return (
    <div className={clsx("space-y-1.5", className)}>
      <div className="label">{label}</div>
      {children}
      {hint && <div className="text-[11.5px] text-faint">{hint}</div>}
    </div>
  );
}

export function CodeBlock({ code, className }: { code: string; className?: string }) {
  return (
    <div className={clsx("relative group rounded-lg bg-bg border border-line", className)}>
      <pre className="p-3 pr-10 text-[12px] font-mono text-muted overflow-x-auto whitespace-pre">{code}</pre>
      <CopyButton text={code} className="absolute top-1.5 right-1.5" />
    </div>
  );
}

export function Dot({ color, pulse }: { color: "ok" | "warn" | "err" | "faint" | "accent"; pulse?: boolean }) {
  const cls = { ok: "bg-ok", warn: "bg-warn", err: "bg-err", faint: "bg-faint", accent: "bg-accent" }[color];
  return <span className={clsx("inline-block size-2 rounded-full shrink-0", cls, pulse && "animate-pulse")} />;
}

export function PageHeader({ title, subtitle, actions }: { title: string; subtitle?: string; actions?: ReactNode }) {
  return (
    <div className="flex items-start justify-between gap-4 mb-5">
      <div><h1 className="page-title">{title}</h1>{subtitle && <p className="page-subtitle">{subtitle}</p>}</div>
      {actions && <div className="flex items-center gap-2 shrink-0">{actions}</div>}
    </div>
  );
}

export function Notice({ kind = "info", children }: { kind?: "info" | "warn" | "err" | "ok"; children: ReactNode }) {
  const c = { info: "border-accent/30 bg-accent/10 text-fg", warn: "border-warn/40 bg-warn/10 text-warn", err: "border-err/40 bg-err/10 text-err", ok: "border-ok/40 bg-ok/10 text-ok" }[kind];
  return <div className={clsx("rounded-lg border px-3 py-2 text-[12.5px]", c)}>{children}</div>;
}

/** Comma/newline separated list editor in one input. */
export function ListInput({ value, onChange, placeholder }: { value: string[]; onChange: (v: string[]) => void; placeholder?: string }) {
  const [text, setText] = useState(value.join(", "));
  useEffect(() => { setText(value.join(", ")); /* eslint-disable-next-line */ }, [value.join("|")]);
  return <input className="input" value={text} placeholder={placeholder}
    onChange={(e) => { setText(e.target.value); onChange(e.target.value.split(/[,\n]/).map((s) => s.trim()).filter(Boolean)); }} />;
}
