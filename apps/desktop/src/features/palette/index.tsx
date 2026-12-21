import { useEffect } from "react";
import { Command } from "cmdk";
import { Boxes, BarChart3, Clapperboard, Columns2, FolderOpen, Languages, MessageSquare, PanelLeft, PanelRight, Plug, Plus, Repeat, Settings, Sun, Timer, Users, Sparkles } from "lucide-react";
import { useData } from "@/lib/store/data";
import { useUI, type View } from "@/lib/store/ui";
import { useSettings } from "@/lib/store/settings";
import { useLang, useT } from "@/lib/i18n";
import { cycleMode, newChat, newCompare, openFolder, patchSession } from "@/lib/store/actions";
import { sessionTitle, modKey } from "@/lib/utils";

export function CommandPalette() {
  const t = useT();
  const open = useUI((u) => u.paletteOpen);
  const sessions = useData((s) => s.sessions);
  const models = useSettings((s) => s.models);
  const settings = useSettings((s) => s.settings);
  const active = useUI((u) => u.activeSessionId);
  const close = () => useUI.getState().setPalette(false);
  useEffect(() => {
    if (!open) return;
    const k = (e: KeyboardEvent) => { if (e.key === "Escape") close(); };
    window.addEventListener("keydown", k); return () => window.removeEventListener("keydown", k);
  }, [open]);
  if (!open) return null;
  const run = (fn: () => void) => () => { close(); fn(); };
  const views: [View, typeof Boxes, string][] = [["chat", MessageSquare, "nav.chat"], ["models", Boxes, "nav.models"], ["mcp", Plug, "nav.mcp"], ["media", Clapperboard, "nav.media"], ["analytics", BarChart3, "nav.analytics"], ["automations", Timer, "nav.automations"], ["settings", Settings, "nav.settings"]];
  const list = Object.values(sessions).filter((s) => !s.archived).sort((a, b) => b.updatedAt - a.updatedAt).slice(0, 40);
  const cls = "flex items-center gap-2.5 px-3 h-9 rounded-lg cursor-pointer text-[13px] text-fg";
  return (
    <div className="fixed inset-0 z-[70] grid place-items-start justify-center pt-[14vh] bg-black/50 backdrop-blur-[2px] anim-in" onMouseDown={(e) => { if (e.target === e.currentTarget) close(); }}>
      <Command className="w-[min(620px,94vw)] card shadow-2xl shadow-black/60 overflow-hidden" loop>
        <Command.Input autoFocus placeholder={t("palette.placeholder")} className="w-full h-12 px-4 bg-transparent outline-none border-b border-line text-[14px] placeholder:text-faint" />
        <Command.List className="max-h-[52vh] overflow-y-auto p-1.5">
          <Command.Empty className="py-8 text-center text-[13px] text-muted">{t("palette.empty")}</Command.Empty>
          <Command.Group heading={t("palette.actions")}>
            <Command.Item className={cls} onSelect={run(() => newChat())}><Plus size={15} className="text-accent" />{t("palette.newChat")}<span className="ml-auto kbd">{modKey}N</span></Command.Item>
            <Command.Item className={cls} onSelect={run(() => newCompare([]))}><Columns2 size={15} className="text-accent" />{t("palette.newCompare")}</Command.Item>
            <Command.Item className={cls} onSelect={run(() => useUI.getState().setTeamOpen(true))}><Users size={15} className="text-accent" />{t("palette.runTeam")}</Command.Item>
            {active && <Command.Item className={cls} onSelect={run(() => cycleMode(active))}><Repeat size={15} className="text-accent" />{t("palette.toggleMode")}<span className="ml-auto kbd">Shift+Tab</span></Command.Item>}
            <Command.Item className={cls} onSelect={run(() => openFolder())}><FolderOpen size={15} className="text-accent" />{t("palette.openFolder")}</Command.Item>
            <Command.Item className={cls} onSelect={run(() => useUI.getState().toggleSidebar())}><PanelLeft size={15} className="text-accent" />{t("palette.toggleSidebar")}<span className="ml-auto kbd">{modKey}B</span></Command.Item>
            <Command.Item className={cls} onSelect={run(() => useUI.getState().toggleRight())}><PanelRight size={15} className="text-accent" />{t("palette.toggleRight")}<span className="ml-auto kbd">{modKey}J</span></Command.Item>
            <Command.Item className={cls} onSelect={run(() => settings && useSettings.getState().update({ theme: document.documentElement.classList.contains("light") ? "dark" : "light" }))}><Sun size={15} className="text-accent" />{t("palette.toggleTheme")}</Command.Item>
            <Command.Item className={cls} onSelect={run(() => settings && useSettings.getState().update({ language: useLang.getState().lang === "tr" ? "en" : "tr" }))}><Languages size={15} className="text-accent" />{t("palette.language")}</Command.Item>
          </Command.Group>
          <Command.Group heading={t("palette.views")}>
            {views.map(([v, Icon, k]) => <Command.Item key={v} value={"view " + t(k)} className={cls} onSelect={run(() => useUI.getState().setView(v))}><Icon size={15} className="text-muted" />{t(k)}</Command.Item>)}
          </Command.Group>
          <Command.Group heading={t("palette.sessions")}>
            {list.map((s) => <Command.Item key={s.id} value={"chat " + sessionTitle(s) + s.id} className={cls} onSelect={run(() => useUI.getState().selectSession(s.id))}><MessageSquare size={15} className="text-muted" /><span className="truncate">{sessionTitle(s)}</span></Command.Item>)}
          </Command.Group>
          {active && models.length > 0 && (
            <Command.Group heading={t("palette.models")}>
              {models.slice(0, 60).map((m) => (
                <Command.Item key={m.provider + m.id} value={"model " + m.provider + " " + m.displayName} className={cls}
                  onSelect={run(() => patchSession(active, { target: { type: "model", model: `${m.provider}/${m.id}`, fallbacks: [] } }))}>
                  <Sparkles size={15} className="text-muted" /><span className="truncate">{m.displayName}</span><span className="text-[11px] text-faint">{m.provider}</span>{m.free && <span className="badge-free ml-auto">free</span>}
                </Command.Item>
              ))}
            </Command.Group>
          )}
        </Command.List>
      </Command>
    </div>
  );
}
