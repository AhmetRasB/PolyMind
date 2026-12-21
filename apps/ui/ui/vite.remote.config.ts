// Build of the remote (phone) client. Output: apps/ui/dist/remote-ui (never apps/ui/dist/control-ui).
//   cd apps/ui/ui && node_modules/.bin/vite build --config vite.remote.config.ts      (package.json: build:remote)
// Environment (build time):
//   REMOTE_RELAY_ORIGIN   relay origin allowed in the CSP connect-src, default https://polymind-relay.agotasoft.com
//   REMOTE_OUT_DIR        output directory, default ../dist/remote-ui (relative to this file)
//   REMOTE_CSP_EXTRA_CONNECT  extra connect-src sources (dev/e2e only)
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import type { Plugin } from "vite";
import { defineConfig } from "vite";

const here = path.dirname(fileURLToPath(import.meta.url));
const relayOrigin = (process.env.REMOTE_RELAY_ORIGIN ?? "https://polymind-relay.agotasoft.com").replace(/\/$/, "");
const outDir = path.resolve(here, process.env.REMOTE_OUT_DIR ?? "../dist/remote-ui");

function wsOf(origin: string): string {
  return origin.replace(/^http/, "ws");
}

export function remoteCsp(origin = relayOrigin, extra = process.env.REMOTE_CSP_EXTRA_CONNECT ?? ""): string {
  return [
    "default-src 'self'",
    "script-src 'self' 'wasm-unsafe-eval'", // 'wasm-unsafe-eval' only for the Noise/frame WASM module; no inline scripts, no eval
    "style-src 'self'",
    "img-src 'self' data:",
    "media-src 'self' blob:",
    `connect-src 'self' ${origin} ${wsOf(origin)} ${extra}`.trim(),
    "manifest-src 'self'",
    "worker-src 'self'",
    "base-uri 'none'",
    "form-action 'none'",
    "object-src 'none'",
  ].join("; ");
}

function remoteShellPlugin(): Plugin {
  return {
    name: "polymind-remote-shell",
    transformIndexHtml(html) {
      return html.replace("__REMOTE_CSP__", remoteCsp());
    },
    closeBundle() {
      // Stamp the service worker with the build id and the list of shell files to precache.
      const files: string[] = [];
      const walk = (dir: string) => {
        for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
          const p = path.join(dir, e.name);
          if (e.isDirectory()) walk(p);
          else files.push("/" + path.relative(outDir, p).split(path.sep).join("/"));
        }
      };
      if (!fs.existsSync(outDir)) return;
      walk(outDir);
      const precache = files.filter((f) => !/\.(br|gz|map)$/.test(f) && f !== "/sw.js" && f !== "/config.json");
      if (!precache.includes("/index.html")) precache.push("/index.html");
      const hash = createHash("sha256");
      for (const f of precache.sort()) hash.update(f).update(fs.readFileSync(path.join(outDir, f)));
      const swPath = path.join(outDir, "sw.js");
      const sw = fs.readFileSync(swPath, "utf8").replace('"__BUILD_ID__"', JSON.stringify(hash.digest("hex").slice(0, 16))).replace("__PRECACHE__;", JSON.stringify(precache) + ";");
      fs.writeFileSync(swPath, sw);
    },
  };
}

export default defineConfig({
  root: path.resolve(here, "src/remote"),
  publicDir: path.resolve(here, "public-remote"),
  base: "/",
  plugins: [remoteShellPlugin()],
  build: {
    outDir,
    emptyOutDir: true,
    target: "es2022",
    sourcemap: false,
    assetsInlineLimit: 0, // the wasm and everything else stays a separate file (strict CSP, SRI friendly)
    modulePreload: { polyfill: false },
    rollupOptions: { input: path.resolve(here, "src/remote/index.html") },
  },
});
