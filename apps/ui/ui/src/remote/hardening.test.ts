// Second-pass regressions: handshake hand-off, gateway handshake deadline, key store races and wipes, relay switch.
import { describe, expect, it } from "vitest";
import { App, DEFAULT_CONFIG } from "./app.ts";
import { GatewaySession, type GatewayStatus } from "./gateway-lite.ts";
import { KeyStore, MemoryKV } from "./key-store.ts";
import { hexToId, runInitiatorHandshake } from "./noise-bridge.ts";
import { RelayConnection } from "./relay-connection.ts";
import { RemoteSocket } from "./remote-socket.ts";
import { makeStack, waitFor } from "./test-stack.ts";

describe("Noise handshake hand-off", () => {
  it("keeps frames that arrive after ACCEPT in `early` until the caller takes over", async () => {
    const stack = await makeStack();
    const t = stack.target();
    const conn = await RelayConnection.open({ proto: stack.proto, url: t.relayWsUrl, deviceId: t.deviceId, ed25519Seed: t.ed25519Seed, wsFactory: (u) => stack.relay.connect(u) });
    const est = await runInitiatorHandshake({ proto: stack.proto, conn, pattern: "IK", localPrivate: t.x25519Private, target: { kind: 0, id: hexToId(t.desktopId) }, remotePub: t.desktopX25519Pub });
    // The fake desktop sends connect.challenge right behind ACCEPT; nobody has installed a handler yet.
    await waitFor(() => est.early.length >= 1);
    const plain = est.session.open(est.early[0]!.payload);
    expect(JSON.parse(new TextDecoder().decode(plain!)).event).toBe("connect.challenge");
    est.session.free();
    conn.close();
  });

  it("remembers why a relay connection closed", async () => {
    const stack = await makeStack();
    const t = stack.target();
    const conn = await RelayConnection.open({ proto: stack.proto, url: t.relayWsUrl, deviceId: t.deviceId, ed25519Seed: t.ed25519Seed, wsFactory: (u) => stack.relay.connect(u) });
    expect(conn.closeInfo).toBeNull();
    conn.close(1000, "bye");
    expect(conn.closed).toBe(true);
    expect(conn.closeInfo).toMatchObject({ kind: "local", code: 1000, reason: "bye" });
  });
});

describe("GatewaySession handshake deadline", () => {
  /** A socket whose gateway text frames never reach the session: the desktop "never sends connect.challenge". */
  class MuteSocket extends RemoteSocket {
    override dispatchEvent(e: Event): boolean {
      return e.type === "message" ? true : super.dispatchEvent(e);
    }
  }

  it("a desktop that never starts the gateway handshake is retried (backoff, timeout), not left on connecting or made fatal", async () => {
    const stack = await makeStack();
    const seen: Array<{ s: GatewayStatus; kind?: string }> = [];
    const g = new GatewaySession({
      makeSocket: () => new MuteSocket({ target: stack.target(), proto: stack.proto, wsFactory: (u) => stack.relay.connect(u) }),
      handshakeTimeoutMs: 120,
      onStatus: (s, d) => seen.push({ s, kind: d.kind }),
    });
    g.start();
    await waitFor(() => seen.some((x) => x.s === "handshaking"));
    await waitFor(() => g.status === "backoff", 3000);
    expect(seen.find((x) => x.s === "backoff")?.kind).toBe("timeout");
    expect(seen.some((x) => x.s === "fatal")).toBe(false);
    g.stop();
    expect(g.status).toBe("idle");
  });

  /** Holds back the desktop's answer to `connect` until `release`, so the test decides when it arrives. */
  class HeldAnswerSocket extends RemoteSocket {
    held: Event | null = null;
    override dispatchEvent(e: Event): boolean {
      if (e.type === "message" && JSON.parse((e as MessageEvent).data as string).type === "res") {
        this.held = e;
        return true;
      }
      return super.dispatchEvent(e);
    }
    release(): void {
      super.dispatchEvent(this.held!);
    }
  }

  // The answer reaches the session after stop(), or just before it (stop() then runs ahead of the session's own reaction).
  it.each(["after", "just before"] as const)("a stopped session never turns ready from a connect answer that arrives late (%s the stop)", async (when) => {
    const stack = await makeStack();
    const seen: GatewayStatus[] = [];
    let readies = 0;
    let socket!: HeldAnswerSocket;
    const g = new GatewaySession({
      makeSocket: () => (socket = new HeldAnswerSocket({ target: stack.target(), proto: stack.proto, wsFactory: (u) => stack.relay.connect(u) })),
      onStatus: (s) => seen.push(s),
      onReady: () => readies++,
    });
    g.start();
    await waitFor(() => socket.held !== null, 15_000);
    expect(g.status).toBe("handshaking");
    expect(JSON.parse((socket.held as MessageEvent).data as string).ok).toBe(true); // it would make the session ready
    if (when === "just before") socket.release();
    g.stop();
    if (when === "after") socket.release();
    // The session reacts to an answer in promise callbacks; all of them have run when the next task starts.
    await new Promise<void>((r) => setTimeout(r, 0));
    expect(readies).toBe(0);
    expect(seen).not.toContain("ready");
    expect(g.status).toBe("idle");
  });
});

