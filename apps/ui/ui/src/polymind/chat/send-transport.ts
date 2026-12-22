// POLYMIND: how a queued chat send failed on the transport, read from the gateway client's stable error code
// (packages/gateway-client transport-error.ts) and never from its English text, which the UI rewrites for display.
import {
  GATEWAY_CLOSED,
  GATEWAY_NOT_CONNECTED,
  gatewayTransportErrorCode,
} from "@openclaw/gateway-client/browser";

/** The socket was not open: the message never left this device, so it is safe to send again or restore. */
export function sendFailedBeforeTransport(error: unknown): boolean {
  return gatewayTransportErrorCode(error) === GATEWAY_NOT_CONNECTED;
}

/**
 * The connection dropped (not connected, or closed while waiting): the send waits for the reconnect. Errors from
 * other layers (a browser WebSocket error) still say so only in their text.
 */
export function sendLostConnection(error: unknown): boolean {
  const code = gatewayTransportErrorCode(error);
  if (code === GATEWAY_NOT_CONNECTED || code === GATEWAY_CLOSED) {
    return true;
  }
  const message = error instanceof Error ? error.message : typeof error === "string" ? error : "";
  return /websocket|disconnected/iu.test(message);
}
