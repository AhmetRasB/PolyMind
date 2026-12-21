// Gateway access for the coding-agent screens.
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { projectGateway } from "../../lib/reactive/application.ts";
import { useOptionalApplication } from "../../lib/reactive/context.ts";

export type CodingGateway = ReturnType<typeof usePolymindGateway>;

/** Reactive handle on the gateway connection. Must be called in a component body. */
export function usePolymindGateway() {
  const application = useOptionalApplication();
  const projection = application?.gateway ? projectGateway(application.gateway) : undefined;
  const snapshot = () => projection?.read().snapshot;
  return {
    connected: () => snapshot()?.phase === "connected" && Boolean(snapshot()?.client),
    /** True when the server advertises `method` (the UI hides features the server does not have). */
    advertised: (method: string) => {
      const current = snapshot();
      return current ? isGatewayMethodAdvertised(current, method) === true : false;
    },
    call<T>(method: string, params?: unknown): Promise<T> {
      const client = application?.gateway.snapshot.client;
      if (!client) {
        return Promise.reject(new Error("Not connected"));
      }
      return client.request<T>(method, params);
    },
    /** Gateway events (`chat`, `session.message`, `sessions.changed`, ...). Returns the unsubscribe function. */
    onEvent(listener: (event: string, payload: unknown) => void): () => void {
      if (!application) {
        return () => undefined;
      }
      return application.gateway.subscribeEvents((event) => listener(event.event, event.payload));
    },
  };
}

export function errorText(error: unknown): string {
  return formatUiError(error) || String(error);
}

export type ModelChoice = {
  /** `provider/model` */
  ref: string;
  name: string;
  provider: string;
  providerName: string;
  available: boolean;
  free: boolean;
};

type ModelsListPayload = {
  models?: Array<{
    id?: string;
    name?: string;
    provider?: string;
    providerName?: string;
    available?: boolean;
    tags?: string[];
  }>;
};

/** Concrete models from `models.list` (skips the Auto and preset pseudo-entries). */
export async function loadModelChoices(gateway: CodingGateway): Promise<ModelChoice[]> {
  const result = await gateway.call<ModelsListPayload>("models.list");
  const out: ModelChoice[] = [];
  for (const model of result.models ?? []) {
    const provider = model.provider ?? "";
    if (!model.id || !provider || provider === "polymind" || provider === "preset") {
      continue;
    }
    out.push({
      ref: `${provider}/${model.id}`,
      name: model.name || model.id,
      provider,
      providerName: model.providerName || provider,
      available: model.available !== false,
      free: model.tags?.includes("free") === true,
    });
  }
  return out;
}