describe("KeyStore", () => {
  it("concurrent first uses share one wrap key, so every sealed record stays readable", async () => {
    const kv = new MemoryKV();
    const ks = new KeyStore(kv);
    const a = { ed25519Seed: new Uint8Array(32).fill(1), x25519Private: new Uint8Array(32).fill(2) };
    const b = { ed25519Seed: new Uint8Array(32).fill(3), x25519Private: new Uint8Array(32).fill(4) };
    await Promise.all([ks.saveDeviceKeys("https://r1", a), ks.saveDeviceKeys("https://r2", b)]);
    // A fresh store over the same data (an app restart) must decrypt both.
    const again = new KeyStore(kv);
    expect((await again.loadDeviceKeys("https://r1"))!.ed25519Seed).toEqual(a.ed25519Seed);
    expect((await again.loadDeviceKeys("https://r2"))!.x25519Private).toEqual(b.x25519Private);
  });

  it("forgetting a relay also drops its local activity log and chosen phone name, and nothing of other relays", async () => {
    const kv = new MemoryKV();
    const ks = new KeyStore(kv);
    await ks.setSetting("activity:https://r1", [{ at: 1, kind: "paired" }]);
    await ks.setSetting("phoneName:https://r1", "Pixel");
    await ks.setSetting("activity:https://r2", [{ at: 2, kind: "paired" }]);
    await ks.pinComputer("https://r1", { id: "c", name: "n", x25519Pub: "x", ed25519Pub: "e", pairedAt: 1 });
    await ks.wipeRelay("https://r1");
    expect(await ks.getSetting("activity:https://r1")).toBeUndefined();
    expect(await ks.getSetting("phoneName:https://r1")).toBeUndefined();
    expect(await ks.listComputers("https://r1")).toEqual([]);
    expect(await ks.getSetting("activity:https://r2")).toEqual([{ at: 2, kind: "paired" }]);
  });
});

describe("App relay switch and forget", () => {
  it("switching relays does not carry the old relay's activity over", async () => {
    const kv = new MemoryKV();
    const app = new App(DEFAULT_CONFIG, kv);
    await app.log("paired", "Old relay desktop");
    const other = new KeyStore(kv);
    await other.setSetting("activity:https://relay.example", [{ at: 5, kind: "sign_in" }]);
    app.useRelay("https://relay.example");
    expect(app.activity.find((a) => a.detail === "Old relay desktop")).toBeUndefined();
    await waitFor(() => app.activity.length === 1);
    expect(app.activity[0]!.kind).toBe("sign_in");
    // and the old relay's own log is still there for when the user comes back
    expect((await other.getSetting<unknown[]>(`activity:${new URL(DEFAULT_CONFIG.relayUrl).origin}`))!.length).toBe(1);
  });

  it("forgetting everything clears the in-memory activity too", async () => {
    const app = new App(DEFAULT_CONFIG, new MemoryKV());
    await app.log("paired", "x");
    await app.forgetEverything();
    expect(app.activity).toEqual([]);
  });

  it("abortPairing stops a pairing but keeps a pending link; cancelPairing drops it", () => {
    const app = new App(DEFAULT_CONFIG, new MemoryKV());
    const link = { relayHost: "h", relayOrigin: "https://h", pairIdHex: "00", desktopStaticPub: new Uint8Array(32), psk: new Uint8Array(32) };
    app.set({ pendingLink: link });
    app.abortPairing();
    expect(app.state.pendingLink).toBe(link);
    app.cancelPairing();
    expect(app.state.pendingLink).toBeNull();
  });
});
