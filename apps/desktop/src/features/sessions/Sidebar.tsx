import { useEffect, useMemo, useRef, useState } from "react";
import { Archive, BarChart3, Bot, Boxes, ChevronRight, Clapperboard, Columns2, Folder, FolderOpen, GitBranch, MessageSquare, MoreHorizontal, Pin, PinOff, Plug, Plus, Search, Settings, Timer, Trash2, Users, Pencil, ArchiveRestore, X } from "lucide-react";
import { api } from "@/lib/api";
import { useData } from "@/lib/store/data";
import { useUI, type View } from "@/lib/store/ui";
import { deleteSession, newChat, openFolder, patchSession } from "@/lib/store/actions";
import { useT } from "@/lib/i18n";
import { Popover } from "@/components/Popover";
import { ConfirmDialog } from "@/components/Modal";
import { Spinner } from "@/components/Spinner";
import { cn, modKey, sessionTitle, timeAgo, basename } from "@/lib/utils";
import type { Message, SessionMeta } from "@/lib/types";

const kindIcon = (k: SessionMeta["kind"]) => k === "sub_chat" ? GitBranch : k === "sub_agent" ? Bot : k === "compare" ? Columns2 : k === "team" ? Users : MessageSquare;

function SessionRow({ s, depth, byParent, busy, onDelete, collapsed, toggle }: {
  s: SessionMeta; depth: number; byParent: Record<string, SessionMeta[]>; busy: Set<string>;
  onDelete: (s: SessionMeta) => void; collapsed: Record<string, boolean>; toggle: (id: string) => void;
}) {
  const t = useT();
  const active = useUI((u) => u.activeSessionId === s.id && u.view === "chat");
  const [menu, setMenu] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [name, setName] = useState(s.title);
  const kids = byParent[s.id] ?? [];
  const isOpen = collapsed[s.id] !== true;
  const anyBusy = (x: SessionMeta): boolean => busy.has(x.id) || (byParent[x.id] ?? []).some(anyBusy);
  const running = anyBusy(s);
  const Icon = kindIcon(s.kind);
  const commit = () => { setRenaming(false); if (name.trim() && name !== s.title) patchSession(s.id, { title: name.trim() }); };
  return (
    <>
      <div
        className={cn("group relative flex items-center gap-1.5 h-8 pr-1 rounded-lg cursor-pointer text-[13px] transition-colors", active ? "bg-elev-2 text-fg" : "text-muted hover:bg-elev-2/60 hover:text-fg")}
        style={{ paddingLeft: 6 + depth * 14 }}
        onClick={() => useUI.getState().selectSession(s.id)}
        onDoubleClick={() => { setName(s.title); setRenaming(true); }}
      >
        {kids.length > 0 ? (
          <button className="size-4 grid place-items-center shrink-0 text-faint hover:text-fg" onClick={(e) => { e.stopPropagation(); toggle(s.id); }}>
            <ChevronRight size={12} className={cn("transition-transform", isOpen && "rotate-90")} />
          </button>
        ) : <span className="size-4 shrink-0" />}
        {running ? <Spinner size={13} className="shrink-0" /> : <Icon size={13} className={cn("shrink-0", s.kind !== "chat" && "text-accent-2")} />}
        {renaming ? (
          <input autoFocus className="flex-1 min-w-0 bg-bg border border-accent/60 rounded px-1 h-6 text-[13px] outline-none text-fg" value={name} onClick={(e) => e.stopPropagation()}
            onChange={(e) => setName(e.target.value)} onBlur={commit} onKeyDown={(e) => { if (e.key === "Enter") commit(); if (e.key === "Escape") setRenaming(false); }} />
        ) : <span className="flex-1 min-w-0 truncate">{sessionTitle(s)}</span>}
        {s.pinned && !renaming && <Pin size={11} className="text-accent shrink-0 group-hover:hidden" />}
        {!renaming && <span className="text-[11px] text-faint shrink-0 group-hover:hidden">{timeAgo(s.updatedAt)}</span>}
        {!renaming && (
          <div className="relative hidden group-hover:block shrink-0">
            <button className="btn-icon !size-6" onClick={(e) => { e.stopPropagation(); setMenu((v) => !v); }}><MoreHorizontal size={14} /></button>
            <Popover open={menu} onClose={() => setMenu(false)} align="right" className="w-44 p-1">
              {[
                { icon: Pencil, label: t("session.rename"), run: () => { setName(s.title); setRenaming(true); } },
                { icon: s.pinned ? PinOff : Pin, label: s.pinned ? t("session.unpin") : t("session.pin"), run: () => patchSession(s.id, { pinned: !s.pinned }) },
                { icon: s.archived ? ArchiveRestore : Archive, label: s.archived ? t("session.unarchive") : t("session.archive"), run: () => patchSession(s.id, { archived: !s.archived }) },
                { icon: Trash2, label: t("session.delete"), run: () => onDelete(s), danger: true },
              ].map((it) => (
                <button key={it.label} className={cn("w-full flex items-center gap-2 px-2.5 py-1.5 rounded-lg hover:bg-elev-2 text-[13px] text-left", it.danger ? "text-err" : "text-fg")}
                  onClick={(e) => { e.stopPropagation(); setMenu(false); it.run(); }}><it.icon size={13} />{it.label}</button>
              ))}
            </Popover>
          </div>
        )}
      </div>
      {isOpen && kids.map((k) => <SessionRow key={k.id} s={k} depth={depth + 1} byParent={byParent} busy={busy} onDelete={onDelete} collapsed={collapsed} toggle={toggle} />)}
    </>
  );
}

