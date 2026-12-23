import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { codeText, localizeServerError, localizeServerText, meetingErrorText, serverCode } from "./server-i18n.ts";

const tr = (s: string | null | undefined) => localizeServerText(s, "tr");

describe("localizeServerText", () => {
  it("leaves English untouched and handles empty values", () => {
    expect(localizeServerText("meeting not found", "en")).toBe("meeting not found");
    expect(localizeServerText("meeting not found", "de")).toBe("meeting not found");
    expect(tr(null)).toBe("");
    expect(tr(undefined)).toBe("");
    expect(tr("   ")).toBe("   ");
  });

  it("translates exact server errors, also with surrounding space", () => {
    expect(tr("meeting not found")).toBe("Toplantı bulunamadı.");
    expect(tr("  this meeting is being recorded; stop the recording before deleting it\n")).toBe("Bu toplantı kaydediliyor; silmeden önce kaydı durdur.");
    expect(tr("paste the calendar link first")).toBe("Önce takvim bağlantısını yapıştır.");
  });

  it("keeps the detail of patterned errors, unicode and newlines included", () => {
    expect(tr("the model failed: 429 Too Many Requests")).toBe("Model hata verdi: 429 Too Many Requests");
    expect(tr("A speech chunk could not be transcribed: bağlantı koptu\nretry")).toBe("Bir konuşma parçası yazıya dökülemedi: bağlantı koptu\nretry");
    expect(tr('this calendar is already added as "İş Takvimi"')).toBe('Bu takvim zaten "İş Takvimi" adıyla ekli.');
    expect(tr("the server refused the link (403); it may have been reset or revoked")).toContain("(403)");
    expect(tr("capturing the audio of other apps needs macOS 14.2 or newer (this Mac runs 13.6)")).toBe(
      "Diğer uygulamaların sesini kaydetmek için macOS 14.2 veya üstü gerekir (bu Mac'te 13.6 var).",
    );
    // `$` sequences in the detail are copied as they are
    expect(tr("the model failed: cost $1 and $&")).toBe("Model hata verdi: cost $1 and $&");
    // a known text inside the detail is translated too
    expect(tr("A speech chunk could not be transcribed: no transcription model is usable: add a Groq key")).toBe(
      "Bir konuşma parçası yazıya dökülemedi: Kullanılabilir bir yazıya dökme modeli yok: Hesaplar ve modeller'de bir Groq anahtarı ekle ya da yerel bir whisper sunucusu başlat.",
    );
  });

  it("translates the no-model notice even if its advice is reworded", () => {
    const now =
      "No transcription model is usable, so no live transcript will appear. The audio is still recorded and can be transcribed afterwards: add a free Groq key in Accounts & models or start a local whisper server.";
    expect(tr(now)).toContain("canlı döküm görünmez");
    expect(tr(now)).not.toMatch(/ücretsiz/u);
    expect(tr(now.replace("a free Groq key", "a Groq key"))).toBe(tr(now));
    expect(tr("no transcription model is usable: add a Groq key in Accounts & models, or start a local whisper server")).toContain("Groq");
  });

  it("translates permission hints and the detection reasons", () => {
    expect(tr("Open System Settings > Privacy & Security > Microphone, turn on Polymind, then press Check again.")).toContain("Mikrofon");
    expect(tr("Zoom has a meeting open")).toBe("Zoom uygulamasında bir toplantı açık");
    expect(tr("Microsoft Teams is running and the microphone is in use")).toBe("Microsoft Teams çalışıyor ve mikrofon kullanımda");
    expect(tr("Safari did not answer in time")).toBe("Safari zamanında yanıt vermedi.");
  });

  it("translates per-source start errors and the hint inside them", () => {
    const hint =
      'Open System Settings > Privacy & Security > Screen & System Audio Recording, turn on Polymind under "System Audio Recording Only", then press Check again (restart Polymind if macOS asks).';
    const out = tr(`You: the microphone is blocked (denied) | Others: could not create the tap (-1). ${hint}`);
    expect(out.startsWith("Sen: Mikrofon engellendi (denied). | Diğerleri: could not create the tap (-1). Sistem Ayarları")).toBe(true);
    expect(out).not.toContain("Open System Settings");
  });

  it("leaves unknown texts as they are", () => {
    expect(tr("upstream exploded")).toBe("upstream exploded");
    expect(tr("You: something | random")).toBe("You: something | random");
  });
});

