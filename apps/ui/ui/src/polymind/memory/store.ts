// POLYMIND: gateway access of the Memory, Search and Import pages (`polymind.memory.*`, `polymind.knowledge.search`,
// `sessions.search`, `webSearch.status`).
import { createSignal, type Setter } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { gatewayRevision, trackGateway } from "../shell/gateway-revision.ts";
import { mt } from "./strings.ts";

/** A signal that may be written from event handlers, timers and effects. */
export function sig<T>(initial: T): [() => T, Setter<T>] {
  const make = createSignal as unknown as (value: T, options: { ownedWrite: boolean }) => [() => T, Setter<T>];
  return make(initial, { ownedWrite: true });
}

export function useMemoryGateway() {
  const app: ApplicationContext = useApplication();
  trackGateway(app);
  const connected = () => {
    gatewayRevision();
    const s = app.gateway.snapshot;
    return s.phase === "connected" && Boolean(s.client);
  };
  /** True once the gateway `hello` lists the method (re-evaluates when it arrives). */
  const advertised = (method: string) => {
    gatewayRevision();
    return isGatewayMethodAdvertised(app.gateway.snapshot, method) === true;
  };
  async function call<T = Record<string, unknown>>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    const client = app.gateway.snapshot.client;
    if (!client) {
      throw new Error(mt("notConnected"));
    }
    return client.request<T>(method, params);
  }
  return { app, call, connected, advertised, revision: gatewayRevision };
}

export type MemoryGateway = ReturnType<typeof useMemoryGateway>;

export function errText(e: unknown): string {
  if (errCode(e) === "unknown_project") {
    return mt("unknownProject");
  }
  const text = formatUiError(e);
  // the gateway client's own English text when the socket is gone
  return /gateway not connected|not connected to the gateway/i.test(text) ? mt("notConnected") : text;
}

/** The gateway's detail code of a failed call (`error.details.code`), when there is one. */
export function errCode(e: unknown): string | null {
  const code = (e as { details?: { code?: unknown } } | null)?.details?.code;
  return typeof code === "string" ? code : null;
}

/** Length as the gateway counts it (characters, not UTF-16 units: an emoji is one). */
export function charCount(text: string): number {
  return Array.from(text).length;
}

/** Saves `content` as a file through the browser. Returns false when the page cannot start a download. */
export function downloadText(filename: string, content: string, mime: string): boolean {
  try {
    const url = URL.createObjectURL(new Blob([content], { type: mime }));
    const a = document.createElement("a");
    a.href = url;
    a.download = filename;
    a.rel = "noopener";
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
    return true;
  } catch {
    return false;
  }
}

export const MEMORY_METHODS = {
  overview: "polymind.memory.overview",
  entries: "polymind.memory.entries",
  add: "polymind.memory.add",
  update: "polymind.memory.update",
  forget: "polymind.memory.forget",
  setDisabled: "polymind.memory.setDisabled",
  setScopeEnabled: "polymind.memory.setScopeEnabled",
  clear: "polymind.memory.clear",
  exportAll: "polymind.memory.export",
  importPreview: "polymind.memory.importPreview",
  importRun: "polymind.memory.import",
} as const;
