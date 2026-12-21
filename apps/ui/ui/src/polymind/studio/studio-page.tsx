// POLYMIND: Studio page. Tools (MCP), Media, Library (knowledge + memory), Documents.
import { createSignal, Match, onSettled, Show, Switch } from "solid-js";
import { ShellLayoutBoundary } from "../../app/shell-layout-traits-solid.tsx";
import { HubPageHeader } from "../../components/solid/hub-page-header.tsx";
import { HubTabs } from "../../components/solid/hub-tabs.tsx";
import { SettingsPage } from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { useStudioGateway } from "./api.ts";
import { DocumentsPanel } from "./documents-panel.tsx";
import { ps } from "./i18n.ts";
import { LibraryPanel } from "./library-panel.tsx";
import { MediaPanel } from "./media-panel.tsx";
import { McpPanel } from "./mcp-panel.tsx";
import { Unavailable } from "./ui.tsx";
import "../../styles/config.css";
import "../../styles/sessions.css";
import "./studio.css";

type Tab = "tools" | "media" | "library" | "documents";
const TABS: readonly Tab[] = ["tools", "media", "library", "documents"];

function initialTab(): Tab {
  try {
    const q = new URLSearchParams(window.location.search).get("tab");
    return TABS.includes(q as Tab) ? (q as Tab) : "tools";
  } catch {
    return "tools";
  }
}

export function StudioPage() {
  const gateway = useStudioGateway();
  const [tab, setTab] = createSignal<Tab>(initialTab());
  // In-app links to /studio?tab=library change the address without remounting this page: follow the ?tab= value.
  let lastQuery = initialTab();
  onSettled(() => {
    const timer = setInterval(() => {
      const q = initialTab();
      if (q !== lastQuery) {
        lastQuery = q;
        setTab(q);
      }
    }, 250);
    return () => clearInterval(timer);
  });
  const select = (next: Tab) => {
    lastQuery = next;
    setTab(next);
    try {
      const url = new URL(window.location.href);
      url.searchParams.set("tab", next);
      window.history.replaceState(window.history.state, "", url);
    } catch {
      // history is best effort
    }
  };
  return (
    <ShellLayoutBoundary traits={{ settingsPage: true, settingsWide: true, settingsWorkspace: true }}>
      <HubPageHeader active="studio" title={ps("title")} subtitle={ps("subtitle")} wide />
      <SettingsWorkspace id="studio-panel">
        <SettingsPage wide>
          <div class="studio-tabs">
            <HubTabs<Tab>
              id="studio"
              variant="sub"
              active={tab()}
              ariaLabel={ps("nav.aria")}
              panelId="studio-panel"
              tabs={TABS.map((value) => ({ value, label: ps(`tabs.${value}`) }))}
              onSelect={select}
            />
          </div>
          <Show when={gateway.connected()} fallback={<Unavailable />}>
            <Switch>
              <Match when={tab() === "tools"}>
                <McpPanel gateway={gateway} />
              </Match>
              <Match when={tab() === "media"}>
                <MediaPanel gateway={gateway} />
              </Match>
              <Match when={tab() === "library"}>
                <LibraryPanel gateway={gateway} />
              </Match>
              <Match when={tab() === "documents"}>
                <DocumentsPanel gateway={gateway} />
              </Match>
            </Switch>
          </Show>
        </SettingsPage>
      </SettingsWorkspace>
    </ShellLayoutBoundary>
  );
}