describe("serverCode", () => {
  it("reads the detail code, then the gateway code, then the message", () => {
    expect(serverCode({ details: { code: "MEETING_NOT_FOUND" }, gatewayCode: "INVALID_REQUEST" })).toBe("MEETING_NOT_FOUND");
    expect(serverCode({ gatewayCode: "UNAVAILABLE" })).toBe("UNAVAILABLE");
    expect(serverCode(new Error("x"))).toBe("");
    expect(serverCode(null)).toBe("");
  });
  it("the new server texts read in Turkish", () => {
    expect(tr("gateway request aborted")).not.toBe("gateway request aborted");
    expect(tr("this file is not audio or video")).not.toBe("this file is not audio or video");
  });
});

describe("coded errors (S2-163)", () => {
  // The server answers a refused recording path with FILE_NOT_ALLOWED and a text in the language it guessed.
  const refused = (message: string) => ({ message, details: { code: "FILE_NOT_ALLOWED" }, gatewayCode: "INVALID_REQUEST" });
  it("a refused recording path shows the UI's own text in English and Turkish, whatever the server wrote", () => {
    const en = localizeServerError(refused("Bu dosya kullanılamaz: kendi klasörlerinizden bir ses ya da video dosyası seçin"), "en");
    const trText = localizeServerError(refused("this file cannot be used: pick an audio or video file from your own folders"), "tr");
    expect(en).toBe(codeText("FILE_NOT_ALLOWED", "en"));
    expect(en).toMatch(/^This file cannot be used/);
    expect(trText).toBe(codeText("FILE_NOT_ALLOWED", "tr"));
    expect(trText).toMatch(/^Bu dosya kullanılamaz/);
  });
  it("an uncoded error still goes through the text mapping", () => {
    expect(localizeServerError(new Error("meeting not found"), "tr")).toBe("Toplantı bulunamadı.");
    expect(localizeServerError({ message: "meeting not found", details: { code: "MEETING_NOT_FOUND" } }, "en")).toBe("meeting not found");
    expect(codeText("NOPE", "en")).toBeNull();
    for (const code of ["NOT_AUDIO", "TRANSCRIPTION_CANCELLED"]) {
      expect(codeText(code, "en"), code).toBeTruthy();
      expect(codeText(code, "tr"), code).not.toBe(codeText(code, "en"));
    }
  });
  it("the English server text alone also reads in Turkish", () => {
    expect(tr("this file cannot be used: pick an audio or video file from your own folders")).toMatch(/^Bu dosya kullanılamaz/);
  });
});

describe("every calendar error is Turkish in a Turkish window (S2-02)", () => {
  // the plain error texts of the calendar server, read from its source so a new one cannot slip through untranslated
  const rust = readFileSync(new URL("../../../../../../crates/pm-ui-server/src/methods/feat_calendar.rs", import.meta.url), "utf8");
  const texts = [...rust.matchAll(/(?:Err|invalid|RpcError::(?:invalid|unavailable))\("([^"\\]+)"/g)].map((m) => m[1]!);
  it("finds the texts", () => {
    expect(texts.length).toBeGreaterThan(25);
    expect(texts).toContain("this calendar has no events from the last 30 days or the next 6 months");
  });
  it("maps each of them", () => {
    const untranslated = [...new Set(texts)].filter((t) => localizeServerText(t, "tr") === t);
    expect(untranslated).toEqual([]);
  });
});

describe("a silent recording (NO_SPEECH)", () => {
  it("a refused silent file reads from its code in both languages", () => {
    const silent = { message: "no speech was found: the recording is silent", details: { code: "NO_SPEECH" } };
    expect(localizeServerError(silent, "en")).toBe("No speech was found: the recording is silent.");
    expect(localizeServerError(silent, "tr")).toBe("Konuşma bulunamadı: kayıt sessiz.");
    // an older server that sends only the text
    expect(localizeServerError(new Error("no speech was found: the recording is silent"), "tr")).toBe("Konuşma bulunamadı: kayıt sessiz.");
  });
  it("a meeting that failed with NO_SPEECH shows the coded text, other codes keep the saved text", () => {
    expect(meetingErrorText({ error: "no speech was heard", errorCode: "NO_SPEECH" }, "en")).toBe("No speech was found: the recording is silent.");
    expect(meetingErrorText({ error: "no speech was heard", errorCode: "NO_SPEECH" }, "tr")).toBe("Konuşma bulunamadı: kayıt sessiz.");
    expect(meetingErrorText({ error: "the transcription returned no text", errorCode: "SOMETHING_ELSE" }, "tr")).toBe("Yazıya dökme hiç metin döndürmedi.");
    expect(meetingErrorText({ error: "meeting not found", errorCode: null }, "en")).toBe("meeting not found");
  });
});
