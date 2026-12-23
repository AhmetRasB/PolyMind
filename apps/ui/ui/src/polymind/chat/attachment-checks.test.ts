import { describe, expect, it, vi } from "vitest";
import type { GatewayHelloOk } from "../../api/gateway.ts";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import {
  attachmentCountRejection,
  claimsImageButIsNot,
  notAnImageText,
  tooLargeText,
} from "./attachment-checks.ts";

const dataUrl = (mime: string, bytes: number[]) =>
  `data:${mime};base64,${btoa(String.fromCharCode(...bytes, 0, 0, 0, 0, 0, 0, 0, 0))}`;

describe("chat attachment checks (S2-153)", () => {
  it("names the files that are too large", () => {
    expect(tooLargeText(["huge.mov"])).toBe("Over the size limit: huge.mov. Try a smaller file.");
    expect(tooLargeText(["a", "b", "c", "d", "e"])).toBe("Over the size limit: a, b, c +2. Try a smaller file.");
    expect(tooLargeText([""])).toContain("a file");
    locale.value = "tr";
    expect(tooLargeText(["huge.mov"])).toBe("Boyut sınırının üstünde: huge.mov. Daha küçük bir dosya deneyin.");
    locale.value = "en";
  });

  it("refuses a file that only claims to be an image", () => {
    const text = `data:image/png;base64,${btoa("just some notes, not a picture")}`;
    expect(claimsImageButIsNot("image/png", text)).toBe(true);
    expect(notAnImageText("notes.png")).toContain("notes.png");
    // real images pass
    expect(claimsImageButIsNot("image/png", dataUrl("image/png", [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a]))).toBe(false);
    expect(claimsImageButIsNot("image/jpeg", dataUrl("image/jpeg", [0xff, 0xd8, 0xff, 0xe0]))).toBe(false);
    expect(claimsImageButIsNot("image/gif", dataUrl("image/gif", [0x47, 0x49, 0x46, 0x38, 0x39, 0x61]))).toBe(false);
    expect(
      claimsImageButIsNot(
        "image/webp",
        dataUrl("image/webp", [0x52, 0x49, 0x46, 0x46, 1, 2, 3, 4, 0x57, 0x45, 0x42, 0x50]),
      ),
    ).toBe(false);
    expect(
      claimsImageButIsNot("image/heic", dataUrl("image/heic", [0, 0, 0, 0x18, 0x66, 0x74, 0x79, 0x70, 0x68, 0x65])),
    ).toBe(false);
    // not checked: other types, SVG text, unreadable content
    expect(claimsImageButIsNot("application/pdf", text)).toBe(false);
    expect(claimsImageButIsNot("image/svg+xml", `data:image/svg+xml;base64,${btoa("<svg/>")}`)).toBe(false);
    expect(claimsImageButIsNot("image/png", "not a data url")).toBe(false);
  });

  it("checks the server's file count before sending", () => {
    const policy = { attachments: { maxCount: 8, maxBytes: 20_971_520 } };
    const files = (n: number) => Array.from({ length: n }, () => ({}));
    expect(attachmentCountRejection(files(8), policy)).toBeUndefined();
    expect(attachmentCountRejection(files(9), policy)).toBe("Too many attachments: at most 8 files per message.");
    // selection notes and work context are not files
    expect(attachmentCountRejection([...files(8), { selectionAnnotation: {} }, { workContext: {} }], policy)).toBeUndefined();
    expect(attachmentCountRejection(files(50), { attachments: { maxBytes: 1 } })).toBeUndefined();
    expect(attachmentCountRejection(files(50), undefined)).toBeUndefined();
  });

  it("reads maxCount from a hello policy typed by the protocol schema (S2-170)", () => {
    const policy: NonNullable<GatewayHelloOk["policy"]> = {
      maxPayload: 1,
      maxBufferedBytes: 1,
      tickIntervalMs: 1,
      attachments: { maxCount: 2, maxBytes: 10 },
    };
    expect(attachmentCountRejection([{}, {}, {}], policy)).toBe("Too many attachments: at most 2 files per message.");
    expect(attachmentCountRejection([{}, {}], policy)).toBeUndefined();
  });
});
