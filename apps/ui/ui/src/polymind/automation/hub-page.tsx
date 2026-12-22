// POLYMIND: Settings > Automation. Upstream this route is a config form (commands, hooks, bindings, cron) that Polymind's
// config does not have, so it rendered empty. Here it lists the automation features Polymind does have and opens them:
// scheduled automations (cron jobs), the Workboard, webhook channels and background runs.
import { Show } from "solid-js";
import { SettingsRow, SettingsSection } from "../../components/solid/settings-ui.tsx";
import { formatRelativeTimestamp } from "../../lib/format.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { loadOnce } from "../access/rpc.ts";
import { PageShell } from "../access/ui.tsx";
import { ta, type AutomationStringKey } from "./strings.ts";

type CronStatus = { enabled?: boolean; jobs?: number; nextWakeAtMs?: number };

type HubTarget = "cron" | "workboard" | "channels" | "cloud-workers";

/** One line under "Scheduled automations": how many there are and when the next one runs. */
export function cronSummary(status: CronStatus | null, when: (ms: number) => string): string | null {
  if (!status) {
    return null;
  }
  const jobs = status.jobs ?? 0;
  if (jobs === 0) {
    return ta("hubCronNone");
  }
  const count = jobs === 1 ? ta("hubCronOne") : ta("hubCronCount", { n: jobs });
  return status.nextWakeAtMs ? `${count} · ${ta("hubCronNext", { when: when(status.nextWakeAtMs) })}` : count;
}

export function AutomationHubPage() {
  const app = useApplication();
  const status = loadOnce<CronStatus>("cron.status");
  const open = (route: HubTarget) => app.navigate(route);
  const row = (title: AutomationStringKey, desc: AutomationStringKey, button: AutomationStringKey, route: HubTarget, extra?: () => string | null) => (
    <SettingsRow
      title={ta(title)}
      description={
        <>
          <span>{ta(desc)}</span>
          <Show when={extra?.()}>{(line) => <span class="pm-acc-meta">{line()}</span>}</Show>
        </>
      }
      control={
        <button type="button" class="btn btn--sm" data-testid={`automation-hub-open-${route}`} onClick={() => open(route)}>
          {ta(button)}
        </button>
      }
    />
  );
  return (
    <PageShell
      name="automation"
      method="cron.list"
      intro={ta("hubIntro")}
      error={status.error()}
      onRetry={() => void status.reload()}
      ready={status.data() !== null || status.error() !== null}
    >
      <SettingsSection title={ta("hubCron")}>
        {row("hubCron", "hubCronDesc", "hubOpenCron", "cron", () => cronSummary(status.data(), (ms) => formatRelativeTimestamp(ms)))}
        {row("hubWorkboard", "hubWorkboardDesc", "hubOpenWorkboard", "workboard")}
      </SettingsSection>
      <SettingsSection title={ta("hubWebhooks")}>
        {row("hubWebhooks", "hubWebhooksDesc", "hubOpenChannels", "channels")}
      </SettingsSection>
      <SettingsSection title={ta("hubBackground")}>
        {row("hubBackground", "hubBackgroundDesc", "hubOpenBackground", "cloud-workers")}
      </SettingsSection>
    </PageShell>
  );
}
