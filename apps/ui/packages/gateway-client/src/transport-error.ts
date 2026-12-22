// POLYMIND: transport errors carry a stable `code`, so a UI can show its own text in any language instead of
// matching the English message. The messages stay the same as before because older callers still compare them.

/** The socket is not open, so the request was never sent. */
export const GATEWAY_NOT_CONNECTED = "GATEWAY_NOT_CONNECTED";
/** The client was stopped while the request was waiting. */
export const GATEWAY_CLIENT_STOPPED = "GATEWAY_CLIENT_STOPPED";
/** The socket closed while the request was waiting. */
export const GATEWAY_CLOSED = "GATEWAY_CLOSED";

export type GatewayTransportErrorCode =
  | typeof GATEWAY_NOT_CONNECTED
  | typeof GATEWAY_CLIENT_STOPPED
  | typeof GATEWAY_CLOSED;

const MESSAGES: Record<GatewayTransportErrorCode, string> = {
  [GATEWAY_NOT_CONNECTED]: "gateway not connected",
  [GATEWAY_CLIENT_STOPPED]: "gateway client stopped",
  [GATEWAY_CLOSED]: "gateway closed",
};

export class GatewayTransportError extends Error {
  readonly code: GatewayTransportErrorCode;
  /** WebSocket close code, only for GATEWAY_CLOSED. */
  readonly closeCode?: number;

  constructor(code: GatewayTransportErrorCode, close?: { code: number; reason: string }) {
    super(close ? `${MESSAGES[code]} (${close.code}): ${close.reason}` : MESSAGES[code]);
    this.name = "GatewayTransportError";
    this.code = code;
    if (close) {
      this.closeCode = close.code;
    }
  }
}

/** The transport code of an error, or null when it is not a gateway transport error. */
export function gatewayTransportErrorCode(error: unknown): GatewayTransportErrorCode | null {
  if (error instanceof GatewayTransportError) {
    return error.code;
  }
  const code = (error as { code?: unknown } | null)?.code;
  return code === GATEWAY_NOT_CONNECTED || code === GATEWAY_CLIENT_STOPPED || code === GATEWAY_CLOSED
    ? code
    : null;
}
