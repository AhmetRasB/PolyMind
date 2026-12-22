// POLYMIND: Settings > Accounts & models. Providers (free / local / CLI sign-in / paid, BYOK key pools),
// models (defaults, @aliases, catalog with live stats) and routing (preferences, presets).
import { createEffect, createSignal, Match, onSettled, Show, Switch } from "solid-js";
import { HubTabs } from "../../components/solid/hub-tabs.tsx";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { SettingsEmpty, SettingsLoadingSkeleton, SettingsPageHeader, RetryAction, SettingsUnavailable } from "../../components/solid/settings-ui.tsx";
import { SettingsWorkspace } from "../../components/solid/settings-workspace.tsx";
import { useApplication } from "../../lib/reactive/context.ts";
import { registerRouteSubtitlesEnglish } from "../../i18n/locales/en-route-subtitles.ts";
import { registerEnglishCatalog, t } from "../../lib/reactive/i18n.ts";
import { gatewayRevision } from "../shell/gateway-revision.ts";
import { GithubCard } from "./github-card.tsx";
import { UpdateCard } from "./update-card.tsx";
import { ModelsTab } from "./models-tab.tsx";
import { ProvidersTab } from "./providers-tab.tsx";
import { RoutingTab } from "./routing-tab.tsx";
import { advertised, bindApp, clis, loadClis, loadError, METHOD, notice, providers, reloadAll, setNotice } from "./store.ts";
import { ta } from "./strings.ts";
import "./accounts.css";

type Tab = "providers" | "models" | "routing";
const PANEL_ID = "pm-accounts-panel";

export function AccountsPage() {
  registerEnglishCatalog(registerRouteSubtitlesEnglish);
  const app = useApplication();
  bindApp(app);
  // A message from an earlier visit ("Key added.", a failed save) does not belong to this one. Written once the page
  // has settled: a write in the component body itself is not allowed.
  onSettled(() => {
    setNotice(null);
  });
  const [tab, setTab] = createSignal<Tab>("providers");
  // The snapshot is a plain value: reading the revision makes this follow every connect and disconnect.
  const connected = () => (gatewayRevision(), app.gateway.snapshot.phase === "connected");
// Re-run when the gateway `hello` lands: a deep link / reload renders before it arrives.
  createEffect(
    () => advertised(METHOD.providers),
    (ok) => {
      if (ok) {
        void reloadAll();
        if (!clis()) {
          void loadClis().catch(() => undefined);
        }
      }
    },
  );
  return (
    <div class="pm-acc-page">
      <SettingsPageHeader title={t("tabs.accounts")} subtitle={t("subtitles.accounts")} />
      <SettingsWorkspace>
        {/* While the connection is down nothing is advertised (an update restart looks like this): say "connecting". */}
        <Show when={advertised(METHOD.providers)} fallback={<SettingsUnavailable message={connected() ? ta("unavailable") : ta("reconnecting")} />}>
          <p class="pm-acc-setup-link">
            <button class="btn btn--sm" type="button" onClick={() => app.navigate("setup")}>
              {ta("setupGuide")}
            </button>
          </p>
          <GithubCard app={app} />
          <UpdateCard app={app} />
          <div class="pm-acc-tabs">
            <HubTabs<Tab>
              id="pm-accounts"
              active={tab()}
              tabs={[
                { value: "providers", label: ta("tabProviders") },
                { value: "models", label: ta("tabModels") },
                { value: "routing", label: ta("tabRouting") },
              ]}
              ariaLabel={ta("tablist")}
              panelId={PANEL_ID}
              onSelect={(next) => setTab(next)}
            />
          </div>
          <Show when={notice()}>
            {(n) => (
              <InlineAlert tone={n().tone} onDismiss={() => setNotice(null)} dismissLabel={ta("close")}>
                {n().text}
              </InlineAlert>
            )}
          </Show>
          <Show when={loadError()}>
            {(e) => (
              <InlineAlert tone="danger" action={<RetryAction onRetry={() => void reloadAll()} label={ta("retry")} />}>
                {e()}
              </InlineAlert>
            )}
          </Show>
          <div id={PANEL_ID} role="tabpanel">
            <Show when={providers() !== null} fallback={<Show when={!loadError() && connected()} fallback={<SettingsEmpty message={ta("loading")} />}><SettingsLoadingSkeleton rows={6} /></Show>}>
              <Switch>
                <Match when={tab() === "providers"}>
                  <ProvidersTab />
                </Match>
                <Match when={tab() === "models"}>
                  <ModelsTab />
                </Match>
                <Match when={tab() === "routing"}>
                  <RoutingTab />
                </Match>
              </Switch>
            </Show>
          </div>
        </Show>
      </SettingsWorkspace>
    </div>
  );
}
