import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowUp, AtSign, Bot, FileText, Folder, Paperclip, Slash, Square, ShieldCheck, X, Cpu } from "lucide-react";
import { api } from "@/lib/api";
import { useData } from "@/lib/store/data";
import { useSettings } from "@/lib/store/settings";
import { useUI } from "@/lib/store/ui";
import { cycleMode, patchSession, pickFolderForSession, sendMessage, setMode } from "@/lib/store/actions";
import { useT } from "@/lib/i18n";
import { Popover } from "@/components/Popover";
import { ModelPicker } from "./ModelPicker";
import { cn, basename, fileToBase64 } from "@/lib/utils";
import type { AutoApprove } from "@/lib/types";

interface Img { mediaType: string; dataBase64: string; name: string }
interface Item { kind: "alias" | "agent" | "file" | "cmd"; key: string; label: string; sub?: string; insert: string }

const drafts = new Map<string, string>();
let pendingPrefill: { text: string } | null = null;
export function prefillComposer(text: string) { pendingPrefill = { text }; window.dispatchEvent(new Event("pm-prefill")); }

const APPROVE_KEYS: (keyof AutoApprove)[] = ["readProject", "readAll", "editProject", "editAll", "executeSafe", "executeAll", "browser", "network", "mcp", "notify"];

function trigger(text: string, caret: number): { ch: "@" | "/"; query: string; start: number } | null {
  const before = text.slice(0, caret);
  const m = /(^|\s)@([^\s@]*)$/.exec(before);
  if (m) return { ch: "@", query: m[2], start: caret - m[2].length - 1 };
  const c = /^\/([^\s/]*)$/.exec(before);
  if (c) return { ch: "/", query: c[1], start: 0 };
  return null;
}

