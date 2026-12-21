import { useUI } from "@/lib/store/ui";
import { cn } from "@/lib/utils";

export function Toasts() {
  const toasts = useUI((s) => s.toasts);
  return (
    <div className="fixed bottom-4 right-4 z-[80] flex flex-col gap-2 pointer-events-none">
      {toasts.map((x) => (
        <div key={x.id} className={cn("pointer-events-auto card px-3 py-2 text-[13px] shadow-xl anim-in max-w-sm",
          x.level === "error" && "border-err/50 text-err", x.level === "warn" && "border-warn/50 text-warn", x.level === "ok" && "border-ok/50")}
          onClick={() => useUI.getState().dismissToast(x.id)}>
          {x.text}
        </div>
      ))}
    </div>
  );
}
