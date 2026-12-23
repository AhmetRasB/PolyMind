import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { friendlyRunError } from "./run-errors.ts";
import { chatNoticeText, chatServerCodeText, chatServerErrorText, serverErrorCode } from "./server-codes.ts";

const rpcError = (code: string, message: string) => Object.assign(new Error(message), { details: { code } });

/** Each code the chat server sends with the server's own text (crates/pm-ui-server). */
const CODES: [code: string, message: string][] = [
  ["attachment_too_many", "Too many attachments: at most 10 files per message."],
  ["attachment_too_large", "An attachment is too large: at most 20 MB per file."],
  ["attachment_invalid", "An attachment could not be read (its content is not valid base64)."],
  ["attachment_store_failed", "Could not store an attachment: No space left on device (os error 28)"],
  ["session_not_found", "session not found: agent:main:gone"],
  ["unknown_model", "unknown model 'nope/x' (pick one from the model list or use provider/model)"],
  ["malformed_request", 'malformed request: a request needs type "req", an id and a method'],
  ["device_revoked", "this device was removed on the computer"],
  ["message_empty", "message is empty"],
  ["main_session_protected", "The Main session cannot be archived."],
];

describe("chat server codes", () => {
  it("words every code in English and Turkish, without the server's raw text", () => {
    for (const [code, message] of CODES) {
      locale.value = "en";
      const en = chatServerErrorText(rpcError(code, message));
      locale.value = "tr";
      const tr = chatServerErrorText(rpcError(code, message));
      locale.value = "en";
      expect(en, code).toBeTruthy();
      expect(tr, code).toBeTruthy();
      expect(tr, code).not.toBe(en);
      expect(en, code).not.toMatch(/\{\w+\}|os error|base64/);
    }
  });

  it("keeps the values that matter", () => {
    expect(chatServerCodeText("attachment_too_many", "Too many attachments: at most 10 files per message.")).toBe(
      "Too many attachments: at most 10 files per message.",
    );
    expect(chatServerCodeText("unknown_model", "bilinmeyen model 'nope/x' (listeden ...)")).toContain("nope/x");
    expect(chatServerCodeText("unknown_model", "unknown model")).toMatch(/^That model is not known/);
    expect(chatServerCodeText("attachment_too_many", "")).toMatch(/Too many attachments in one message/);
  });

  it("clips a long echoed model name", () => {
    const text = chatServerCodeText("unknown_model", `unknown model '${"m".repeat(5000)}' (pick one)`) ?? "";
    expect(text.length).toBeLessThan(250);
  });

  it("leaves unknown codes and plain errors to the caller", () => {
    expect(chatServerErrorText(rpcError("something_new", "x"))).toBeNull();
    expect(chatServerErrorText(new Error("disk full"))).toBeNull();
    expect(chatServerErrorText(null)).toBeNull();
    expect(serverErrorCode({ details: { code: 5 } })).toBeNull();
  });

  it("words fixed notices by code in the window's language", () => {
    locale.value = "tr";
    // the server may have answered in English for another window
    expect(chatNoticeText("nothing_to_compact", "Nothing to compact yet.")).toBe("Henüz özetlenecek bir şey yok.");
    expect(chatNoticeText("team_empty", "invalid: a team needs at least one member")).toMatch(/takım/);
    // S2-30: the engine's /stop on a new chat answers with one of these two codes
    expect(chatNoticeText("stopped", "Stopped the running reply.")).toBe("Çalışan yanıt durduruldu.");
    expect(chatNoticeText("nothing_to_stop", "Nothing is running in this chat.")).toBe("Bu sohbette çalışan bir şey yok.");
    expect(chatNoticeText("unknown_command", "Unknown command /foo. Type /help to see the commands.")).toBe("Bilinmeyen komut: /foo. Komutları görmek için /help yazın.");
    locale.value = "en";
    expect(chatNoticeText("unknown_command", "Bilinmeyen komut: /foo.bar. Komutları görmek için /help yazın.")).toBe("Unknown command /foo.bar. Type /help to see the commands.");
    expect(chatNoticeText("nothing_to_carry_over", "Taşınacak bir şey yok.")).toMatch(/^Nothing to carry over yet/);
    expect(chatNoticeText("model_switched", "Model switched to a/b")).toBe("Model switched to a/b");
    expect(chatNoticeText(undefined, "free text")).toBe("free text");
  });

  it("tells a 402 from a 429 in Turkish too", () => {
    locale.value = "tr";
    expect(friendlyRunError("quota exhausted: HTTP 402: Payment Required")).toMatch(/hesabınızda ücretsiz değil/);
    expect(
      friendlyRunError(
        "Model error: rate limited: all 0 attempt(s) failed. Skipped 1 model(s) (cooling down: 1). Keys are cooling down after earlier rate limits; the first one is usable again in about 30 seconds.",
      ),
    ).toBe("Meşgul: sağlayıcı bu modeli sınırlıyor. Yaklaşık 30 sn sonra yeniden kullanılabilir ya da başka bir model seçin.");
    locale.value = "en";
  });
});

describe("shared codes through chatServerErrorText (S2-172)", () => {
  it("words the shared file and key codes on every screen that uses formatUiError", () => {
    locale.value = "tr";
    expect(chatServerErrorText(rpcError("FILE_NOT_ALLOWED", "this file cannot be used"))).toMatch(/^Bu dosya kullanılamaz/);
    expect(chatServerErrorText(rpcError("key_exists", "a key named 'x' already exists"))).toMatch(/zaten var/);
    locale.value = "en";
    expect(chatServerErrorText(rpcError("private_network_url", "Giden adres"))).toMatch(/public internet/);
  });
  it("lists the refs of an unknown_model from a settings save", () => {
    locale.value = "en";
    const e = Object.assign(new Error("model: unknown model a/x"), { details: { code: "unknown_model", refs: ["a/x"] } });
    expect(chatServerErrorText(e)).toContain("a/x");
  });
});
