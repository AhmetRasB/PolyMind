// S2-90: a window keeps its instance id across reloads, so its Devices alias sticks; a duplicated tab does not
// inherit it.
import { beforeEach, describe, expect, it } from "vitest";
import { resetStableInstanceIdForTest, stableInstanceId } from "./stable-instance-id.ts";

function memoryStorage() {
  const store = new Map<string, string>();
  return {
    store,
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => void store.set(key, value),
    removeItem: (key: string) => void store.delete(key),
  };
}

function fakePage() {
  const handlers: Array<() => void> = [];
  return {
    addEventListener: ((type: string, handler: () => void) => {
      if (type === "pagehide") {
        handlers.push(handler);
      }
    }) as Window["addEventListener"],
    hide: () => handlers.forEach((handler) => handler()),
  };
}

let counter = 0;
const nextId = () => `id-${String(++counter).padStart(8, "0")}`;

describe("stableInstanceId", () => {
  beforeEach(() => resetStableInstanceIdForTest());

  it("keeps the id across a reload of the same tab", () => {
    const storage = memoryStorage();
    const first = fakePage();
    const id = stableInstanceId(storage, first, nextId);
    expect(stableInstanceId(storage, first, nextId)).toBe(id);
    first.hide();
    resetStableInstanceIdForTest(); // the reload starts a fresh module
    expect(stableInstanceId(storage, fakePage(), nextId)).toBe(id);
  });

  it("gives a duplicated tab its own id", () => {
    const storage = memoryStorage();
    const id = stableInstanceId(storage, fakePage(), nextId);
    // a duplicate copies sessionStorage while the first page is still open: the id is not in it
    const copy = memoryStorage();
    for (const [key, value] of storage.store) {
      copy.setItem(key, value);
    }
    resetStableInstanceIdForTest();
    expect(stableInstanceId(copy, fakePage(), nextId)).not.toBe(id);
  });

  it("ignores a damaged saved id and works without storage", () => {
    const storage = memoryStorage();
    storage.setItem("polymind.ui-instance-id", "<bad>");
    expect(stableInstanceId(storage, null, nextId)).toMatch(/^id-/u);
    resetStableInstanceIdForTest();
    expect(stableInstanceId(null, null, nextId)).toMatch(/^id-/u);
  });
});
