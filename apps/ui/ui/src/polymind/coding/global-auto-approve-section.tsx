// "Auto-approve" block on the Approvals settings page: the default for all chats.
import { Show } from "solid-js";
import { SettingsSectionHeader } from "../../components/solid/settings-ui.tsx";
import { AutoApprovePanel } from "./auto-approve-panel.tsx";
import { pt } from "./i18n.ts";
import { usePolymindGateway } from "./rpc.ts";
import "./coding.css";

export function GlobalAutoApproveSection() {
  const gateway = usePolymindGateway();
  return (
    <Show when={gateway.connected() && gateway.advertised("polymind.autoApprove.set")}>
      <section class="settings-section polymind-approve-global">
        <SettingsSectionHeader title={pt("approve.titleGlobal")} description={pt("approve.description")} />
        <AutoApprovePanel gateway={gateway} />
      </section>
    </Show>
  );
}
