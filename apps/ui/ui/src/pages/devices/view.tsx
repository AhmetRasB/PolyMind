import { Show } from "solid-js";
import { InlineAlert } from "../../components/solid/inline-alert.tsx";
import { SettingsPage, SettingsLoadingSkeleton } from "../../components/solid/settings-ui.tsx";
import { registerDevicesEnglish } from "../../i18n/locales/en-devices.ts";
import "../../styles/devices.css";
import { t, registerEnglishCatalog } from "../../lib/reactive/i18n.ts";
import { DeviceInventory } from "./view-inventory-readiness.tsx";
import { RemoteDevices } from "../../polymind/devices/remote-activity.tsx"; // POLYMIND: remote access
import type { DevicesProps } from "./view.types.ts";

registerEnglishCatalog(registerDevicesEnglish);

export function DevicesView(props: DevicesProps) {
  return (
    <SettingsPage wide={true}>
      {}
      <Show when={props.initialInventoryReady} fallback={<SettingsLoadingSkeleton />}>
        {props.connected && (!props.canManagePairing || !props.canAdmin) ? (
          <InlineAlert tone="info" role="note">
            {t(
              props.roleAllowsAdmin === true
                ? "devices.readOnly.browserPairingRequired"
                : !props.canManagePairing && !props.canAdmin
                  ? "devices.readOnly.pairingAndAdminRequired"
                  : !props.canManagePairing
                    ? "devices.readOnly.pairingRequired"
                    : "devices.readOnly.adminRequired",
            )}
          </InlineAlert>
        ) : undefined}
        {props.devicesError ? (
          <InlineAlert tone="danger" role="alert">
            {props.devicesError}
          </InlineAlert>
        ) : undefined}
        {props.lastError ? (
          <InlineAlert tone="danger" role="alert">
            {props.lastError}
          </InlineAlert>
        ) : undefined}
        {/* POLYMIND: command approvals and device binding are not shown here. Polymind runs commands on this computer
            and asks for approval on its own Approvals page. */}
        <DeviceInventory {...props} />
        <RemoteDevices /> {/* POLYMIND: remote access (paired phones, remote activity) */}
      </Show>
    </SettingsPage>
  );
}
