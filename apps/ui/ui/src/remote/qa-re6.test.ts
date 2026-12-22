// QA pass re6 (phone): two tabs on one computer, a relay that forgot the session, an unreachable relay, a log that
// repeated itself, and approval cards that said the same word twice.
import { describe, expect, it } from "vitest";
import { CONNECTED_LOG_QUIET_MS, isRepeatConnect, offlineComputers, type ActivityEntry } from "./app.ts";
import { parseApproval } from "./chat-model.ts";
import { MemorySessionStore, RelayClient } from "./relay-client.ts";
import { Backoff, isFatalClose, reduce, type ConnState } from "./reconnect.ts";

const session = (n: number) => ({
  account_id: "a".repeat(32),
  token_type: "Bearer",
  access_token: `pma_${n}`,
  access_expires_in: 900,
  refresh_token: `pmr_${n}`,
  refresh_expires_in: 2592000,
  terms_required: false,
  terms_version: "v1",
});

function relay(handler: (url: string, auth: string | undefined) => { status: number; json: unknown }) {
  return (async (url: string, init: RequestInit) => {
    const r = handler(url, (init.headers as Record<string, string> | undefined)?.Authorization);
    return new Response(JSON.stringify(r.json), { status: r.status });
  }) as unknown as typeof fetch;
}

describe("two tabs on one computer", () => {
  it("the tab that lost the session stays parked instead of taking it back in a loop", () => {
    expect(isFatalClose("replaced")).toBe(true);
    const open: ConnState = { tag: "open", attempt: 0, established: true };
    const [next] = reduce(open, { type: "closed", kind: "replaced" }, new Backoff(1000, 60000, () => 0.5));
    expect(next.tag).toBe("fatal");
  });
});

describe("a relay that no longer knows the session", () => {
  it("UNAUTHORIZED is refreshed once; a refused refresh signs the phone out", async () => {
    let out = "";
    const store = new MemorySessionStore();
    const fetchImpl = relay((url) => (url.endsWith("/v1/auth/refresh") ? { status: 401, json: { error: { code: "UNAUTHORIZED", message: "x" } } } : { status: 401, json: { error: { code: "UNAUTHORIZED", message: "x" } } }));
    const c = new RelayClient({ baseUrl: "http://localhost:1", store, fetchImpl, now: () => 0, onSignedOut: (r) => (out = r) });
    await c.adopt(session(1) as never);
    await expect(c.listDevices()).rejects.toMatchObject({ code: "UNAUTHORIZED" });
    expect(out).toBe("revoked");
    expect(store.value).toBeNull();
  });

  it("a token the relay forgot but can refresh keeps working", async () => {
    const fetchImpl = relay((url, auth) => {
      if (url.endsWith("/v1/auth/refresh")) return { status: 200, json: { session: session(2) } };
      return auth === "Bearer pma_1" ? { status: 401, json: { error: { code: "UNAUTHORIZED", message: "x" } } } : { status: 200, json: { devices: [] } };
    });
    const c = new RelayClient({ baseUrl: "http://localhost:1", store: new MemorySessionStore(), fetchImpl, now: () => 0 });
    await c.adopt(session(1) as never);
    await expect(c.listDevices()).resolves.toEqual([]);
  });

  it("sign-out says whether the relay was told", async () => {
    const down = new RelayClient({ baseUrl: "http://localhost:1", store: new MemorySessionStore(), fetchImpl: (async () => { throw new TypeError("offline"); }) as never, now: () => 0 });
    await down.adopt(session(1) as never);
    expect(await down.logout()).toBe(false);
    const up = new RelayClient({ baseUrl: "http://localhost:1", store: new MemorySessionStore(), fetchImpl: relay(() => ({ status: 200, json: {} })), now: () => 0 });
    await up.adopt(session(1) as never);
    expect(await up.logout()).toBe(true);
  });
});

describe("an unreachable relay", () => {
  it("keeps the pinned computers listed, none of them online", () => {
    const pinned = [{ id: "c1", name: "Office PC", x25519Pub: "x", ed25519Pub: "e", pairedAt: 1_000_000 }];
    const previous = [{ id: "c2", name: "Laptop", kind: "desktop", ed25519_pub: "e", x25519_pub: "x", created_at: 1, last_seen: 2, revoked_at: null, online: true }];
    const list = offlineComputers(previous as never, pinned);
    expect(list.map((d) => d.id).sort()).toEqual(["c1", "c2"]);
    expect(list.every((d) => d.online === false)).toBe(true);
  });
});

describe("the activity log", () => {
  it("a reconnect to the same computer soon after adds no second row", () => {
    const log: ActivityEntry[] = [{ at: 1000, kind: "connected", detail: "Office PC" }];
    expect(isRepeatConnect(log, "Office PC", 2000)).toBe(true);
    expect(isRepeatConnect(log, "Laptop", 2000)).toBe(false);
    expect(isRepeatConnect(log, "Office PC", 1000 + CONNECTED_LOG_QUIET_MS)).toBe(false);
    expect(isRepeatConnect([{ at: 1500, kind: "approval", detail: "x" }, ...log], "Office PC", 2000)).toBe(false);
  });
});

describe("approval cards", () => {
  it("do not repeat the tool name, nor the server's English warning on a dangerous request", () => {
    const a = parseApproval("exec", { id: "a1", request: { toolName: "demo_cleanup", warningText: "Dangerous tool call", risk: "dangerous" } })!;
    expect(a.title).toBe("demo_cleanup");
    expect(a.tool).toBe("");
    expect(a.detail).toBe("");
    const b = parseApproval("exec", { id: "a2", request: { command: "ls", toolName: "bash", warningText: "Writes files", risk: "write" } })!;
    expect(b.tool).toBe("bash");
    expect(b.detail).toBe("Writes files");
  });
});
