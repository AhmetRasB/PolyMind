import { describe, expect, it } from "vitest";
import { confirmationGone, distinctDeviceNames } from "./remote-logic.ts";

const coded = (code: string, message = "x") => Object.assign(new Error(message), { details: { code } });

describe("a phone request answered too late", () => {
  it("is over, whichever code or text says so", () => {
    expect(confirmationGone(coded("REMOTE_CONFIRMATION_NOT_FOUND", "bekleyen istek yok"))).toBe(true);
    expect(confirmationGone(coded("REMOTE_BAD_REQUEST"))).toBe(true);
    expect(confirmationGone(new Error("approval not found"))).toBe(true);
  });
  it("is not over because the connection dropped", () => {
    expect(confirmationGone(new Error("gateway closed (1006)"))).toBe(false);
    expect(confirmationGone(null)).toBe(false);
  });
});

describe("devices with the same name", () => {
  it("are told apart when only a Turkish capital differs", () => {
    const names = distinctDeviceNames(
      [
        { id: "a-1111", name: "İPEK", createdMs: 1 },
        { id: "b-2222", name: "ipek", createdMs: 2 },
      ],
      (ms) => `day ${ms}`,
    );
    expect(names.get("a-1111")).toBe("İPEK (day 1)");
    expect(names.get("b-2222")).toBe("ipek (day 2)");
  });
});
