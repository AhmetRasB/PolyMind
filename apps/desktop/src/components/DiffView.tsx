import { memo } from "react";

export const DiffView = memo(function DiffView({ diff, maxHeight }: { diff: string; maxHeight?: number }) {
  const lines = diff.split("\n");
  return (
    <div className="diff overflow-auto" style={maxHeight ? { maxHeight } : undefined}>
      {lines.map((l, i) => {
        const cls = l.startsWith("@@") ? "diff-hunk" : l.startsWith("+++") || l.startsWith("---") || l.startsWith("diff ") || l.startsWith("index ") ? "diff-meta"
          : l.startsWith("+") ? "diff-add" : l.startsWith("-") ? "diff-del" : "";
        return <span key={i} className={"diff-line " + cls}>{l || " "}</span>;
      })}
    </div>
  );
});

export function looksLikeDiff(s: string): boolean {
  return /^(@@|---|\+\+\+|diff )/m.test(s) && /^[+-]/m.test(s);
}

export function makeDiff(oldS: string, newS: string, path?: string): string {
  const o = oldS.split("\n"), n = newS.split("\n");
  return [path ? `--- a/${path}\n+++ b/${path}` : "", `@@ -1,${o.length} +1,${n.length} @@`, ...o.map((l) => "-" + l), ...n.map((l) => "+" + l)].filter(Boolean).join("\n");
}
