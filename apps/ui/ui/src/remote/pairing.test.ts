import { describe, expect, it } from "vitest";
import { PairError, pairPhone, parsePairingLink, parsePairingStatus, takeFragmentFromLocation, type PairProgress } from "./pairing.ts";
import { RemoteSocket } from "./remote-socket.ts";
import { b64u, toHex } from "./proto.ts";
import type { RelayClient } from "./relay-client.ts";
import { makeStack, waitFor } from "./test-stack.ts";

function link(stack: Awaited<ReturnType<typeof makeStack>>, over: { pub?: Uint8Array; psk?: Uint8Array } = {}) {
  const pairId = crypto.getRandomValues(new Uint8Array(16));
  const psk = crypto.getRandomValues(new Uint8Array(32));
  const url = `https://app.example.org/p#relay.example.org.${b64u(pairId)}.${b64u(over.pub ?? stack.desktopX)}.${b64u(over.psk ?? psk)}`;
  stack.desktop.offers.set(toHex(pairId), { pairId: toHex(pairId), pattern: "XXpsk3", psk });
  return { url, pairIdHex: toHex(pairId), pairId, psk };
}

function fakeClient(stack: Awaited<ReturnType<typeof makeStack>>, pairIdHex: string) {
  return {
    lookupOffer: async () => ({
      pair_id: pairIdHex,
      expires_at: 0,
      desktop_device_id: stack.desktopId,
      desktop_name: "Test desktop",
      desktop_ed25519_pub: b64u(stack.desktopEd),
      desktop_x25519_pub: b64u(stack.desktopX),
    }),
  } as unknown as RelayClient;
}

describe("pairing link", () => {
  it("parses a good link and rejects malformed ones (strict Rust parser)", async () => {
    const stack = await makeStack({ pairing: true });
    const l = link(stack);
    const p = parsePairingLink(stack.proto, l.url);
    expect(p.relayHost).toBe("relay.example.org");
    expect(p.relayOrigin).toBe("https://relay.example.org");
    expect(p.pairIdHex).toBe(l.pairIdHex);
    expect(parsePairingLink(stack.proto, "#" + l.url.split("#")[1]).pairIdHex).toBe(l.pairIdHex);
    for (const bad of ["", "https://app.example.org/p#", "https://app.example.org/p#a.b.c.d", l.url.replace("relay.example.org", "bad host"), l.url.slice(0, -2)]) {
      expect(() => parsePairingLink(stack.proto, bad)).toThrow(/PAIRING_BAD_URL/);
    }
    expect(parsePairingLink(stack.proto, l.url.replace("https://app.example.org/p#relay.example.org", "http://localhost:1/p#localhost:8100")).relayOrigin).toBe("http://localhost:8100");
    expect(() => parsePairingLink(stack.proto, l.url.replace("https://", "http://"))).toThrow(/PAIRING_BAD_URL/);
  });

  it("removes the fragment from the address bar and history after reading it", () => {
    const calls: unknown[][] = [];
    const loc = { pathname: "/p", hash: "#secret.fragment" } as unknown as Location;
    const hist = { replaceState: (...a: unknown[]) => calls.push(a) } as unknown as History;
    expect(takeFragmentFromLocation(loc, hist)).toBe("#secret.fragment");
    expect(calls).toEqual([[null, "", "/"]]);
    expect(takeFragmentFromLocation({ pathname: "/", hash: "#x" } as Location, hist)).toBeNull();
  });
});

describe("parsePairingStatus (the desktop's sealed JSON, pm-remote)", () => {
  const enc = (v: unknown) => new TextEncoder().encode(JSON.stringify(v));
  it("reads approved, denied, cancelled and the waiting keep-alive", () => {
    for (const status of ["approved", "denied", "cancelled", "waiting"] as const) expect(parsePairingStatus(enc({ polymind: "pairing", status, deviceId: "x" }))).toBe(status);
  });
  it("anything else is not a pairing status (gateway frame fallback: counts as approved)", () => {
    expect(parsePairingStatus(enc({ type: "event", event: "connect.challenge" }))).toBeNull();
    expect(parsePairingStatus(enc({ polymind: "pairing", status: "mystery" }))).toBeNull();
    expect(parsePairingStatus(new Uint8Array([1, 2, 3]))).toBeNull();
  });
});

