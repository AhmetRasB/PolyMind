import { describe, expect, it } from "vitest";
import { RemoteSocket } from "./remote-socket.ts";
import { GatewaySession, GatewayRequestError, type GatewayStatus } from "./gateway-lite.ts";
import { Backoff } from "./reconnect.ts";
import { makeStack, sleep, waitFor } from "./test-stack.ts";
import type { MemoryRelay } from "../../remote-dev/memory-relay.ts";

function open(stack: Awaited<ReturnType<typeof makeStack>>, extra: Partial<ConstructorParameters<typeof RemoteSocket>[0]> = {}) {
  const s = new RemoteSocket({ target: stack.target(), proto: stack.proto, wsFactory: (u) => stack.relay.connect(u), ...extra });
  const msgs: string[] = [];
  const closes: Array<{ code: number; reason: string }> = [];
  s.addEventListener("message", (e) => msgs.push((e as MessageEvent).data));
  s.addEventListener("close", (e) => closes.push({ code: (e as CloseEvent).code, reason: (e as CloseEvent).reason }));
  return { s, msgs, closes };
}

describe("RemoteSocket over relay + Noise IK", () => {
  it("opens, receives the gateway challenge, round-trips a request and chunks a big message", async () => {
    const stack = await makeStack();
    const { s, msgs } = open(stack);
    await waitFor(() => s.readyState === 1);
    await waitFor(() => msgs.length >= 1);
    expect(JSON.parse(msgs[0]!).event).toBe("connect.challenge");
    s.send(JSON.stringify({ type: "req", id: "1", method: "connect", params: {} }));
    await waitFor(() => msgs.length >= 2);
    expect(JSON.parse(msgs[1]!).payload.type).toBe("hello-ok");

    // 300 KB request (5+ chunks) and a ~300 KB answer (the stub echoes the message back)
    const big = "x".repeat(300_000);
    s.send(JSON.stringify({ type: "req", id: "2", method: "chat.send", params: { sessionKey: "agent:main:main", message: big, idempotencyKey: "r1" } }));
    await waitFor(() => msgs.some((m) => m.includes('"state":"final"')), 8000);
    const final = JSON.parse(msgs.find((m) => m.includes('"state":"final"'))!);
    expect(final.payload.message.content[0].text.length).toBeGreaterThan(300_000);
    s.close();
    await waitFor(() => s.readyState === 3);
  });

  it("refuses to send while connecting, like a browser WebSocket", async () => {
    const stack = await makeStack();
    const { s } = open(stack);
    expect(() => s.send("x")).toThrow(/connecting/);
    s.close();
  });

  it("closes as 'revoked' (fatal) when the relay revokes the phone", async () => {
    const stack = await makeStack();
    const { s, closes } = open(stack);
    await waitFor(() => s.readyState === 1);
    stack.relay.revoke(stack.identity.deviceId);
    await waitFor(() => closes.length === 1);
    expect(closes[0]!.code).toBe(4004);
    expect(s.closeKind).toBe("revoked");
  });

  it("a revoked phone is refused at connect time", async () => {
    const stack = await makeStack();
    stack.relay.revoke(stack.identity.deviceId);
    const { s, closes } = open(stack);
    await waitFor(() => closes.length === 1);
    expect(s.closeKind).toBe("revoked");
  });

  it("an unknown phone key is refused by the desktop (CLOSE UNAUTHORIZED)", async () => {
    const stack = await makeStack();
    stack.desktop.knownPhones.clear();
    const { s, closes } = open(stack);
    await waitFor(() => closes.length === 1);
    expect(s.closeKind).toBe("unauthorized");
  });

  it("an offline desktop gives 'offline' (retry later)", async () => {
    const stack = await makeStack();
    stack.desktop.close();
    await sleep(20);
    const { s, closes } = open(stack);
    await waitFor(() => closes.length === 1);
    expect(s.closeKind).toBe("offline");
  });

  it("answers relay PINGs with the same payload and detects a dead relay via probe()", async () => {
    const stack = await makeStack();
    const { s } = open(stack);
    await waitFor(() => s.readyState === 1);
    stack.relay.sendPing(new Uint8Array([9, 9]));
    await waitFor(() => stack.relay.seen.some((x) => x.from === "phone" && x.type === 0x21));
    expect(await s.probe()).toBe(true);
  });

  it("probe() fails and closes the socket when the relay stops answering", async () => {
    const stack = await makeStack();
    const { s, closes } = open(stack);
    await waitFor(() => s.readyState === 1);
    stack.relay.swallowPongs = true;
    const ok = await (s as unknown as { conn: { probe(ms: number): Promise<boolean> } }).conn.probe(80);
    expect(ok).toBe(false);
    await waitFor(() => closes.length === 1);
    expect(s.closeKind).toBe("network");
  });

  it("closes with 1013 when the send queue overflows (the UI then resyncs)", async () => {
    const stack = await makeStack();
    const { s, closes } = open(stack, { queueLimit: 10_000 });
    await waitFor(() => s.readyState === 1);
    for (let i = 0; i < 60; i++) s.send("a".repeat(100)); // use up the burst allowance
    for (let i = 0; i < 4; i++) s.send("b".repeat(8_000));
    await waitFor(() => closes.length === 1);
    expect(closes[0]!.code).toBe(1013);
    expect(s.closeKind).toBe("overloaded");
  });

  it("rejects a message above the 8 MiB remote cap with 1009", async () => {
    const stack = await makeStack();
    const { s, closes } = open(stack, { maxMessage: 2000 });
    await waitFor(() => s.readyState === 1);
    s.send("z".repeat(3000));
    await waitFor(() => closes.length === 1);
    expect(closes[0]!.code).toBe(1009);
  });

  it("a tampered ciphertext kills the session (CLOSE PROTOCOL) instead of being skipped", async () => {
    const stack = await makeStack();
    const { s, closes } = open(stack);
    await waitFor(() => s.readyState === 1);
    // flip one ciphertext byte of the next DATA frame going to the phone
    const origConnect = stack.relay.connect.bind(stack.relay);
    void origConnect;
    const sock = (s as unknown as { conn: { ws: { onmessage: (e: { data: ArrayBuffer }) => void } } }).conn.ws;
    const real = sock.onmessage;
    sock.onmessage = (ev) => {
      const b = new Uint8Array(ev.data.slice(0));
      if (b[1] === 0x12) b[b.length - 1]! ^= 1;
      real({ data: b.buffer });
    };
    s.send(JSON.stringify({ type: "req", id: "7", method: "sessions.list", params: {} }));
    await waitFor(() => closes.length === 1);
    expect(closes[0]!.code).toBe(4400);
    expect(s.closeKind).toBe("protocol");
    await waitFor(() => stack.relay.seen.some((x) => x.from === "phone" && x.type === 0x13));
  });
});