export function Composer({ sessionId, variant = "dock", compare }: { sessionId: string; variant?: "hero" | "dock"; compare?: boolean }) {
  const t = useT();
  const session = useData((s) => s.sessions[sessionId]);
  const runs = useData((s) => s.runs);
  const settings = useSettings((s) => s.settings);
  const agents = useSettings((s) => s.agents);
  const commands = useSettings((s) => s.commands);
  const [text, setText] = useState(drafts.get(sessionId) ?? "");
  const [files, setFiles] = useState<string[]>([]);
  const [images, setImages] = useState<Img[]>([]);
  const [caret, setCaret] = useState(0);
  const [sel, setSel] = useState(0);
  const [fileItems, setFileItems] = useState<Item[]>([]);
  const [approveOpen, setApproveOpen] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const [dismissed, setDismissed] = useState<number | null>(null);
  const ta = useRef<HTMLTextAreaElement>(null);
  const myRuns = Object.values(runs).filter((r) => r.sessionId === sessionId);
  const running = myRuns.length > 0;

  // reset draft on session switch
  useEffect(() => { setText(drafts.get(sessionId) ?? ""); setFiles([]); setImages([]); }, [sessionId]);
  useEffect(() => { drafts.set(sessionId, text); }, [sessionId, text]);
  useEffect(() => {
    const fn = () => { if (pendingPrefill) { setText(pendingPrefill.text); pendingPrefill = null; setTimeout(() => { ta.current?.focus(); const l = ta.current?.value.length ?? 0; ta.current?.setSelectionRange(l, l); }, 0); } };
    window.addEventListener("pm-prefill", fn); fn();
    return () => window.removeEventListener("pm-prefill", fn);
  }, []);
  useEffect(() => { ta.current?.focus(); }, [sessionId]);
  useEffect(() => { // autosize
    const el = ta.current; if (!el) return;
    el.style.height = "auto"; el.style.height = Math.min(el.scrollHeight, variant === "hero" ? 260 : 220) + "px";
  }, [text, variant]);
  useEffect(() => { if (commands.length === 0) api.listSlashCommands(session?.projectId).then((c) => useSettings.setState({ commands: c ?? [] })).catch(() => {}); }, [session?.projectId, commands.length]);

  const trig = useMemo(() => trigger(text, caret), [text, caret]);
  const trigKey = trig ? trig.start : null;
  const popupOpen = !!trig && dismissed !== trigKey;

  // async file search for @
  useEffect(() => {
    if (!trig || trig.ch !== "@" || !session?.cwd) { setFileItems([]); return; }
    const q = trig.query; let dead = false;
    const h = setTimeout(() => {
      api.listFiles(session.cwd!, q).then((fs) => { if (!dead) setFileItems((fs ?? []).filter((f) => !f.isDir).slice(0, 8).map((f) => ({ kind: "file", key: "f:" + f.path, label: f.name, sub: f.path, insert: f.path }))); }).catch(() => {});
    }, 120);
    return () => { dead = true; clearTimeout(h); };
  }, [trig?.ch, trig?.query, session?.cwd]);

  const items: Item[] = useMemo(() => {
    if (!trig) return [];
    const q = trig.query.toLowerCase();
    if (trig.ch === "/") {
      return commands.filter((c) => c.name.toLowerCase().includes(q)).slice(0, 10).map((c) => ({ kind: "cmd", key: "c:" + c.name, label: "/" + c.name, sub: c.description, insert: "/" + c.name + " " }));
    }
    const a: Item[] = (settings?.aliases ?? []).filter((x) => x.handle.toLowerCase().includes(q)).map((x) => ({ kind: "alias", key: "a:" + x.handle, label: "@" + x.handle, sub: x.target.type === "model" ? x.target.model : x.target.type, insert: "@" + x.handle + " " }));
    const g: Item[] = agents.filter((x) => x.handle.toLowerCase().includes(q) || x.name.toLowerCase().includes(q)).map((x) => ({ kind: "agent", key: "g:" + x.id, label: "@" + x.handle, sub: x.description, insert: "@" + x.handle + " " }));
    return [...a, ...g, ...fileItems].slice(0, 14);
  }, [trig, commands, settings?.aliases, agents, fileItems]);
  useEffect(() => setSel(0), [trig?.query, trig?.ch]);

  const pick = useCallback((it: Item) => {
    if (!trig) return;
    const after = text.slice(caret);
    if (it.kind === "file") {
      const next = text.slice(0, trig.start) + after.replace(/^\S*/, "");
      setText(next); setFiles((f) => (f.includes(it.insert) ? f : [...f, it.insert]));
      setTimeout(() => ta.current?.setSelectionRange(trig.start, trig.start), 0);
    } else {
      const next = text.slice(0, trig.start) + it.insert + after;
      setText(next);
      const pos = trig.start + it.insert.length;
      setTimeout(() => { ta.current?.focus(); ta.current?.setSelectionRange(pos, pos); setCaret(pos); }, 0);
    }
  }, [trig, text, caret]);

  const submit = useCallback(async () => {
    const body = text.trim();
    if ((!body && !files.length && !images.length) || running || !session) return;
    setText(""); drafts.delete(sessionId);
    const f = files, im = images;
    setFiles([]); setImages([]);
    await sendMessage(sessionId, body, { attachments: f, images: im.map(({ mediaType, dataBase64 }) => ({ mediaType, dataBase64 })) });
  }, [text, files, images, running, session, sessionId]);

  const stop = () => myRuns.forEach((r) => api.cancelRun(r.runId));

  const addFiles = async (list: FileList | File[]) => {
    for (const f of Array.from(list)) {
      if (f.type.startsWith("image/")) {
        const b64 = await fileToBase64(f);
        setImages((x) => [...x, { mediaType: f.type, dataBase64: b64, name: f.name }]);
      } else {
        const p = (f as any).path || f.name;
        setFiles((x) => (x.includes(p) ? x : [...x, p]));
      }
    }
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (popupOpen && items.length) {
      if (e.key === "ArrowDown") { e.preventDefault(); setSel((s) => (s + 1) % items.length); return; }
      if (e.key === "ArrowUp") { e.preventDefault(); setSel((s) => (s - 1 + items.length) % items.length); return; }
      if (e.key === "Enter" || e.key === "Tab") { e.preventDefault(); pick(items[sel]); return; }
      if (e.key === "Escape") { e.preventDefault(); setDismissed(trigKey); return; }
    }
    if (e.key === "Tab" && e.shiftKey) { e.preventDefault(); cycleMode(sessionId); return; }
    if (e.key === "Enter" && !e.nativeEvent.isComposing) {
      const withEnter = settings?.sendWithEnter !== false;
      if (withEnter ? !e.shiftKey : e.ctrlKey || e.metaKey) { e.preventDefault(); submit(); }
    }
    if (e.key === "Escape" && running) { stop(); }
  };

  if (!session) return null;
  const mode = session.mode;
  const approve = session.autoApprove ?? settings?.autoApprove;
  const approvedCount = approve ? APPROVE_KEYS.filter((k) => approve[k]).length : 0;
  const hero = variant === "hero";

  const toggleApprove = (k: keyof AutoApprove) => {
    if (!approve) return;
    if (k === "yolo" && !approve.yolo && !window.confirm(t("approve.yoloWarn"))) return;
    patchSession(sessionId, { autoApprove: { ...approve, [k]: !approve[k] } });
  };

  return (
    <div className={cn("w-full mx-auto px-4", hero ? "max-w-3xl" : "max-w-3xl pb-4")}>
      <div
        className={cn("relative card transition-colors", dragOver && "border-accent ring-2 ring-accent/20", mode === "plan" ? "focus-within:border-accent-2/60" : "focus-within:border-accent/60", hero && "shadow-2xl shadow-black/30")}
        onDragOver={(e) => { e.preventDefault(); setDragOver(true); }} onDragLeave={() => setDragOver(false)}
        onDrop={(e) => { e.preventDefault(); setDragOver(false); if (e.dataTransfer.files.length) addFiles(e.dataTransfer.files); }}
      >
        {popupOpen && (
          <div className="absolute bottom-full mb-2 left-0 w-[min(460px,100%)] rounded-xl border border-line bg-elev shadow-2xl shadow-black/40 p-1 z-40 anim-in">
            {items.length === 0 ? <div className="px-3 py-3 text-[13px] text-muted">{t("mention.none")}</div> : items.map((it, i) => (
              <div key={it.key} onMouseEnter={() => setSel(i)} onMouseDown={(e) => { e.preventDefault(); pick(it); }}
                className={cn("flex items-center gap-2 px-2.5 py-1.5 rounded-lg cursor-pointer text-[13px]", i === sel && "bg-elev-2")}>
                {it.kind === "alias" ? <AtSign size={14} className="text-accent" /> : it.kind === "agent" ? <Bot size={14} className="text-accent-2" /> : it.kind === "file" ? <FileText size={14} className="text-muted" /> : <Slash size={14} className="text-warn" />}
                <span className="font-medium shrink-0">{it.label}</span>
                <span className="truncate text-[12px] text-faint">{it.sub}</span>
              </div>
            ))}
          </div>
        )}
        {(files.length > 0 || images.length > 0) && (
          <div className="flex flex-wrap gap-1.5 px-3 pt-2.5">
            {images.map((im, i) => (
              <span key={i} className="inline-flex items-center gap-1.5 h-7 pl-1 pr-1.5 rounded-lg bg-elev-2 text-[12px]">
                <img src={`data:${im.mediaType};base64,${im.dataBase64}`} className="size-5 rounded object-cover" />{im.name}
                <button onClick={() => setImages((x) => x.filter((_, j) => j !== i))} className="text-faint hover:text-fg"><X size={12} /></button>
              </span>
            ))}
            {files.map((f) => (
              <span key={f} className="inline-flex items-center gap-1.5 h-7 px-2 rounded-lg bg-elev-2 text-[12px]" title={f}>
                <FileText size={12} className="text-muted" />{basename(f)}
                <button onClick={() => setFiles((x) => x.filter((y) => y !== f))} className="text-faint hover:text-fg"><X size={12} /></button>
              </span>
            ))}
          </div>
        )}
        <textarea
          ref={ta} rows={hero ? 3 : 1} value={text} autoFocus
          placeholder={compare ? t("composer.placeholderCompare") : t("composer.placeholder")}
          className={cn("w-full bg-transparent outline-none resize-none px-4 pt-3 pb-1 text-[14px] placeholder:text-faint", hero && "text-[15px] pt-4")}
          onChange={(e) => { setText(e.target.value); setCaret(e.target.selectionStart); setDismissed(null); }}
          onSelect={(e) => setCaret((e.target as HTMLTextAreaElement).selectionStart)}
          onKeyDown={onKeyDown}
          onPaste={(e) => { const fl = Array.from(e.clipboardData.files); if (fl.length) { e.preventDefault(); addFiles(fl); } }}
        />
        <div className="flex items-center gap-1 px-2 pb-2 pt-1">
          <button className="btn-icon !size-7" title={t("composer.attach")} onClick={() => { const i = document.createElement("input"); i.type = "file"; i.multiple = true; i.onchange = () => i.files && addFiles(i.files); i.click(); }}><Paperclip size={15} /></button>
          {!compare && <ModelPicker target={session.target} onChange={(tg) => patchSession(sessionId, { target: tg })} />}
          <div className="inline-flex rounded-lg bg-bg border border-line p-0.5 ml-1" title={mode === "plan" ? t("chat.mode.planHint") : t("chat.mode.actHint")}>
            {(["plan", "act"] as const).map((m) => (
              <button key={m} onClick={() => setMode(sessionId, m)}
                className={cn("h-6 px-2.5 rounded-md text-[12px] font-medium transition-colors", mode === m ? (m === "plan" ? "bg-accent-2/20 text-accent-2" : "bg-accent/20 text-accent") : "text-muted hover:text-fg")}>
                {t("chat.mode." + m)}
              </button>
            ))}
          </div>
          <div className="relative">
            <button className={cn("btn-ghost !h-7 !px-2 !text-[12px]", approve?.yolo && "!text-err")} onClick={() => setApproveOpen((v) => !v)} title={t("composer.autoApprove")}>
              <ShieldCheck size={14} />{approve?.yolo ? "YOLO" : approvedCount > 0 ? approvedCount : ""}
            </button>
            <Popover open={approveOpen} onClose={() => setApproveOpen(false)} up className="w-64 p-1">
              <div className="px-2.5 py-1.5 section-title">{t("composer.autoApprove")}</div>
              {approve && [...APPROVE_KEYS, "yolo" as const].map((k) => (
                <label key={k} className={cn("flex items-center gap-2 px-2.5 py-1.5 rounded-lg cursor-pointer hover:bg-elev-2 text-[13px]", k === "yolo" && "text-err")}>
                  <input type="checkbox" className="accent-[var(--color-accent)]" checked={!!approve[k]} onChange={() => toggleApprove(k)} />
                  {t("approve." + k)}
                </label>
              ))}
            </Popover>
          </div>
          <div className="flex-1" />
          {session.cwd !== undefined && (
            <button className="btn-ghost !h-7 !px-2 !text-[12px] max-w-52" title={session.cwd ?? t("composer.noFolder")} onClick={() => pickFolderForSession(sessionId)}>
              <Folder size={13} className="shrink-0" /><span className="truncate">{session.cwd ? basename(session.cwd) : t("composer.noFolder")}</span>
            </button>
          )}
          {running ? (
            <button className="size-8 grid place-items-center rounded-lg bg-err/20 text-err hover:bg-err/30 transition-colors" onClick={stop} title={t("composer.stop") + " (Esc)"}><Square size={13} fill="currentColor" /></button>
          ) : (
            <button className="size-8 grid place-items-center rounded-lg bg-accent text-white hover:brightness-110 transition disabled:opacity-35" disabled={!text.trim() && !files.length && !images.length} onClick={submit} title={t("composer.send")}><ArrowUp size={16} /></button>
          )}
        </div>
      </div>
      {!hero && <div className="text-center text-[11px] text-faint mt-1.5 flex items-center justify-center gap-1"><Cpu size={10} />{settings?.sendWithEnter === false ? t("composer.hintCtrl") : t("composer.hint")}</div>}
    </div>
  );
}
