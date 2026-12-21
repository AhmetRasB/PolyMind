// Polymind replacement for upstream scripts/prepare-protocol-validators.mjs.
// The upstream script hashes inputs and regenerates the compiled TypeBox validators
// (packages/gateway-protocol/src/compiled/* and ui/src/lib/protocol-validators.generated/*).
// We regenerate only when an output is missing, or when run with `--force`
// (pnpm gen:validators). After updating from upstream, run `pnpm gen:validators`.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const force = process.argv.includes("--force");
const targets = [
  {
    script: "scripts/generate-gateway-validators.mts",
    output: "packages/gateway-protocol/src/compiled/protocol.generated",
  },
  {
    script: "scripts/generate-control-ui-validators.mts",
    output: "ui/src/lib/protocol-validators.generated",
  },
];

for (const target of targets) {
  if (!force && fs.existsSync(path.join(root, target.output))) {
    continue;
  }
  console.error(`[claw-ui] generating ${target.output}`);
  execFileSync(process.execPath, ["--import", "tsx", target.script], {
    cwd: root,
    stdio: ["inherit", 2, 2],
  });
}
