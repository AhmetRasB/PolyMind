import { afterEach, describe, expect, it, vi } from "vitest";

let locale = "en";
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale }));

import { errorWords, localizeUpdateMessage, percentText, sizeText, tu } from "./strings.ts";

afterEach(() => {
  locale = "en";
});

describe("update strings", () => {
  it("shows the server's English refusals in Turkish", () => {
    locale = "tr";
    expect(localizeUpdateMessage("An update is already being installed.")).toBe("Bir güncelleme zaten kuruluyor.");
    expect(localizeUpdateMessage("INVALID_REQUEST: No installed update is waiting for a restart.")).toBe(
      "Yeniden başlatma bekleyen kurulu bir güncelleme yok.",
    );
    expect(localizeUpdateMessage("not connected")).toBe(tu("srvNotConnected"));
    expect(localizeUpdateMessage("something else entirely")).toBe("something else entirely");
  });

  it("keeps English for English and never swallows unknown texts that merely contain a short key", () => {
    expect(localizeUpdateMessage("There is no newer version to install. Check for updates first.")).toBe(
      "There is no newer version to install. Check for updates first.",
    );
    expect(localizeUpdateMessage("socket not connected yet (retrying)")).toBe("socket not connected yet (retrying)");
  });

  it("writes the percent sign first in Turkish", () => {
    expect(percentText(42.4)).toBe("42%");
    locale = "tr";
    expect(percentText(42.6)).toBe("%43");
  });

  it("writes sizes with a decimal comma in Turkish and maps the still-downloading refusal", () => {
    expect(sizeText(2.4 * 1024 * 1024)).toBe("2.4 MB");
    locale = "tr";
    expect(sizeText(2.4 * 1024 * 1024)).toBe("2,4 MB");
    expect(localizeUpdateMessage("INVALID_REQUEST: An update is still downloading. Restart when it is ready.")).toBe(tu("srvStillDownloading"));
    expect(tu("availableTitle", { version: "9.9.9" })).toBe("Polymind 9.9.9 çıktı");
  });

  it("names a failed relaunch instead of the generic failure", () => {
    locale = "tr";
    expect(errorWords("other", "Polymind did not restart.")).toBe(tu("errNotRestarted"));
    expect(errorWords("other", "boom")).toBe(tu("errOther"));
    expect(errorWords("network", "Polymind did not restart.")).toBe(tu("errNetwork"));
    expect(errorWords(undefined)).toBe(tu("errOther"));
  });
});
