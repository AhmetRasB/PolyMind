// S2-34: closing the "Switch to ...?" dialog keeps the old model and says so; confirming it applies the switch.
import { beforeEach, describe, expect, it, vi } from "vitest";

// chat-session.ts reads the page at load time; jsdom is not installed, so a small stand-in is enough.
vi.hoisted(() => {
  const g = globalThis as Record<string, unknown>;
  g.requestAnimationFrame ??= (cb: (t: number) => void) => setTimeout(() => cb(0), 0) as unknown as number;
  g.cancelAnimationFrame ??= (id: number) => clearTimeout(id);
  const events = new EventTarget();
  g.addEventListener ??= events.addEventListener.bind(events);
  g.removeEventListener ??= events.removeEventListener.bind(events);
  g.dispatchEvent ??= events.dispatchEvent.bind(events);
  g.matchMedia ??= () => ({ matches: false, addEventListener: () => undefined, removeEventListener: () => undefined });
  g.window ??= g;
  const stored = new Map<string, string>();
  const storage = {
    getItem: (key: string) => stored.get(key) ?? null,
    setItem: (key: string, value: string) => void stored.set(key, value),
    removeItem: (key: string) => void stored.delete(key),
  };
  g.localStorage ??= storage;
  g.sessionStorage ??= storage;
  g.location ??= new URL("http://127.0.0.1/chat");
  if (!g.document) {
    g.document = {
      createElement: () => ({ innerHTML: "", textContent: "" }),
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      visibilityState: "visible",
      documentElement: {
        lang: "en",
        dir: "ltr",
        style: {},
        dataset: {},
        getAttribute: () => null,
        hasAttribute: () => false,
        setAttribute: () => undefined,
      },
      querySelector: () => null,
      querySelectorAll: () => [],
    };
  }
});
vi.mock("../../../../test/helpers/record.js", () => ({
  createRequireRecord: () => (value: unknown) => value as Record<string, unknown>,
}));
const mocks = vi.hoisted(() => ({ confirm: vi.fn(), toast: vi.fn(), patch: vi.fn() }));
vi.mock("../../components/confirm-dialog.ts", () => ({ showConfirmDialog: mocks.confirm }));
vi.mock("../../lib/toast.ts", async (original) => ({
  ...(await original<typeof import("../../lib/toast.ts")>()),
  showToast: mocks.toast,
}));
vi.mock("./chat-settings-patches.ts", async (original) => ({
  ...(await original<typeof import("./chat-settings-patches.ts")>()),
  patchChatSessionSettings: mocks.patch,
}));

import { sessionMutationGatewayHello } from "../../test-helpers/gateway-methods.ts";
import { makeChatHost } from "./chat-host.test-support.ts";
import { switchChatModel } from "./chat-session.ts";

function host() {
  const model = (id: string, name: string) => ({ id, name, provider: "demo" });
  return makeChatHost({
    requestHandlers: {},
    hello: sessionMutationGatewayHello(),
    chatMessages: [{ role: "user", content: "hello" }],
    chatModelCatalog: [model("old", "Old Model"), model("new", "New Model"), model("third", "Third Model")],
    sessionsResult: { defaults: { model: "old", modelProvider: "demo" }, sessions: [] },
  } as unknown as Parameters<typeof makeChatHost>[0] & { requestHandlers: object });
}

describe("switching the model of a chat with messages", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.patch.mockResolvedValue({ ok: true });
  });

  it("says that the old model stays when the dialog is closed", async () => {
    mocks.confirm.mockResolvedValue(false);
    expect(await switchChatModel(host(), "demo/new")).toBe(false);
    expect(mocks.confirm).toHaveBeenCalledTimes(1);
    expect(mocks.patch).not.toHaveBeenCalled();
    expect(mocks.toast).toHaveBeenCalledTimes(1);
    expect(mocks.toast.mock.calls[0]?.[0].message).toBe(
      "Model not changed. Still using Old Model.",
    );
  });

  it("applies the switch without a notice when confirmed", async () => {
    mocks.confirm.mockResolvedValue(true);
    expect(await switchChatModel(host(), "demo/new")).toBe(true);
    expect(mocks.patch.mock.calls[0]?.[2]).toMatchObject({ model: "demo/new" });
    expect(mocks.toast).not.toHaveBeenCalled();
  });

  it("says so when the switch can no longer be applied after the confirmation", async () => {
    const chat = host();
    mocks.confirm.mockImplementation(async () => {
      chat.connected = false;
      return true;
    });
    expect(await switchChatModel(chat, "demo/new")).toBe(false);
    expect(mocks.patch).not.toHaveBeenCalled();
    expect(mocks.toast).toHaveBeenCalledTimes(1);
  });

  it("stays quiet about a pick that a newer pick replaced", async () => {
    const chat = host();
    mocks.confirm.mockImplementationOnce(
      ({ signal }: { signal: AbortSignal }) =>
        new Promise((resolve) => signal.addEventListener("abort", () => resolve(false))),
    );
    mocks.confirm.mockResolvedValueOnce(true);
    const first = switchChatModel(chat, "demo/new");
    await vi.waitFor(() => expect(mocks.confirm).toHaveBeenCalledTimes(1));
    expect(await switchChatModel(chat, "demo/third")).toBe(true);
    expect(await first).toBe(false);
    expect(mocks.toast).not.toHaveBeenCalled();
  });
});
