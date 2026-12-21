import { useEffect, useState } from "react";
import { PanelLeft, Search } from "lucide-react";
import { api, onAgentEvent } from "@/lib/api";
import { useData } from "@/lib/store/data";
import { useUI } from "@/lib/store/ui";
import { useSettings } from "@/lib/store/settings";
import { cycleMode, newChat } from "@/lib/store/actions";
import { useT } from "@/lib/i18n";
import { Sidebar } from "@/features/sessions";
import { ChatView } from "@/features/chat/ChatView";
import { RightPanel } from "@/features/chat/RightPanel";
import { CommandPalette } from "@/features/palette";
import { TeamDialog } from "@/features/team";
import { Resizer } from "@/components/Resizer";
import { Toasts } from "@/components/Toasts";
import ModelsPage from "@/features/models";
import McpPage from "@/features/mcp";
import MediaPage from "@/features/media";
import AnalyticsPage from "@/features/analytics";
import AutomationsPage from "@/features/automations";
import SettingsPage from "@/features/settings";
import { cn, isMac, modKey, sessionTitle } from "@/lib/utils";

function TitleBar() {
  const t = useT();
  const platform = useUI((u) => u.platform);
  const sidebarOpen = useUI((u) => u.sidebarOpen);
  const sid = useUI((u) => u.activeSessionId);
  const view = useUI((u) => u.view);
  const s = useData((d) => (sid ? d.sessions[sid] : null));
  const mac = platform === "macos" || platform === "darwin" || (platform === "windows" ? false : isMac);
  return (
    <div data-tauri-drag-region className="h-10 shrink-0 flex items-center gap-2 border-b border-line bg-panel select-none drag-region" style={{ paddingLeft: mac ? 78 : 10, paddingRight: 10 }}>
      <button className="btn-icon !size-7 no-drag" title={sidebarOpen ? t("sidebar.collapse") : t("sidebar.expand")} onClick={() => useUI.getState().toggleSidebar()}><PanelLeft size={15} /></button>
      <div data-tauri-drag-region className="flex-1 text-center text-[12px] text-faint truncate pointer-events-none">
        {view === "chat" ? (s ? sessionTitle(s) : "Polymind") : t("nav." + view)}
      </div>
      <button className="no-drag flex items-center gap-2 h-7 px-2.5 rounded-lg bg-elev border border-line text-[12px] text-muted hover:text-fg" onClick={() => useUI.getState().setPalette(true)}>
        <Search size={12} />{t("common.search")}<span className="kbd !h-4">{modKey}K</span>
      </button>
    </div>
  );
}

export default function App() {
  const t = useT();
  const ready = useData((d) => d.ready);
  const [settingsTab, setSettingsTab] = useState<string | undefined>(undefined);
  const { view, sidebarOpen, sidebarWidth, rightOpen, rightWidth, activeSessionId } = useUI();

  useEffect(() => {
    let off: (() => void) | undefined; let dead = false;
    (async () => {
      onAgentEvent((e) => useData.getState().applyEvent(e)).then((u) => { if (dead) u(); else off = u; });
      api.appInfo().then((i) => i?.platform && useUI.getState().setPlatform(i.platform)).catch(() => {});
      await useSettings.getState().load();
      await useData.getState().init();
      const ui = useUI.getState();
      if (!ui.activeSessionId) {
        const first = Object.values(useData.getState().sessions).filter((x) => !x.archived && !x.parentId).sort((a, b) => b.updatedAt - a.updatedAt)[0];
        if (first) ui.selectSession(first.id); else newChat();
      }
    })();
    return () => { dead = true; off?.(); };
  }, []);

  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      const mod = e.ctrlKey || e.metaKey;
      if (!mod) return;
      const key = e.key.toLowerCase();
      if (key === "k") { e.preventDefault(); const u = useUI.getState(); u.setPalette(!u.paletteOpen); }
      else if (key === "n" && !e.shiftKey) { e.preventDefault(); newChat(); }
      else if (key === "b") { e.preventDefault(); useUI.getState().toggleSidebar(); }
      else if (key === "j") { e.preventDefault(); useUI.getState().toggleRight(); }
      else if (key === "," ) { e.preventDefault(); useUI.getState().setView("settings"); }
    };
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, []);
  void cycleMode;

  useEffect(() => {
    const nav = (e: Event) => {
      const d = (e as CustomEvent).detail ?? {};
      if (d.view) useUI.getState().setView(d.view);
      if (d.tab) setSettingsTab(d.tab);
    };
    const open = async (e: Event) => {
      const id = (e as CustomEvent).detail?.sessionId;
      await useData.getState().reloadSessions();
      if (id) { useData.getState().loadMessages(id, true); useUI.getState().selectSession(id); }
    };
    const changed = () => { useSettings.getState().load(); };
    window.addEventListener("polymind:navigate", nav);
    window.addEventListener("polymind:open-session", open);
    window.addEventListener("polymind:settings-changed", changed);
    return () => {
      window.removeEventListener("polymind:navigate", nav);
      window.removeEventListener("polymind:open-session", open);
      window.removeEventListener("polymind:settings-changed", changed);
    };
  }, []);

  const page = view === "models" ? <ModelsPage /> : view === "mcp" ? <McpPage /> : view === "media" ? <MediaPage /> : view === "analytics" ? <AnalyticsPage /> : view === "automations" ? <AutomationsPage /> : view === "settings" ? <SettingsPage initialTab={settingsTab} /> : null;

  return (
    <div className="h-full flex flex-col">
      <TitleBar />
      <div className="flex-1 min-h-0 flex">
        {sidebarOpen && (
          <div className="relative shrink-0" style={{ width: sidebarWidth }}>
            <Sidebar />
            <Resizer side="right" onDrag={(dx) => useUI.getState().setSidebarWidth(useUI.getState().sidebarWidth + dx)} />
          </div>
        )}
        <main className="flex-1 min-w-0 relative bg-bg">
          {!ready ? <div className="h-full grid place-items-center text-muted text-[13px]">{t("common.loading")}</div>
            : page ? <div className="h-full overflow-hidden">{page}</div>
            : activeSessionId ? <ChatView key={activeSessionId} sessionId={activeSessionId} />
            : <div className="h-full grid place-items-center text-muted">{t("sidebar.empty")}</div>}
        </main>
        {rightOpen && view === "chat" && (
          <div className={cn("relative shrink-0")} style={{ width: rightWidth }}>
            <Resizer side="left" onDrag={(dx) => useUI.getState().setRightWidth(useUI.getState().rightWidth - dx)} />
            <RightPanel sessionId={activeSessionId} />
          </div>
        )}
      </div>
      <CommandPalette />
      <TeamDialog />
      <Toasts />
    </div>
  );
}
