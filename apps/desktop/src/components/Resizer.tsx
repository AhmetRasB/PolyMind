import { useRef } from "react";

/** Vertical drag handle. `side`: which edge of the panel it sits on. */
export function Resizer({ onDrag, side }: { onDrag: (dx: number) => void; side: "right" | "left" }) {
  const last = useRef(0);
  return (
    <div
      onPointerDown={(e) => {
        last.current = e.clientX;
        (e.target as HTMLElement).setPointerCapture(e.pointerId);
        document.body.style.userSelect = "none";
        document.body.style.cursor = "col-resize";
      }}
      onPointerMove={(e) => {
        if (!(e.target as HTMLElement).hasPointerCapture(e.pointerId)) return;
        const dx = e.clientX - last.current; last.current = e.clientX; onDrag(dx);
      }}
      onPointerUp={(e) => { (e.target as HTMLElement).releasePointerCapture(e.pointerId); document.body.style.userSelect = ""; document.body.style.cursor = ""; }}
      className={"absolute top-0 bottom-0 z-20 w-1.5 cursor-col-resize hover:bg-accent/40 transition-colors " + (side === "right" ? "-right-[3px]" : "-left-[3px]")}
    />
  );
}
