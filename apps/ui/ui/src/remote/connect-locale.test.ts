// S2-144 (phone half): the phone tells the computer its language in `connect`, so the approval cards it reads
// (warning, command and arguments) come back in that language instead of the computer's last window language.
import { afterEach, describe, expect, it } from "vitest";
import { GatewaySession } from "./gateway-lite.ts";
import { setLang } from "./i18n.ts";
import { RemoteSocket } from "./remote-socket.ts";
import { makeStack, waitFor } from "./test-stack.ts";

/** Records every text frame the phone sends, then sends it as usual. */
class RecordingSocket extends RemoteSocket {
  static sent: string[] = [];
  override send(data: string | ArrayBufferLike | ArrayBufferView | Blob): void {
    if (typeof data === "string") RecordingSocket.sent.push(data);
    super.send(data);
  }
}

const connectParams = () =>
  RecordingSocket.sent
    .map((s) => JSON.parse(s) as { method?: string; params?: Record<string, unknown> })
    .find((f) => f.method === "connect")?.params;

afterEach(() => {
  RecordingSocket.sent = [];
  setLang("en");
});

describe("connect carries the phone's language (S2-144)", () => {
  for (const lang of ["tr", "en"] as const) {
    it(`sends locale "${lang}" when the phone is set to ${lang}`, async () => {
      setLang(lang);
      const stack = await makeStack();
      const g = new GatewaySession({ makeSocket: () => new RecordingSocket({ target: stack.target(), proto: stack.proto, wsFactory: (u) => stack.relay.connect(u) }) });
      g.start();
      await waitFor(() => g.status === "ready");
      expect(connectParams()?.locale).toBe(lang);
      g.stop();
    });
  }

  it("an explicit locale option wins", async () => {
    setLang("en");
    const stack = await makeStack();
    const g = new GatewaySession({ locale: () => "tr-TR", makeSocket: () => new RecordingSocket({ target: stack.target(), proto: stack.proto, wsFactory: (u) => stack.relay.connect(u) }) });
    g.start();
    await waitFor(() => g.status === "ready");
    expect(connectParams()?.locale).toBe("tr-TR");
    g.stop();
  });
});
