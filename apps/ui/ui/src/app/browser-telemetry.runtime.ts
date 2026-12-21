import type { ApplicationGateway } from "./gateway.ts";

/**
 * POLYMIND: upstream OpenClaw ships Grafana Faro / OpenTelemetry browser tracing here
 * (relayed to the gateway). Polymind drops it: this is a no-op stub that keeps the
 * module contract so `browser-telemetry.ts` compiles unchanged.
 */
export function startBrowserTelemetry(_params: {
  gateway: ApplicationGateway;
  basePath: string;
  sampleRate: number;
  appVersion: string | null;
  /** Called once when the Gateway reports that Control UI tracing is off. */
  onTracingOff: () => void;
}): () => void {
  return () => {};
}
