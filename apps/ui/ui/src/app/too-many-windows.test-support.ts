// POLYMIND: the real connection screen, mounted for a test (loaded through pages/chat/browser-modules.test-support.ts).
import { createComponent, flush } from "solid-js";
import { GatewayConnectionView } from "../components/solid/gateway-connection-view.tsx";
import { i18n } from "../i18n/index.ts";
import { mountSolid } from "../test-helpers/mount-solid.ts";

export async function openConnectionView(
  locale: string,
  props: Partial<Parameters<typeof GatewayConnectionView>[0]>,
) {
  await i18n.setLocale(locale as never);
  const view = mountSolid(() =>
    createComponent(GatewayConnectionView, {
      kind: "connecting",
      retryPending: false,
      hasFailedAttempt: true,
      onRetry: () => undefined,
      onReload: async () => true,
      ...props,
    }),
  );
  flush();
  return view;
}
