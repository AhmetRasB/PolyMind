import { describe, expect, it } from "vitest";
import { displayModelRef, plainTitle } from "./titles.ts";

describe("plainTitle", () => {
  it("strips inline code backticks", () => {
    expect(plainTitle("`Result<T, E>` nedir?")).toBe("Result<T, E> nedir?");
  });
  it("strips bold, italics, headings and links", () => {
    expect(plainTitle("## **Merhaba** _dünya_")).toBe("Merhaba dünya");
    expect(plainTitle("[doc](https://x.y) oku")).toBe("doc oku");
  });
  it("keeps snake_case and plain text", () => {
    expect(plainTitle("snake_case_name kullanımı")).toBe("snake_case_name kullanımı");
  });
  it("handles empty input", () => {
    expect(plainTitle(undefined)).toBe("");
    expect(plainTitle("``")).toBe("");
  });
});

describe("displayModelRef", () => {
  it("shows a doubled provider prefix once", () => {
    expect(displayModelRef("nvidia/nvidia/nemotron-3-ultra")).toBe("nvidia/nemotron-3-ultra");
  });
  it("leaves normal refs alone", () => {
    expect(displayModelRef("groq/llama-3.3-70b")).toBe("groq/llama-3.3-70b");
    expect(displayModelRef("openrouter/meta/llama")).toBe("openrouter/meta/llama");
  });
});