describe("GatewaySession (reconnect, resync, approvals)", () => {
  async function session(stack: Awaited<ReturnType<typeof makeStack>>, over: Partial<ConstructorParameters<typeof GatewaySession>[0]> = {}) {
    const status: GatewayStatus[] = [];
    const events: Array<{ e: string; p: unknown }> = [];
    const ready: boolean[] = [];
    const g = new GatewaySession({
      makeSocket: () => new RemoteSocket({ target: stack.target(), proto: stack.proto, wsFactory: (u) => stack.relay.connect(u) }),
      onStatus: (s) => status.push(s),
      onEvent: (e, p) => events.push({ e, p }),
      onReady: (_h, re) => ready.push(re),
      ...over,
    });
    (g.driver as unknown as { backoff: Backoff }).backoff.attempt = 0;
    return { g, status, events, ready };
  }

  it("connects, lists history, and reconnects with a resync after the relay drops the phone socket", async () => {
    const stack = await makeStack();
    const { g, status, ready } = await session(stack);
    g.start();
    await waitFor(() => g.status === "ready");
    expect(g.hello!.mainSessionKey).toBe("agent:main:main");
    const h = await g.request<{ messages: unknown[] }>("chat.history", { sessionKey: "agent:main:main" });
    expect(h.messages).toEqual([]);
    stack.relay.killAllSockets(1001, "GOING_AWAY", "phone");
    await waitFor(() => status.includes("backoff"), 3000);
    await waitFor(() => ready.length === 2, 5000); // 1 s backoff, then a fresh IK handshake and hello-ok
    expect(ready).toEqual([false, true]); // second onReady is flagged as a reconnect: the screens re-read their data
    await expect(g.request("sessions.list")).resolves.toBeTruthy();
    g.stop();
  });

  it("is fatal (no retry loop) when the phone gets revoked", async () => {
    const stack = await makeStack();
    const { g, status } = await session(stack);
    g.start();
    await waitFor(() => g.status === "ready");
    stack.relay.revoke(stack.identity.deviceId);
    await waitFor(() => g.status === "fatal");
    await sleep(100);
    expect(status.filter((s) => s === "connecting").length).toBe(1);
    g.stop();
  });

  it("streams a chat answer and resolves an approval once; the second attempt is gone", async () => {
    const stack = await makeStack();
    const { g, events } = await session(stack);
    g.start();
    await waitFor(() => g.status === "ready");
    await g.request("sessions.messages.subscribe", { key: "agent:main:main" });
    await g.request("chat.send", { sessionKey: "agent:main:main", message: "hello there", idempotencyKey: "i1" });
    await waitFor(() => events.some((e) => e.e === "chat" && (e.p as { state: string }).state === "final"));
    expect(events.filter((e) => e.e === "chat" && (e.p as { state: string }).state === "delta").length).toBeGreaterThan(1);

    await g.request("chat.send", { sessionKey: "agent:main:main", message: "please approve this", idempotencyKey: "i2" });
    await waitFor(() => events.some((e) => e.e === "exec.approval.requested"));
    const list = await g.request<Array<{ id: string }>>("exec.approval.list");
    expect(list.length).toBe(1);
    const res = await g.request<{ applied: boolean }>("approval.resolve", { id: list[0]!.id, decision: "allow-once" });
    expect(res.applied).toBe(true);
    await expect(g.request("approval.resolve", { id: list[0]!.id, decision: "allow-once" })).rejects.toBeInstanceOf(GatewayRequestError);
    g.stop();
  });

  it("a dangerous approval answers REMOTE_NEEDS_DESKTOP_CONFIRM and stays pending until the desktop confirms", async () => {
    const stack = await makeStack();
    const { g, events } = await session(stack);
    g.start();
    await waitFor(() => g.status === "ready");
    const id = stack.desktop.injectApproval(true);
    await waitFor(() => events.some((e) => e.e === "exec.approval.requested"));
    const err = await g.request("approval.resolve", { id, decision: "allow-once" }).catch((e) => e);
    expect(err).toBeInstanceOf(GatewayRequestError);
    expect((err as GatewayRequestError).needsDesktopConfirm).toBe(true);
    expect((await g.request<unknown[]>("exec.approval.list")).length).toBe(1);
    stack.desktop.confirmOnDesktop(id, true);
    await waitFor(() => events.some((e) => e.e === "exec.approval.resolved"));
    g.stop();
  });
});
void (null as unknown as MemoryRelay);
