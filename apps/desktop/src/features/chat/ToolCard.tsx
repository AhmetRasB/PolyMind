import { useState, memo } from "react";
import { Bot, Check, ChevronRight, FilePen, FileText, FolderSearch, Globe, ListChecks, Plug, Search, Terminal, Users, Wrench, X, Image as ImageIcon, GitBranch } from "lucide-react";
import { useData, type ToolLive } from "@/lib/store/data";
import { useUI } from "@/lib/store/ui";
import { useT } from "@/lib/i18n";
import { DiffView, looksLikeDiff, makeDiff } from "@/components/DiffView";
import { Spinner } from "@/components/Spinner";
import { cn, basename, tryParse } from "@/lib/utils";

export function toolIcon(name: string) {
  const n = name.toLowerCase();
  if (n.startsWith("mcp__") || n.startsWith("mcp:")) return Plug;
  if (/read|view|cat/.test(n)) return FileText;
  if (/write|edit|patch|diff|replace|create_file/.test(n)) return FilePen;
  if (/bash|shell|exec|command|run_/.test(n)) return Terminal;
  if (/grep|search_files|find_in|search_code/.test(n)) return Search;
  if (/glob|list|ls|tree/.test(n)) return FolderSearch;
  if (/web|fetch|browser|http|url/.test(n)) return Globe;
  if (/todo|task_list|plan/.test(n)) return ListChecks;
  if (/spawn_agent|subagent|delegate/.test(n)) return Bot;
  if (/council|parallel|ask_model|team/.test(n)) return Users;
  if (/image|screenshot/.test(n)) return ImageIcon;
  return Wrench;
}

export function summarizeTool(name: string, args: any): string {
  if (!args || typeof args !== "object") return "";
  const v = args.path ?? args.file_path ?? args.filePath ?? args.command ?? args.cmd ?? args.pattern ?? args.query ?? args.url ?? args.task ?? args.prompt ?? args.model;
  if (typeof v === "string") return v.length > 120 ? v.slice(0, 117) + "…" : v;
  const first = Object.values(args).find((x) => typeof x === "string") as string | undefined;
  return first ? (first.length > 100 ? first.slice(0, 97) + "…" : first) : "";
}

function extractDiff(name: string, args: any, output: string | undefined, meta: any): string | null {
  if (meta?.diff && typeof meta.diff === "string") return meta.diff;
  if (args && typeof args === "object") {
    if (typeof args.diff === "string") return args.diff;
    if (typeof args.patch === "string" && looksLikeDiff(args.patch)) return args.patch;
    const oldS = args.old_string ?? args.oldString ?? args.old_str, newS = args.new_string ?? args.newString ?? args.new_str;
    if (typeof oldS === "string" && typeof newS === "string") return makeDiff(oldS, newS, args.path ?? args.file_path);
  }
  if (output && looksLikeDiff(output)) return output;
  return null;
}

function extractImages(output: string | undefined, meta: any): string[] {
  const out: string[] = [];
  if (Array.isArray(meta?.images)) for (const im of meta.images) out.push(`data:${im.mediaType};base64,${im.dataBase64}`);
  if (output) for (const m of output.matchAll(/data:image\/[a-z+]+;base64,[A-Za-z0-9+/=]+/g)) out.push(m[0]);
  return out;
}

export const ToolCard = memo(function ToolCard({ callId, name, args, result }: {
  callId: string; name: string; args: any; result?: { content: string; isError: boolean };
}) {
  const t = useT();
  const live: ToolLive | undefined = useData((s) => s.tools[callId]);
  const spawnChild = useData((s) => (name === "spawn_agent" ? findChild(s, callId, args, result?.content) : null));
  const [open, setOpen] = useState(false);
  const status: "running" | "ok" | "error" = live ? live.status : result ? (result.isError ? "error" : "ok") : "running";
  const output = live?.output ?? result?.content;
  const Icon = toolIcon(name);
  const summary = live?.summary || summarizeTool(name, args);
  const diff = extractDiff(name, args, output, live?.metadata);
  const images = extractImages(output, live?.metadata);
  const showOutput = output && !images.length && !(diff && output === diff);
  const progress = live?.progress ?? [];
  const isBash = /bash|shell|exec|command/.test(name.toLowerCase());
  const autoOpen = status === "running" && (isBash || !!diff);

  return (
    <div className={cn("rounded-lg border bg-elev/60 text-[13px] overflow-hidden anim-in", status === "error" ? "border-err/40" : "border-line")}>
      <button className="w-full flex items-center gap-2 px-2.5 h-8 hover:bg-elev-2/60 transition-colors text-left" onClick={() => setOpen((v) => !v)}>
        <ChevronRight size={13} className={cn("text-faint transition-transform shrink-0", (open || autoOpen) && "rotate-90")} />
        <Icon size={14} className="text-accent shrink-0" />
        <span className="font-medium shrink-0">{name}</span>
        <span className="text-muted truncate font-mono text-[12px] min-w-0 flex-1">{summary}</span>
        {status === "running" ? <Spinner /> : status === "ok" ? <Check size={14} className="text-ok shrink-0" /> : <X size={14} className="text-err shrink-0" />}
      </button>
      {spawnChild && (
        <button className="w-full flex items-center gap-2 px-3 py-1.5 border-t border-line text-left text-accent hover:bg-accent/10 transition-colors" onClick={() => useUI.getState().selectSession(spawnChild)}>
          <GitBranch size={13} /> {t("chat.openChild")}
        </button>
      )}
      {(open || autoOpen) && (
        <div className="border-t border-line divide-y divide-line">
          {diff && <DiffView diff={diff} maxHeight={320} />}
          {isBash && (progress.length > 0 || output) && !diff && (
            <pre className="m-0 px-3 py-2 max-h-60 overflow-auto font-mono text-[12px] leading-5 text-muted whitespace-pre-wrap">{status === "running" ? progress.join("\n") : output}</pre>
          )}
          {images.map((src, i) => <img key={i} src={src} className="max-h-72 m-2 rounded-md border border-line" />)}
          {!isBash && showOutput && (
            <div className="px-3 py-2">
              <div className="text-[11px] text-faint mb-1">{t("chat.output")}</div>
              <pre className="m-0 max-h-60 overflow-auto font-mono text-[12px] leading-5 text-muted whitespace-pre-wrap">{output}</pre>
            </div>
          )}
          {args != null && Object.keys(args).length > 0 && (
            <div className="px-3 py-2">
              <div className="text-[11px] text-faint mb-1">{t("chat.input")}</div>
              <pre className="m-0 max-h-40 overflow-auto font-mono text-[12px] leading-5 text-muted whitespace-pre-wrap">{JSON.stringify(diff && typeof args === "object" ? { ...args, diff: undefined, patch: undefined } : args, null, 2)}</pre>
            </div>
          )}
        </div>
      )}
    </div>
  );
});

function findChild(s: ReturnType<typeof useData.getState>, _callId: string, args: any, content?: string): string | null {
  const parsed = tryParse(content);
  const sid = parsed?.sessionId ?? parsed?.childSessionId;
  if (sid && s.sessions[sid]) return sid;
  const task = args?.task;
  for (const sp of Object.values(s.spawns)) if (task && sp.task === task && s.sessions[sp.childSessionId]) return sp.childSessionId;
  return null;
}

export { basename };
