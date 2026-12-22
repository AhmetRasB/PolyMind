// POLYMIND: Devices page additions for remote access: the paired phones (scope, "via relay" badge, online) and the
// "Remote activity" list from the desktop's audit log (connections, approvals, refused requests) with filters.
// Mounted once from pages/devices/view.tsx. Shows nothing when this build has no remote access or nothing happened yet.
import { createMemo, createSignal, For, onSettled, Show } from "solid-js";
import { SettingsEmpty, SettingsSection, SettingsStatus } from "../../components/solid/settings-ui.tsx";
import { formatRelativeTimestamp } from "../../lib/format.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { AUDIT_FILTERS, type AuditFilter, distinctDeviceNames, filterAudit } from "../access/remote-logic.ts";
import {
  refreshAllIfStale,
  remoteAudit,
  remoteAuditHasMore,
  remoteAvailable,
  remoteDevices,
  remoteStatus,
  refreshAudit,
  startRemoteStore,
} from "../access/remote-store.ts";
import { auditEventText, dateText, dayText, rs, type RemoteStringKey } from "../access/remote-strings.ts";
import { scopeLabel } from "../access/remote-ui.tsx";
import "../access/access.css";
import "../access/remote.css";

/** The `datetime` of an audit row; a time outside the Date range would make `toISOString` throw and take the list down. */
function isoTime(ms: number): string | undefined {
  const d = new Date(ms);
  return Number.isFinite(d.getTime()) ? d.toISOString() : undefined;
}

const FILTER_LABEL: Record<AuditFilter, RemoteStringKey> = {
  all: "devFilterAll",
  connections: "devFilterConnections",
  approvals: "devFilterApprovals",
  denied: "devFilterDenied",
  changes: "devFilterChanges",
};

export function RemoteDevices() {
  const app = useApplication();
  startRemoteStore(app);
  onSettled(() => {
    void refreshAllIfStale();
  });
  const [filter, setFilter] = createSignal<AuditFilter>("all");
  const [picked, setDevice] = createSignal("");
  // One audit read at a time: a second click on Reload or "Load more" while one runs would only repeat it.
  // A plain flag guards it: two clicks in the same tick both read `auditBusy()` before its write lands.
  const [auditBusy, setAuditBusy] = createSignal(false);
  let auditLoading = false;
  async function loadAudit(older: boolean) {
    if (auditLoading) {
      return;
    }
    auditLoading = true;
    setAuditBusy(true);
    try {
      await refreshAudit(older);
    } finally {
      auditLoading = false;
      setAuditBusy(false);
    }
  }
  // No phone is online while the link to the relay is down, whatever the last list said.
  const linkUp = () => {
    const st = remoteStatus();
    return st?.enabled === true && st.link === "connected";
  };
  // A phone removed while it was picked leaves no option to show; fall back to all phones instead of an empty list
  // whose selector already reads "All phones".
  const device = createMemo(() => {
    const id = picked();
    return id && remoteDevices().some((d) => d.id === id) ? id : "";
  });
  const shown = createMemo(() => filterAudit(remoteAudit(), filter(), device() || null));
  const visible = () => remoteAvailable() && (remoteStatus()?.signedIn === true || remoteDevices().length > 0 || remoteAudit().length > 0);
  // Phones with the same name get their pairing day; a row shows the phone's current name (after a rename too), and the
  // name stored with the row only when the phone is gone.
  const names = createMemo(() => distinctDeviceNames(remoteDevices(), dayText));
  const nameOf = (id: string | null, stored: string | null) => (id ? names().get(id) : undefined) ?? stored ?? rs("devUnknownPhone");

  return (
    <Show when={visible()}>
      <div class="pm-rm-devices" data-testid="remote-devices">
        <SettingsSection
          title={rs("devPhonesTitle")}
          description={rs("devPhonesDesc")}
          actions={
            <button type="button" class="btn btn--sm" onClick={() => app.navigate("access")}>
              {rs("devManage")}
            </button>
          }
        >
          <Show when={remoteDevices().length > 0} fallback={<SettingsEmpty message={rs("devNoPhones")} />}>
            <For each={remoteDevices()} keyed={(d) => d.id}>
              {(d) => (
                <div class="pm-rm-devrow" data-testid="remote-device-row">
                  <div class="pm-rm-phone__head">
                    <span class="pm-rm-phone__name">{nameOf(d().id, d().name)}</span>
                    <span class="pm-acc-chip" data-testid="remote-via-relay">
                      {rs("devViaRelay")}
                    </span>
                    <span class="pm-acc-chip">{scopeLabel(d().scope)}</span>
                    <Show when={d().approveDangerous}>
                      <span class="pm-rm-badge pm-rm-badge--warn">{rs("dangerousBadge")}</span>
                    </Show>
                  </div>
                  <div class="pm-rm-devrow__status">
                    <SettingsStatus kind={d().online && linkUp() ? "ok" : "muted"} label={d().online && linkUp() ? rs("phoneOnline") : d().lastSeenMs ? rs("phoneLastSeen", { t: formatRelativeTimestamp(d().lastSeenMs) }) : rs("phoneNeverSeen")} />
                  </div>
                </div>
              )}
            </For>
          </Show>
        </SettingsSection>

        <SettingsSection
          title={rs("devActivityTitle")}
          description={rs("devActivityDesc")}
          actions={
            <button type="button" class="btn btn--sm" disabled={auditBusy()} onClick={() => void loadAudit(false)}>
              {rs("reload")}
            </button>
          }
        >
          <div class="pm-rm-filters" role="group" aria-label={rs("devActivityTitle")}>
            <For each={AUDIT_FILTERS}>
              {(f) => (
                <button type="button" class="pm-rm-filter" aria-pressed={filter() === f ? "true" : "false"} onClick={() => setFilter(f)}>
                  {rs(FILTER_LABEL[f])}
                </button>
              )}
            </For>
            <label class="pm-rm-filters__device">
              <span class="pm-acc-hint">{rs("devFilterDevice")}</span>
              <select class="input pm-rm-select" aria-label={rs("devFilterDevice")} value={device()} onChange={(e) => setDevice(e.currentTarget.value)}>
                <option value="">{rs("devFilterAllDevices")}</option>
                <For each={remoteDevices()} keyed={(d) => d.id}>
                  {(d) => <option value={d().id}>{nameOf(d().id, d().name)}</option>}
                </For>
              </select>
            </label>
          </div>
          <Show
            when={shown().length > 0}
            fallback={<SettingsEmpty message={remoteAudit().length === 0 ? rs("devActivityNone") : rs("devActivityNoMatch")} />}
          >
            <ul class="pm-rm-audit" data-testid="remote-audit">
              <For each={shown()} keyed={(e) => e.id}>
                {(e) => (
                  <li class="pm-rm-audit__row" data-event={e().event}>
                    <time class="pm-rm-audit__time" datetime={isoTime(e().tsMs)}>
                      {dateText(e().tsMs, "short")}
                    </time>
                    <span class="pm-rm-audit__what">
                      <strong>{nameOf(e().deviceId, e().deviceName)}</strong> {auditEventText(e().event, e().method)}
                    </span>
                  </li>
                )}
              </For>
            </ul>
          </Show>
          <Show when={remoteAuditHasMore()}>
            <div class="pm-rm-more">
              <button type="button" class="btn btn--sm" disabled={auditBusy()} aria-busy={auditBusy() ? "true" : undefined} onClick={() => void loadAudit(true)}>
                {rs("devLoadMore")}
              </button>
            </div>
          </Show>
        </SettingsSection>
      </div>
    </Show>
  );
}
