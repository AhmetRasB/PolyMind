// The server's own texts follow a language switch at once, without a reconnect.
import { describe, expect, it } from "vitest";
import { SET_LANGUAGE_METHOD, syncWindowLanguage } from "./window-language.ts";

function setup(methods: string[]) {
  const calls: unknown[] = [];
  let locale = "en";
  let onGateway = () => {};
  let onLanguage = () => {};
  const client = {
    request: (method: string, params: unknown) => {
      calls.push([method, params]);
      return Promise.resolve({});
    },
  };
  const snapshot: Record<string, unknown> = { client: null, hello: null, phase: "connecting" };
  const stop = syncWindowLanguage(
    {
      snapshot,
      subscribe: (listener: () => void) => ((onGateway = listener), () => (onGateway = () => {})),
    } as never,
    {
      getRequestedLocale: () => locale,
      subscribe: (listener) => ((onLanguage = listener), () => (onLanguage = () => {})),
    },
  );
  return {
    calls,
    stop,
    connect: () => {
      Object.assign(snapshot, { client, hello: { features: { methods } }, phase: "connected" });
      onGateway();
    },
    notify: () => onGateway(),
    change: (next: string) => ((locale = next), onLanguage()),
  };
}

describe("syncWindowLanguage", () => {
  it("sends each change once, and again on a new connection", () => {
    const w = setup([SET_LANGUAGE_METHOD]);
    w.change("tr");
    expect(w.calls).toEqual([]);
    w.connect();
    w.notify();
    expect(w.calls).toEqual([[SET_LANGUAGE_METHOD, { locale: "tr" }]]);
    w.change("en");
    w.change("en");
    expect(w.calls).toHaveLength(2);
    w.connect();
    expect(w.calls).toHaveLength(3);
    w.stop();
    w.change("tr");
    expect(w.calls).toHaveLength(3);
  });

  it("asks nothing of a server without the method", () => {
    const w = setup(["chat.send"]);
    w.connect();
    w.change("tr");
    expect(w.calls).toEqual([]);
  });
});