describe("pairPhone", () => {
  it("QR path: XXpsk3, desktop approves, the phone pins the desktop and an IK session then works", async () => {
    const stack = await makeStack({ pairing: true });
    const l = link(stack);
    let desktopSas = "";
    stack.desktop.o.onPairRequest = async (i) => ((desktopSas = i.sas), true);
    const progress: PairProgress[] = [];
    const pinned = await pairPhone({
      proto: stack.proto,
      client: fakeClient(stack, l.pairIdHex),
      identity: stack.identity,
      origin: "http://relay.test",
      input: { kind: "link", link: parsePairingLink(stack.proto, l.url) },
      onProgress: (p) => progress.push(p),
      wsFactory: (u) => stack.relay.connect(u),
    });
    expect(pinned.id).toBe(stack.desktopId);
    expect(pinned.x25519Pub).toBe(b64u(stack.desktopX));
    expect(progress.map((p) => p.step)).toEqual(["lookup", "connecting", "handshake", "confirm", "approved"]);
    expect(progress.find((p) => p.step === "confirm")!.sas).toBe(desktopSas);
    expect(desktopSas).toMatch(/^\d{6}$/);
    expect(stack.desktop.offers.size).toBe(0); // offers are single use

    const s = new RemoteSocket({ target: stack.target(), proto: stack.proto, wsFactory: (u) => stack.relay.connect(u) });
    const msgs: string[] = [];
    s.addEventListener("message", (e) => msgs.push((e as MessageEvent).data));
    await waitFor(() => msgs.length > 0);
    expect(JSON.parse(msgs[0]!).event).toBe("connect.challenge");
    s.close();
  });

  it("short-code path: XX, both sides show the same 6-digit comparison number", async () => {
    const stack = await makeStack({ pairing: true });
    const pairId = crypto.getRandomValues(new Uint8Array(16));
    stack.desktop.offers.set(toHex(pairId), { pairId: toHex(pairId), pattern: "XX" });
    let desktopSas = "";
    stack.desktop.o.onPairRequest = async (i) => ((desktopSas = i.sas), true);
    const progress: PairProgress[] = [];
    const pinned = await pairPhone({
      proto: stack.proto,
      client: fakeClient(stack, toHex(pairId)),
      identity: stack.identity,
      origin: "http://relay.test",
      input: { kind: "code", code: "ABCDEFGHJK" },
      onProgress: (p) => progress.push(p),
      wsFactory: (u) => stack.relay.connect(u),
    });
    expect(pinned.id).toBe(stack.desktopId);
    const phoneSas = progress.find((p) => p.step === "confirm")!.sas!;
    expect(phoneSas).toMatch(/^\d{6}$/);
    expect(phoneSas).toBe(desktopSas);
  });

  it("the desktop user declines: PAIR_DENIED and nothing is pinned", async () => {
    const stack = await makeStack({ pairing: true });
    const l = link(stack);
    stack.desktop.o.onPairRequest = async () => false;
    await expect(
      pairPhone({ proto: stack.proto, client: fakeClient(stack, l.pairIdHex), identity: stack.identity, origin: "http://relay.test", input: { kind: "link", link: parsePairingLink(stack.proto, l.url) }, wsFactory: (u) => stack.relay.connect(u) }),
    ).rejects.toMatchObject({ code: "PAIR_DENIED" });
    expect(stack.desktop.knownPhones.size).toBe(0);
  });

  it("a link whose desktop key differs from the relay's record is refused before any handshake", async () => {
    const stack = await makeStack({ pairing: true });
    const other = stack.proto.Keypair.generate().publicKey();
    const l = link(stack, { pub: other });
    await expect(
      pairPhone({ proto: stack.proto, client: fakeClient(stack, l.pairIdHex), identity: stack.identity, origin: "http://relay.test", input: { kind: "link", link: parsePairingLink(stack.proto, l.url) }, wsFactory: (u) => stack.relay.connect(u) }),
    ).rejects.toMatchObject({ code: "KEY_MISMATCH" });
    expect(stack.relay.seen.filter((x) => x.type === 0x10).length).toBe(0);
  });

  it("a wrong psk fails the handshake and pins nothing", async () => {
    const stack = await makeStack({ pairing: true });
    const l = link(stack, { psk: crypto.getRandomValues(new Uint8Array(32)) });
    stack.desktop.o.onPairRequest = async () => true;
    const err = await pairPhone({ proto: stack.proto, client: fakeClient(stack, l.pairIdHex), identity: stack.identity, origin: "http://relay.test", input: { kind: "link", link: parsePairingLink(stack.proto, l.url) }, wsFactory: (u) => stack.relay.connect(u) }).catch((e) => e);
    expect(err).toBeInstanceOf(PairError);
    expect(stack.desktop.knownPhones.size).toBe(0);
  });

  it("a pairing cancelled while the offer lookup runs never opens a relay connection", async () => {
    const stack = await makeStack({ pairing: true });
    const l = link(stack);
    const abort = new AbortController();
    const base = fakeClient(stack, l.pairIdHex);
    const client = { lookupOffer: async () => (abort.abort(), base.lookupOffer({ pair_id: l.pairIdHex })) } as unknown as RelayClient;
    let opened = 0;
    const err = await pairPhone({ proto: stack.proto, client, identity: stack.identity, origin: "http://relay.test", input: { kind: "link", link: parsePairingLink(stack.proto, l.url) }, signal: abort.signal, wsFactory: (u) => (opened++, stack.relay.connect(u)) }).catch((e) => e);
    expect(err).toMatchObject({ code: "PAIR_ABORTED" });
    expect(opened).toBe(0);
    expect(stack.desktop.knownPhones.size).toBe(0);
  });

  it("an offer that is gone (single use already spent) fails with a close, not a hang", async () => {
    const stack = await makeStack({ pairing: true });
    const l = link(stack);
    stack.desktop.offers.clear();
    const err = await pairPhone({ proto: stack.proto, client: fakeClient(stack, l.pairIdHex), identity: stack.identity, origin: "http://relay.test", input: { kind: "link", link: parsePairingLink(stack.proto, l.url) }, wsFactory: (u) => stack.relay.connect(u) }).catch((e) => e);
    expect(err).toBeInstanceOf(PairError);
  });
});
