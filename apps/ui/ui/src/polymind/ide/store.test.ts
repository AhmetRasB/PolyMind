// S2-54 (Undo after "Revert file") and S2-53 (Trash list) on the IDE store, with a fake gateway.
import { createRoot, flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";

const toasts: Array<{ message: string; onAction?: () => void }> = [];
vi.mock("../../components/confirm-dialog.ts", () => ({ showConfirmDialog: vi.fn(async () => true) }));
vi.mock("../../lib/toast.ts", () => ({
  showToast: vi.fn(async (t: { message: string; onAction?: () => void }) => {
    toasts.push(t);
  }),
}));
vi.mock("../../lib/clipboard.ts", () => ({ copyToClipboard: vi.fn(async () => true) }));

import type { IdeGateway } from "./api.ts";
import { createIdeStore } from "./store.ts";

type Disk = Map<string, string>;
const hashOf = (text: string) => `h${text.length}:${text}`;

/** A tiny fake of the `polymind.ide.*` server: files, a trash, and a git HEAD. */
function fakeServer(disk: Disk, head: Record<string, string>) {
  const trash = new Map<string, { path: string; text: string; at: number }>();
  let n = 0;
  const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
  const call = async (method: string, params: Record<string, unknown> = {}): Promise<unknown> => {
    calls.push({ method, params });
    const path = String(params.path ?? "");
    switch (method) {
      case "polymind.ide.file.read": {
        const text = disk.get(path);
        if (text === undefined) {
          throw new Error("path not found in this project");
        }
        return { path, name: path, size: text.length, mtimeMs: 1, mime: "text/plain", hash: hashOf(text), kind: "text", eol: "lf", bom: false, readOnly: false, content: text };
      }
      case "polymind.ide.file.write": {
        const cur = disk.get(path);
        if (params.expectedHash !== undefined && (cur === undefined || hashOf(cur) !== params.expectedHash)) {
          throw Object.assign(new Error("conflict"), { code: "CONFLICT" });
        }
        disk.set(path, String(params.content));
        return { hash: hashOf(String(params.content)) };
      }
      case "polymind.ide.git.discard": {
        const cur = disk.get(path);
        const id = `t${++n}`;
        if (cur !== undefined) {
          trash.set(id, { path, text: cur, at: 1000 + n });
        }
        disk.set(path, head[path] ?? "");
        return { trashId: cur !== undefined ? id : null, deleted: false };
      }
      case "polymind.ide.file.delete": {
        const cur = disk.get(path) ?? "";
        const id = `t${++n}`;
        trash.set(id, { path, text: cur, at: 1000 + n });
        disk.delete(path);
        return { trashId: id, path };
      }
      case "polymind.ide.trash.list":
        return { items: [...trash].map(([trashId, t]) => ({ trashId, path: t.path, deletedAtMs: t.at, kind: "file" })) };
      case "polymind.ide.trash.restore": {
        const t = trash.get(String(params.trashId));
        if (!t) {
          throw new Error("trash item not found");
        }
        if (disk.has(t.path)) {
          throw new Error("target exists");
        }
        disk.set(t.path, t.text);
        trash.delete(String(params.trashId));
        return { path: t.path };
      }
      default:
        // tree, git status, changes and the rest of a refresh: empty answers are enough here
        return { entries: [], files: [], isGit: true, branch: "main", checkpoints: [], available: false, items: [] };
    }
  };
  return { call, calls, trash };
}

function makeStore(server: ReturnType<typeof fakeServer>) {
  const gw = {
    app: {} as never,
    call: server.call as IdeGateway["call"],
    onEvent: () => undefined,
    connected: () => true,
    revision: () => 0,
    advertised: () => true,
  } as unknown as IdeGateway;
  let dispose = () => {};
  const store = createRoot((d) => {
    dispose = d;
    return createIdeStore(gw, { projectId: "p1" });
  });
  return { store, dispose };
}

/** Waits until `check` holds (no fixed sleeps: a slow machine only takes more turns). */
async function until(check: () => boolean) {
  for (let i = 0; i < 200 && !check(); i++) {
    await new Promise((r) => setTimeout(r, 0));
    flush();
  }
  expect(check()).toBe(true);
}

afterEach(() => {
  toasts.length = 0;
});

describe("IDE: Undo after Revert file (S2-54)", () => {
  it("git revert, then Undo: the file has its pre-revert text again", async () => {
    const disk: Disk = new Map([["src/a.ts", "edited text\n"]]);
    const server = fakeServer(disk, { "src/a.ts": "committed text\n" });
    const { store, dispose } = makeStore(server);
    await store.revertFile("src/a.ts", "git", "M");
    expect(disk.get("src/a.ts")).toBe("committed text\n");
    const t = toasts.find((x) => x.onAction);
    expect(t).toBeDefined();
    t!.onAction!();
    await until(() => disk.get("src/a.ts") === "edited text\n");
    dispose();
  });

  it("session revert to the base text, then Undo: the pre-revert text comes back", async () => {
    const disk: Disk = new Map([["b.md", "agent wrote this\n"]]);
    const server = fakeServer(disk, {});
    const { store, dispose } = makeStore(server);
    await store.revertFile("b.md", "session", "modified", "original\n");
    expect(disk.get("b.md")).toBe("original\n");
    toasts.find((x) => x.onAction)!.onAction!();
    await until(() => disk.get("b.md") === "agent wrote this\n");
    dispose();
  });

  it("Undo writes against the file as it is at Undo time, so it never fails on a stale hash", async () => {
    const disk: Disk = new Map([["c.txt", "mine\n"]]);
    const server = fakeServer(disk, { "c.txt": "head\n" });
    const { store, dispose } = makeStore(server);
    await store.revertFile("c.txt", "git", "M");
    const undo = toasts.find((x) => x.onAction)!.onAction!;
    disk.set("c.txt", "typed later\n");
    undo();
    await until(() => server.calls.filter((c) => c.method === "polymind.ide.file.write").length > 0);
    const write = server.calls.find((c) => c.method === "polymind.ide.file.write")!;
    expect(write.params.expectedHash).toBe(hashOf("typed later\n"));
    dispose();
  });
});

describe("IDE trash list (S2-53)", () => {
  it("a deleted file can be restored from the trash after the toast is gone", async () => {
    const disk: Disk = new Map([["old.txt", "keep me\n"]]);
    const server = fakeServer(disk, {});
    const { store, dispose } = makeStore(server);
    await store.deleteEntry("old.txt");
    expect(disk.has("old.txt")).toBe(false);
    toasts.length = 0; // the Undo toast is gone
    const items = await store.listTrash();
    expect(items.map((i) => i.path)).toEqual(["old.txt"]);
    expect(await store.restoreTrash(items[0]!)).toBe(true);
    expect(disk.get("old.txt")).toBe("keep me\n");
    expect(await store.listTrash()).toEqual([]);
    dispose();
  });

  it("a restore that cannot happen says why and keeps the item", async () => {
    const disk: Disk = new Map([["x.txt", "1"]]);
    const server = fakeServer(disk, {});
    const { store, dispose } = makeStore(server);
    await store.deleteEntry("x.txt");
    disk.set("x.txt", "new file with the same name");
    const [item] = await store.listTrash();
    expect(await store.restoreTrash(item!)).toBe(false);
    expect(toasts.at(-1)?.message).toMatch(/already exists|Could not restore/);
    expect((await store.listTrash()).length).toBe(1);
    dispose();
  });
});

describe("IDE side tab after a reload (S2-58)", () => {
  it("opens the side tab that was open before", async () => {
    const mem = new Map<string, string>();
    const fake = { getItem: (k: string) => mem.get(k) ?? null, setItem: (k: string, v: string) => void mem.set(k, v), removeItem: (k: string) => void mem.delete(k) };
    vi.stubGlobal("localStorage", fake);
    try {
      const server = fakeServer(new Map(), {});
      const rootCall = server.call;
      const withRoot = async (method: string, params: Record<string, unknown> = {}) =>
        method === "polymind.ide.root"
          ? { root: "/p", name: "p", isGit: true, branch: "main", sessionKey: null, projectId: "p1", hasCheckpoints: false }
          : rootCall(method, params);
      const first = makeStore({ ...server, call: withRoot });
      await first.store.loadRoot();
      first.store.setSideTab("changes");
      first.dispose();
      const second = makeStore({ ...server, call: withRoot });
      expect(second.store.sideTab()).toBe("files");
      await second.store.loadRoot();
      flush();
      expect(second.store.sideTab()).toBe("changes");
      second.dispose();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("Undo after one rejected change (S2-57)", () => {
  const offer = (disk: Disk, editorUndo: () => boolean) => {
    const server = fakeServer(disk, {});
    const { store, dispose } = makeStore(server);
    toasts.length = 0;
    store.offerRejectUndo("a.ts", { before: "agent\n", after: "old\n", undo: editorUndo });
    const undo = toasts.find((x) => x.onAction)!.onAction!;
    toasts.length = 0;
    return { server, dispose, undo, writes: () => server.calls.filter((c) => c.method === "polymind.ide.file.write") };
  };

  it("leaves the work to the open editor", async () => {
    const editorUndo = vi.fn(() => true);
    const t = offer(new Map([["a.ts", "old\n"]]), editorUndo);
    t.undo();
    await new Promise((r) => setTimeout(r, 20));
    expect(editorUndo).toHaveBeenCalledOnce();
    expect(t.writes()).toHaveLength(0);
    t.dispose();
  });

  it("puts the file back when the review is closed", async () => {
    const disk: Disk = new Map([["a.ts", "old\n"]]);
    const t = offer(disk, () => false);
    t.undo();
    await until(() => disk.get("a.ts") === "agent\n");
    expect(t.writes()[0]!.params.expectedHash).toBe(hashOf("old\n"));
    t.dispose();
  });

  it("never overwrites a later change, and says so", async () => {
    const disk: Disk = new Map([["a.ts", "typed later\n"]]);
    const t = offer(disk, () => false);
    t.undo();
    await until(() => toasts.length > 0);
    expect(toasts[0]!.message).toContain("a.ts changed after that");
    expect(disk.get("a.ts")).toBe("typed later\n");
    expect(t.writes()).toHaveLength(0);
    t.dispose();
  });
});
