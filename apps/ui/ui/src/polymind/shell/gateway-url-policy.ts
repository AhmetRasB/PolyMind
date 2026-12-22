// POLYMIND: a link such as `#gatewayUrl=wss://other.example` must not point the desktop UI at another machine
// (S2-78). Only loopback gateways are taken from the page address; anything else is dropped from the URL and ignored.

const LOOPBACK_HOSTS = new Set(["127.0.0.1", "localhost", "[::1]", "::1"]);

export function isLoopbackGatewayUrl(raw: string): boolean {
  let url: URL;
  try {
    url = new URL(raw.trim());
  } catch {
    return false;
  }
  if (url.protocol !== "ws:" && url.protocol !== "wss:") {
    return false;
  }
  const host = url.hostname.toLowerCase();
  return LOOPBACK_HOSTS.has(host) || host.endsWith(".localhost") || /^127(?:\.\d{1,3}){3}$/u.test(host);
}
