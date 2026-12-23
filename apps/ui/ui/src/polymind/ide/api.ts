// POLYMIND: gateway access + wire types of the Code view (`polymind.ide.*`, served by crates/pm-ui-server feat_ide.rs).
import { createSignal, onSettled } from "solid-js";
import { useApplication } from "../../lib/reactive/context.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { serverErrorParts, serverErrorText } from "./i18n.ts";

export type Target = { sessionKey?: string; projectId?: string };

export type RootInfo = {
  root: string;
  name: string;
  isGit: boolean;
  branch: string | null;
  sessionKey: string | null;
  projectId: string | null;
  hasCheckpoints: boolean;
};

export type TreeEntry = {
  name: string;
  path: string;
  kind: "directory" | "file";
  size?: number;
  mtimeMs?: number;
  symlink?: boolean;
};

export type FileRead = {
  path: string;
  name: string;
  size: number;
  mtimeMs: number;
  mime: string;
  hash: string;
  kind: "text" | "image" | "binary" | "large";
  eol: "lf" | "crlf";
  bom: boolean;
  readOnly: boolean;
  content?: string;
  base64?: string;
};

export type GitFile = { path: string; status: string; index?: string; worktree?: string; dir?: boolean };
export type GitStatus = { isGit: boolean; branch: string | null; files: GitFile[] };

export type CheckpointRow = {
  id: string;
  number: number;
  label: string | null;
  createdAt: number;
  filesChanged: number;
  messageId: string;
};

export type ChangeFile = {
  path: string;
  status: "added" | "modified" | "deleted";
  diff: string;
  additions: number;
  deletions: number;
};

export type ChangesResult = {
  available: boolean;
  reason?: string | null;
  checkpoints: CheckpointRow[];
  sinceId: string | null;
  files: ChangeFile[];
  git: GitStatus;
  reviewed: Record<string, string>;
};

export type SearchMatch = { path: string; line: number; col: number; text: string };
export type SearchResult = { matches: SearchMatch[]; truncated: boolean; engine: string; files: number };

export type OpenInApp = { id: string; name: string; available: boolean };

export type GitLogCommit = { hash: string; short: string; author: string; dateMs: number; subject: string };

/** The message of a failed call, in the UI language when it is one of the known server errors. */
export function errorText(error: unknown): string {
  return serverErrorText(rawErrorText(error));
}

/** Like errorText, but says whether the text was translated (see serverErrorParts). */
export function errorParts(error: unknown): { text: string; known: boolean } {
  return serverErrorParts(rawErrorText(error));
}

function rawErrorText(error: unknown): string {
  if (error instanceof Error) {
    return error.message;
  }
  if (error && typeof error === "object" && "message" in error) {
    return String((error as { message: unknown }).message);
  }
  return String(error);
}

/** The path of the call does not exist (any more): the server's answer for a missing file or folder. */
export function isGoneError(error: unknown): boolean {
  return /^(path not found in this project|not a folder)$/i.test(rawErrorText(error).trim());
}

/** The gateway error code ("CONFLICT", "TERMINAL_LIMIT", ...) and its details, when the server sent them. */
export function errorCode(error: unknown): { code: string | null; details: Record<string, unknown> | null } {
  const e = error as { code?: unknown; gatewayCode?: unknown; details?: unknown } | null;
  const code = typeof e?.gatewayCode === "string" ? e.gatewayCode : typeof e?.code === "string" ? e.code : null;
  const details = e?.details && typeof e.details === "object" ? (e.details as Record<string, unknown>) : null;
  return { code, details };
}

export type IdeGateway = ReturnType<typeof useIdeGateway>;

export function useIdeGateway() {
  const app = useApplication();
  const [connected, setConnected] = createSignal(app.gateway.snapshot.phase === "connected", { ownedWrite: true });
  const [revision, setRevision] = createSignal(0, { ownedWrite: true });
  onSettled(() =>
    app.gateway.subscribe((snapshot) => {
      const now = snapshot.phase === "connected" && Boolean(snapshot.client);
      if (now !== connected()) {
        setConnected(now);
        setRevision((v) => v + 1);
      }
    }),
  );

  async function call<T = Record<string, unknown>>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    const client = app.gateway.snapshot.client;
    if (!client) {
      throw new Error("Not connected");
    }
    return client.request<T>(method, params);
  }

  /** Subscribes for the lifetime of the calling component. */
  function onEvent(handler: (event: string, payload: Record<string, unknown>) => void) {
    onSettled(() =>
      app.gateway.subscribeEvents((frame) => {
        const payload = frame.payload && typeof frame.payload === "object" ? (frame.payload as Record<string, unknown>) : {};
        handler(frame.event, payload);
      }),
    );
  }

  return {
    app,
    call,
    onEvent,
    connected: () => connected(),
    revision: () => revision(),
    advertised: (method: string) => isGatewayMethodAdvertised(app.gateway.snapshot, method) === true,
  };
}
