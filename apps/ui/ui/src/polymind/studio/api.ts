// POLYMIND: gateway access for the Studio page (`polymind.*` methods).
import { createSignal, onSettled } from "solid-js";
import type { ApplicationGatewaySnapshot } from "../../app/gateway.ts";
import { showServerNotices } from "../../lib/config/config-gateway-operations.ts";
import { useApplication } from "../../lib/reactive/context.ts";
import { localizeServerError, serverCodeText } from "../common/server-errors.ts";
import { ps } from "./i18n.ts";

export const STUDIO_METHODS = ["polymind.studio.capabilities", "polymind.mcp.list"] as const;

/** True when the server advertises the Studio methods (used to gate the sidebar entry and the page). */
export function studioAdvertised(snapshot: Pick<ApplicationGatewaySnapshot, "hello"> | null | undefined): boolean {
  const methods = snapshot?.hello?.features?.methods;
  return Array.isArray(methods) && STUDIO_METHODS.every((m) => methods.includes(m));
}

export type StudioGateway = ReturnType<typeof useStudioGateway>;

export function useStudioGateway() {
  const app = useApplication();
  const [connected, setConnected] = createSignal(app.gateway.snapshot.phase === "connected", {
    ownedWrite: true,
  });
  const [revision, setRevision] = createSignal(0, { ownedWrite: true });
  onSettled(() => {
    const stopSnapshot = app.gateway.subscribe((snapshot) => {
      const now = snapshot.phase === "connected" && Boolean(snapshot.client);
      if (now !== connected()) {
        setConnected(now);
        setRevision((v) => v + 1);
      }
    });
    return stopSnapshot;
  });

  async function call<T = Record<string, unknown>>(
    method: string,
    params: Record<string, unknown> = {},
  ): Promise<T> {
    const client = app.gateway.snapshot.client;
    if (!client) {
      throw new Error(ps("common.disconnected"));
    }
    const res = await client.request<T>(method, params);
    // a changed, removed or replaced tool server says here which approvals are gone
    showServerNotices(res);
    return res;
  }

  /** Subscribe to gateway events for the lifetime of the calling component. */
  function onEvent(handler: (event: string, payload: Record<string, unknown>) => void) {
    onSettled(() =>
      app.gateway.subscribeEvents((frame) => {
        const payload =
          frame.payload && typeof frame.payload === "object"
            ? (frame.payload as Record<string, unknown>)
            : {};
        handler(frame.event, payload);
      }),
    );
  }

  return {
    app,
    call,
    onEvent,
    /** Reactive: true while connected. */
    connected: () => connected(),
    /** Reactive: bumps whenever the connection state flips (re-fetch on reconnect). */
    revision: () => revision(),
  };
}

/** Text of a failed call. Shared detail codes (FILE_NOT_ALLOWED, FILE_TYPE_NOT_OPENABLE, unknown_model with refs, key
 * codes) read in the UI language first, whatever language the server guessed; other errors keep their message. */
export function errorMessage(error: unknown): string {
  const coded = serverCodeText(error);
  if (coded) {
    return coded;
  }
  if (error instanceof Error) {
    return localizeServerError(error.message);
  }
  if (error && typeof error === "object" && "message" in error) {
    return localizeServerError(String((error as { message: unknown }).message));
  }
  return localizeServerError(String(error));
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) {
    return "";
  }
  if (bytes < 1024) {
    return ps("common.bytes", { n: bytes });
  }
  const units = ["KB", "MB", "GB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value >= 100 ? value.toFixed(0) : value.toFixed(1)} ${units[unit]}`;
}

// ---- file previews (images / video / audio) are read through the gateway and shown from blob URLs.

// Each URL counts the tiles showing it: only URLs nobody shows are revoked when the cache is over its size, so a
// long gallery never loses the picture of a tile that is still on screen.
const blobCache = new Map<string, { url: string; refs: number }>();
const blobPending = new Map<string, Promise<string>>();
const BLOB_CACHE_MAX = 40;

function pruneBlobCache(): void {
  for (const [path, entry] of blobCache) {
    if (blobCache.size <= BLOB_CACHE_MAX) {
      return;
    }
    if (entry.refs <= 0) {
      URL.revokeObjectURL(entry.url);
      blobCache.delete(path);
    }
  }
}

async function fetchBlobUrl(gateway: StudioGateway, path: string): Promise<string> {
  const res = await gateway.call<{ mime: string; base64: string }>("polymind.media.read", { path });
  const bin = atob(res.base64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) {
    bytes[i] = bin.charCodeAt(i);
  }
  return URL.createObjectURL(new Blob([bytes], { type: res.mime }));
}

/** Blob URL for a file preview. Call `releaseFileBlobUrl(path)` once the preview is gone. */
export async function loadFileBlobUrl(gateway: StudioGateway, path: string): Promise<string> {
  const hit = blobCache.get(path);
  if (hit) {
    hit.refs += 1;
    return hit.url;
  }
  let pending = blobPending.get(path);
  if (!pending) {
    pending = fetchBlobUrl(gateway, path).finally(() => blobPending.delete(path));
    blobPending.set(path, pending);
  }
  const url = await pending;
  const entry = blobCache.get(path);
  if (entry) {
    entry.refs += 1;
    return entry.url;
  }
  blobCache.set(path, { url, refs: 1 });
  pruneBlobCache();
  return url;
}

export function releaseFileBlobUrl(path: string): void {
  const entry = blobCache.get(path);
  if (entry) {
    entry.refs = Math.max(0, entry.refs - 1);
    pruneBlobCache();
  }
}

export function fileName(path: string): string {
  return path.split(/[\\/]/).findLast(Boolean) ?? path;
}
