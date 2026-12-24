import { createMemo, createRoot, flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";

const dialog = vi.hoisted(() => ({ show: vi.fn<(options: { title: string }) => Promise<boolean>>() }));
vi.mock("../../components/confirm-dialog.ts", () => ({ showConfirmDialog: dialog.show }));

import { ct } from "./i18n.ts";
import { canResend, messageIdOf, registerResendHandler, resendMessage, retryInPlace } from "./resend.ts";

describe("resend registry", () => {
  it("routes a message to the handler of its session", () => {
    const handler = vi.fn();
    registerResendHandler("s1", handler);
    expect(resendMessage("s1", "  merhaba  ", "send")).toBe(true);
    expect(handler).toHaveBeenCalledWith("merhaba", "send");
    expect(resendMessage("s1", "x", "edit")).toBe(true);
    expect(handler).toHaveBeenLastCalledWith("x", "edit");
  });
  it("ignores unknown sessions and empty text", () => {
    registerResendHandler("s2", vi.fn());
    expect(resendMessage("nope", "x", "send")).toBe(false);
    expect(resendMessage("s2", "   ", "send")).toBe(false);
    expect(resendMessage(undefined, "x", "send")).toBe(false);
    expect(canResend("s2")).toBe(true);
    expect(canResend("nope")).toBe(false);
  });
  it("drops a pane's handler on dispose and falls back to another pane of the same session", () => {
    const first = vi.fn();
    const second = vi.fn();
    const disposeFirst = registerResendHandler("s3", first);
    const disposeSecond = registerResendHandler("s3", second);
    expect(resendMessage("s3", "a", "send")).toBe(true);
    expect(second).toHaveBeenCalledWith("a", "send");
    disposeSecond();
    expect(resendMessage("s3", "b", "send")).toBe(true);
    expect(first).toHaveBeenCalledWith("b", "send");
    disposeFirst();
    expect(canResend("s3")).toBe(false);
    expect(resendMessage("s3", "c", "send")).toBe(false);
  });
  it("keeps the session resendable while one pane replaces its registration", () => {
    const disposeOld = registerResendHandler("s4", vi.fn());
    const fresh = vi.fn();
    const disposeNew = registerResendHandler("s4", fresh);
    disposeOld();
    expect(canResend("s4")).toBe(true);
    expect(resendMessage("s4", "x", "edit")).toBe(true);
    expect(fresh).toHaveBeenCalledWith("x", "edit");
    disposeNew();
    disposeNew();
    expect(canResend("s4")).toBe(false);
  });
  it("updates the buttons when a pane starts or stops handling a session", () => {
    createRoot((disposeRoot) => {
      const visible = createMemo(() => canResend("s6"));
      expect(visible()).toBe(false);
      const dispose = registerResendHandler("s6", vi.fn());
      flush();
      expect(visible()).toBe(true);
      dispose();
      flush();
      expect(visible()).toBe(false);
      disposeRoot();
    });
  });
  it("does not let a stale disposer remove a newer registration", () => {
    const handler = vi.fn();
    const dispose = registerResendHandler("s5", handler);
    dispose();
    const again = registerResendHandler("s5", vi.fn());
    dispose();
    expect(canResend("s5")).toBe(true);
    again();
  });
});

describe("retry in place (S2-29)", () => {
  const refusal = (code: string, more: object = {}) =>
    Object.assign(new Error("server text"), { details: { code, ...more } });
  const target = { sessionKey: "retry", messageId: "m2" };
  type Params = Record<string, unknown>;

  it("answers the stored message and never sends its text as a new one", async () => {
    dialog.show.mockReset();
    const pane = vi.fn();
    const dispose = registerResendHandler("retry", pane);
    const request = vi.fn(async (_method: string, _params: Params) => ({}));
    expect(await retryInPlace(request, target)).toBeNull();
    expect(request).toHaveBeenCalledTimes(1);
    expect(request.mock.calls[0]![0]).toBe("chat.send");
    expect(request.mock.calls[0]![1]).toMatchObject({ sessionKey: "retry", message: "", retryMessageId: "m2" });
    expect(request.mock.calls[0]![1]).not.toHaveProperty("retryRemoves");
    expect(dialog.show).not.toHaveBeenCalled();
    expect(pane).not.toHaveBeenCalled();
    dispose();
  });

  it("asks before anything is removed, and again when more arrived meanwhile", async () => {
    dialog.show.mockReset().mockResolvedValue(true);
    let count = 3;
    const request = vi.fn(async (_method: string, params: Params) => {
      if (params.retryRemoves === undefined || params.retryRemoves !== count) {
        throw refusal("retry_removes_messages", { removes: count });
      }
      return {};
    });
    expect(await retryInPlace(request, target)).toBeNull();
    expect(dialog.show).toHaveBeenCalledTimes(1);
    expect(dialog.show.mock.calls[0]![0].title).toBe(ct("retry.title"));
    expect(request.mock.calls.at(-1)![1]).toMatchObject({ retryRemoves: 3 });

    dialog.show.mockReset().mockImplementationOnce(async () => {
      count = 5;
      return true;
    }).mockResolvedValue(true);
    expect(await retryInPlace(request, target)).toBeNull();
    expect(dialog.show).toHaveBeenCalledTimes(2);
    expect(request.mock.calls.at(-1)![1]).toMatchObject({ retryRemoves: 5 });
  });

  it("does nothing when the user says no", async () => {
    dialog.show.mockReset().mockResolvedValue(false);
    const request = vi.fn(async () => {
      throw refusal("retry_removes_messages", { removes: 1 });
    });
    expect(await retryInPlace(request, target)).toBeNull();
    expect(request).toHaveBeenCalledTimes(1);
  });

  it("says before it removes anything that the members of a team are not known", async () => {
    const messages: string[] = [];
    dialog.show.mockReset().mockImplementation(async (options) => {
      messages.push((options as unknown as { message: string }).message);
      return false;
    });
    for (const teamUnknown of [true, false]) {
      await retryInPlace(async () => {
        throw refusal("retry_removes_messages", { removes: 1, teamUnknown });
      }, target);
    }
    expect(messages).toEqual([`${ct("retry.body")} ${ct("retry.teamUnknown")}`, ct("retry.body")]);
  });

  it("says why it did not start", async () => {
    const request = vi.fn(async () => {
      throw refusal("retry_message_gone");
    });
    expect(await retryInPlace(request, target)).toBe("server text");
    expect(await retryInPlace(request, { ...target, messageId: null })).toBe(ct("retry.notStored"));
    expect(await retryInPlace(undefined, target)).toContain("not connected");
  });

  it("starts one retry for a double click", async () => {
    let finish = () => {};
    const request = vi.fn(() => new Promise((resolve) => (finish = () => resolve({}))));
    const first = retryInPlace(request, target);
    await retryInPlace(request, target);
    finish();
    await first;
    expect(request).toHaveBeenCalledTimes(1);
  });

  it("takes the id of the last bubble of the group", () => {
    const button = (ids: (string | undefined)[]) =>
      ({
        closest: () => ({
          // reaction chips carry a data-message-id too, but no stored id: only bubbles count
          querySelectorAll: (selector: string) =>
            selector.startsWith(".chat-bubble") ? ids.map((entryId) => ({ dataset: { entryId } })) : [],
        }),
      }) as unknown as Element;
    expect(messageIdOf(button(["m1", "m2"]))).toBe("m2");
    // the last one is not stored yet: never the one before it
    expect(messageIdOf(button(["m1", undefined]))).toBeNull();
    expect(messageIdOf(button([]))).toBeNull();
  });
});
