// POLYMIND S1-34: a message typed after a failed run is never dropped. After the run ends with an error, the next
// Send creates a user bubble and a new `chat.send` (a new run); when that send is refused, the error is visible and
// the typed text comes back into the composer.
import { describe, expect, it, vi } from "vitest";

// The send path pulls in the markdown parser, which needs a `document` at load time. jsdom is not installed, so a
// tiny stand-in is enough here (nothing in these tests renders).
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
// The upstream record helper of chat-host.test-support is not part of this tree.
vi.mock("../../../../test/helpers/record.js", () => ({
  createRequireRecord: () => (value: unknown) => value as Record<string, unknown>,
}));

import { handleChatGatewayEvent } from "./chat-gateway.ts";
import { makeChatHost, requestCalls } from "./chat-host.test-support.ts";
import { handleSendChat } from "./chat-send-submit.ts";

type SendParams = { message?: string; idempotencyKey?: string; sessionKey?: string };

function userTexts(messages: readonly unknown[]): string[] {
  return messages.flatMap((m) => {
    const r = m as { role?: string; content?: unknown };
    if (r?.role !== "user") {
      return [];
    }
    if (typeof r.content === "string") {
      return [r.content];
    }
    const parts = Array.isArray(r.content) ? (r.content as { type?: string; text?: string }[]) : [];
    return [parts.map((p) => (p.type === "text" ? (p.text ?? "") : "")).join("")];
  });
}

function sendCalls(host: { request: Parameters<typeof requestCalls>[0] }): SendParams[] {
  return requestCalls(host.request, "chat.send").map((call) => call[1] as SendParams);
}

async function settle() {
  for (let i = 0; i < 5; i++) {
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

describe("sending after a failed run (S1-34)", () => {
  it("starts a new run with a bubble for the next message", async () => {
    let n = 0;
    const host = makeChatHost({
      requestHandlers: {
        "chat.send": (params: SendParams) => ({ runId: params.idempotencyKey ?? `run-${++n}`, status: "started" }),
        "chat.history": { messages: [] },
      },
    });

    host.chatMessage = "please fail";
    await handleSendChat(host);
    await settle();
    const first = sendCalls(host);
    expect(first.map((c) => c.message)).toEqual(["please fail"]);
    const failedRunId = host.chatRunId ?? first[0]!.idempotencyKey!;

    handleChatGatewayEvent(host as never, {
      runId: failedRunId,
      sessionKey: host.sessionKey,
      state: "error",
      errorMessage: "The provider is rate limiting this model right now.",
    } as never);
    await settle();
    expect(host.chatRunId).toBeNull();

    host.chatMessage = "next one";
    await handleSendChat(host);
    await settle();
    const calls = sendCalls(host);
    expect(calls.map((c) => c.message)).toEqual(["please fail", "next one"]);
    expect(calls[1]!.idempotencyKey).not.toBe(calls[0]!.idempotencyKey);
    expect(userTexts(host.chatMessages)).toContain("next one");
    expect(host.chatMessage).toBe("");
  });

  it("shows the error and keeps the text when the send after a failure is refused", async () => {
    let refuse = false;
    const host = makeChatHost({
      requestHandlers: {
        "chat.send": (params: SendParams) => {
          if (refuse) {
            throw new Error("gateway refused the message");
          }
          return { runId: params.idempotencyKey ?? "run-1", status: "started" };
        },
        "chat.history": { messages: [] },
      },
    });
    host.chatMessage = "please fail";
    await handleSendChat(host);
    await settle();
    const failedRunId = host.chatRunId ?? sendCalls(host)[0]!.idempotencyKey!;
    handleChatGatewayEvent(host as never, {
      runId: failedRunId,
      sessionKey: host.sessionKey,
      state: "error",
      errorMessage: "boom",
    } as never);
    await settle();

    refuse = true;
    host.chatMessage = "do not lose me";
    await handleSendChat(host);
    await settle();
    expect(sendCalls(host).map((c) => c.message)).toEqual(["please fail", "do not lose me"]);
    // the text stays as a failed queued message (with its own Retry), and the error is shown
    const kept = host.chatQueue.find((item) => item.text === "do not lose me");
    expect(kept?.sendState).toBe("failed");
    expect(kept?.sendError).toBe("gateway refused the message");
    expect(host.chatError).toBe("gateway refused the message");
  });
});
