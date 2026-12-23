// A login in an address is masked wherever an error or tool text is shown, with or without a password part.
import { describe, expect, it } from "vitest";
import { redactToolDetail } from "./browser-redact.ts";

const login = ["some", "login"].join("-");
const pass = ["pass", "word"].join("");

describe("redactToolDetail and addresses", () => {
  it("masks the login of an address", () => {
    expect(redactToolDetail(`cannot reach https://${login}:${pass}@example.test/mcp, try again`)).toBe(
      "cannot reach https://***@example.test/mcp, try again",
    );
    expect(redactToolDetail(`http://${login}@example.test/a`)).toBe("http://***@example.test/a");
    expect(redactToolDetail(`wss://a:b@${pass}@example.test`)).toBe("wss://***@example.test");
  });

  it("masks a key in the query string", () => {
    const text = redactToolDetail(`https://example.test/v1?api_key=${login}&page=2`);
    expect(text).not.toContain(login);
  });

  it("leaves an @ outside the login alone", () => {
    for (const text of ["see https://example.test/@someone/post", "https://example.test/?q=a@b", "ask @reviewer"]) {
      expect(redactToolDetail(text)).toBe(text);
    }
  });
});
