import { describe, expect, it } from "vitest";
import { isPolymindEditTool } from "./exec-approval.ts";

describe("isPolymindEditTool", () => {
  it("recognises the file edit tools", () => {
    expect(isPolymindEditTool("edit_file")).toBe(true);
    expect(isPolymindEditTool("write_file")).toBe(true);
  });
  it("leaves other tools alone", () => {
    expect(isPolymindEditTool("run_command")).toBe(false);
    expect(isPolymindEditTool(undefined)).toBe(false);
  });
});