const NAV: { view: View; icon: typeof Boxes; key: string }[] = [
  { view: "models", icon: Boxes, key: "nav.models" },
  { view: "mcp", icon: Plug, key: "nav.mcp" },
  { view: "media", icon: Clapperboard, key: "nav.media" },
  { view: "analytics", icon: BarChart3, key: "nav.analytics" },
  { view: "automations", icon: Timer, key: "nav.automations" },
  { view: "settings", icon: Settings, key: "nav.settings" },
];

export function Sidebar() {
  const t = useT();
  const projects = useData((s) => s.projects);
  const sessions = useData((s) => s.sessions);
  const runs = useData((s) => s.runs);
  const view = useUI((u) => u.view);
  const activeProject = useUI((u) => u.activeProjectId);
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  const [showArchived, setShowArchived] = useState(false);
  const [q, setQ] = useState("");
  const [results, setResults] = useState<[SessionMeta, Message][] | null>(null);
  const [toDelete, setToDelete] = useState<SessionMeta | null>(null);
  const [projMenu, setProjMenu] = useState(false);
  const searchRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!q.trim()) { setResults(null); return; }
    const h = setTimeout(() => api.searchMessages(q.trim()).then((r) => setResults(r ?? [])).catch(() => setResults([])), 200);
    return () => clearTimeout(h);
  }, [q]);

  const busy = useMemo(() => new Set(Object.values(runs).map((r) => r.sessionId)), [runs]);
  const { byParent, byProject } = useMemo(() => {
    const byParent: Record<string, SessionMeta[]> = {};
    const byProject: Record<string, SessionMeta[]> = {};
    const all = Object.values(sessions).filter((s) => showArchived || !s.archived);
    for (const s of all.sort((a, b) => a.createdAt - b.createdAt)) if (s.parentId && sessions[s.parentId]) (byParent[s.parentId] ??= []).push(s);
    for (const s of all) if (!s.parentId || !sessions[s.parentId]) (byProject[s.projectId ?? ""] ??= []).push(s);
    for (const k of Object.keys(byProject)) byProject[k].sort((a, b) => Number(b.pinned) - Number(a.pinned) || b.updatedAt - a.updatedAt);
    return { byParent, byProject };
  }, [sessions, showArchived]);

  const toggle = (id: string) => setCollapsed((c) => ({ ...c, [id]: c[id] !== true }));
  const groups: { id: string; name: string; path?: string; list: SessionMeta[] }[] = [
    ...projects.map((p) => ({ id: p.id, name: p.name, path: p.path, list: byProject[p.id] ?? [] })),
    { id: "", name: t("sidebar.noProject"), list: byProject[""] ?? [] },
  ].filter((g) => g.id === "" ? g.list.length > 0 : true);
  const proj = projects.find((p) => p.id === activeProject);

  return (
    <aside className="h-full flex flex-col bg-panel border-r border-line">
      <div className="p-2 space-y-1.5">
        <button className="btn-primary w-full !h-9 justify-between" onClick={() => newChat()}>
          <span className="flex items-center gap-1.5"><Plus size={15} />{t("sidebar.newChat")}</span><span className="kbd !bg-white/15 !border-white/25 !text-white">{modKey}N</span>
        </button>
        <div className="relative">
          <Search size={13} className="absolute left-2.5 top-1/2 -translate-y-1/2 text-faint" />
          <input ref={searchRef} className="input !h-8 !pl-8 !pr-7" placeholder={t("sidebar.search")} value={q} onChange={(e) => setQ(e.target.value)} />
          {q && <button className="absolute right-2 top-1/2 -translate-y-1/2 text-faint hover:text-fg" onClick={() => setQ("")}><X size={13} /></button>}
        </div>
        <div className="relative">
          <button className="w-full flex items-center gap-2 h-8 px-2 rounded-lg hover:bg-elev-2 text-[13px] text-left" onClick={() => setProjMenu((v) => !v)}>
            <Folder size={14} className="text-accent shrink-0" /><span className="truncate flex-1">{proj?.name ?? t("sidebar.projects")}</span><ChevronRight size={12} className="rotate-90 text-faint" />
          </button>
          <Popover open={projMenu} onClose={() => setProjMenu(false)} className="w-full p-1">
            {projects.map((p) => (
              <button key={p.id} className={cn("w-full flex items-center gap-2 px-2.5 py-1.5 rounded-lg hover:bg-elev-2 text-[13px] text-left", p.id === activeProject && "text-accent")}
                onClick={() => { useUI.getState().setActiveProject(p.id); setProjMenu(false); }}>
                <Folder size={13} /><span className="truncate flex-1">{p.name}</span><span className="text-[11px] text-faint truncate max-w-24">{basename(p.path)}</span>
              </button>
            ))}
            <div className="border-t border-line my-1" />
            <button className="w-full flex items-center gap-2 px-2.5 py-1.5 rounded-lg hover:bg-elev-2 text-[13px] text-left" onClick={() => { setProjMenu(false); openFolder(); }}><FolderOpen size={13} />{t("sidebar.openFolder")}</button>
          </Popover>
        </div>
      </div>

      <div className="flex-1 min-h-0 overflow-y-auto px-2 pb-2">
        {results ? (
          results.length === 0 ? <div className="text-center text-faint text-[13px] py-8">{t("sidebar.noResults")}</div> :
          results.map(([s, m], i) => (
            <button key={s.id + i} className="w-full text-left px-2 py-1.5 rounded-lg hover:bg-elev-2" onClick={() => { useUI.getState().selectSession(s.id); setQ(""); }}>
              <div className="text-[13px] truncate">{sessionTitle(s)}</div>
              <div className="text-[11.5px] text-faint line-clamp-2">{m.parts.map((p) => (p.type === "text" ? p.text : "")).join(" ").slice(0, 160)}</div>
            </button>
          ))
        ) : (
          groups.map((g) => {
            const isCollapsed = collapsed["p:" + g.id] === true;
            return (
              <div key={g.id} className="mb-1.5">
                <div className="group/p flex items-center gap-1 h-7 px-1 text-faint hover:text-fg cursor-pointer" onClick={() => setCollapsed((c) => ({ ...c, ["p:" + g.id]: !isCollapsed }))}>
                  <ChevronRight size={11} className={cn("transition-transform", !isCollapsed && "rotate-90")} />
                  <span className="section-title !text-inherit truncate flex-1" title={g.path}>{g.name}</span>
                  {g.id && <button className="opacity-0 group-hover/p:opacity-100 btn-icon !size-5" title={t("sidebar.newChat")} onClick={(e) => { e.stopPropagation(); useUI.getState().setActiveProject(g.id); newChat({ projectId: g.id }); }}><Plus size={12} /></button>}
                </div>
                {!isCollapsed && (g.list.length === 0 ? <div className="text-[12px] text-faint px-6 py-1">{t("sidebar.empty")}</div> :
                  g.list.map((s) => <SessionRow key={s.id} s={s} depth={0} byParent={byParent} busy={busy} onDelete={setToDelete} collapsed={collapsed} toggle={toggle} />))}
              </div>
            );
          })
        )}
        <button className="mt-1 text-[11.5px] text-faint hover:text-muted px-2" onClick={() => setShowArchived((v) => !v)}>{showArchived ? t("sidebar.hideArchived") : t("sidebar.showArchived")}</button>
      </div>

      <div className="border-t border-line p-1.5 grid grid-cols-6 gap-0.5">
        {NAV.map((n) => (
          <button key={n.view} title={t(n.key)} onClick={() => useUI.getState().setView(view === n.view ? "chat" : n.view)}
            className={cn("h-9 grid place-items-center rounded-lg transition-colors", view === n.view ? "bg-accent/15 text-accent" : "text-muted hover:text-fg hover:bg-elev-2")}>
            <n.icon size={16} />
          </button>
        ))}
      </div>
      <ConfirmDialog open={!!toDelete} danger title={t("session.deleteTitle")} body={toDelete ? t("session.deleteBody", { title: sessionTitle(toDelete) }) : ""} confirmLabel={t("session.delete")}
        onConfirm={() => toDelete && deleteSession(toDelete.id)} onClose={() => setToDelete(null)} />
    </aside>
  );
}
