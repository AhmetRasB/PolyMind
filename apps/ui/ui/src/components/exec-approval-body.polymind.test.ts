// qa9-retest-c N2: "Show all" on an approval card closed again within a second. The card gets a new props object on
// every countdown tick; JSX built by a plain function call is then built again and loses its open state. There is no
// DOM in the unit tests, so this checks how the card mounts the body.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const read = (name: string) => readFileSync(new URL(name, import.meta.url), "utf8");

describe("approval card body", () => {
  it("is mounted as a component, not built by a function call", () => {
    const card = read("./exec-approval-card-solid.tsx");
    expect(card).toContain("<PluginApprovalBody approval={active()} variant={props.variant} />");
    expect(card).not.toMatch(/\{\s*\w*PluginBody\(/u);
  });

  it("does not tie the arguments block to a non-stable condition", () => {
    const content = read("./exec-approval-content.tsx");
    const body = content.slice(content.indexOf("export function PluginApprovalBody"));
    expect(body).toContain("<PluginApprovalArguments approval={props.approval} />");
  });
});
