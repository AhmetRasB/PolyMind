// POLYMIND: loads UI modules the way a browser gets them, inside a Node test. Vitest compiles `.tsx` files for a
// server when no DOM package is installed, and such components can neither be mounted nor clicked. This runs the same
// Vite config, but with the browser build of every module, on the small DOM of mini-dom.test-support.ts.
import { readFileSync } from "node:fs";
import { createRequire, isBuiltin } from "node:module";
import { fileURLToPath } from "node:url";
import { createRunnableDevEnvironment, createServer, type Plugin, type RunnableDevEnvironment } from "vite";
import * as vitest from "vitest";
import { installMiniDom } from "./mini-dom.test-support.ts";

const UI_ROOT = fileURLToPath(new URL("../../../", import.meta.url));
const STUB = "\0polymind-stub:";
/** Modules that do not exist here (or make no sense in a test) and what the upstream test helpers need from them. */
const STUBS: { match: (id: string) => boolean; name: string; code: string }[] = [
  {
    name: "hmr",
    match: (id) => id.endsWith("/@vite/client") || id.endsWith("/vite/dist/client/client.mjs"),
    code: [
      `const hot = new Proxy({ data: {} }, { get: (t, k) => t[k] ?? (() => undefined) });`,
      `export const createHotContext = () => hot;`,
      `export const updateStyle = () => undefined;`,
      `export const removeStyle = () => undefined;`,
      `export const injectQuery = (url) => url;`,
    ].join("\n"),
  },
  {
    name: "testing-library",
    match: (id) => id === "@solidjs/testing-library",
    code: `export const getQueriesForElement = () => ({});`,
  },
  {
    name: "record",
    match: (id) => id.endsWith("/test/helpers/record.js"),
    code: `export const createRequireRecord = () => (value) => value;`,
  },
];
const BUILTIN = "\0polymind-builtin:";
const VITEST = "\0polymind-vitest";
const require = createRequire(import.meta.url);

/** A module that re-exports a value that already exists in this process. */
function reexport(expression: string, value: object): string {
  const names = Object.keys(value).filter((name) => /^[A-Za-z_$][\w$]*$/u.test(name) && name !== "default");
  return [
    `const loaded = ${expression};`,
    `export default loaded;`,
    ...names.map((name, i) => `const n${i} = loaded[${JSON.stringify(name)}]; export { n${i} as ${name} };`),
  ].join("\n");
}

/** CommonJS packages cannot run as modules here: hand over what Node's own `require` returns. */
function commonJsModule(id: string): string | null {
  const file = id.split("?")[0]!;
  if (!/[\\/]node_modules[\\/].*\.c?js$/u.test(file)) {
    return null;
  }
  const code = readFileSync(file, "utf8");
  if (/^\s*(?:import|export)\b/mu.test(code) || !/\b(?:module\.exports|exports\.)/u.test(code)) {
    return null;
  }
  const path = JSON.stringify(file);
  return reexport(
    `process.getBuiltinModule("node:module").createRequire(${path})(${path})`,
    require(file) as object,
  );
}

const nodeHostPlugin: Plugin = {
  name: "polymind:browser-modules-in-node",
  enforce: "pre",
  configResolved(config) {
    // no pre-bundling: it would write into node_modules/.vite, which a running dev server may be using
    Object.assign(config.environments.client!.optimizeDeps, { include: [], noDiscovery: true });
  },
  resolveId(id) {
    const stub = STUBS.find((candidate) => candidate.match(id));
    if (stub) {
      return STUB + stub.name;
    }
    if (id === "vitest") {
      return VITEST;
    }
    return isBuiltin(id) ? BUILTIN + id : null;
  },
  load(id) {
    if (id.startsWith(STUB)) {
      return STUBS.find((stub) => STUB + stub.name === id)!.code;
    }
    if (id === VITEST) {
      return reexport("globalThis.polymindVitest", vitest);
    }
    if (id.startsWith(BUILTIN)) {
      const name = id.slice(BUILTIN.length);
      return reexport(`process.getBuiltinModule(${JSON.stringify(name)})`, require(name) as object);
    }
    return commonJsModule(id);
  },
};

/** Starts the loader. No port is opened and nothing is written; call `close` when the tests are done. */
export async function openBrowserModules() {
  installMiniDom();
  // the test helpers loaded below must use the running vitest, not a second copy
  Object.assign(globalThis, { polymindVitest: vitest });
  const server = await createServer({
    root: UI_ROOT,
    configFile: `${UI_ROOT}vite.config.ts`,
    mode: "test",
    logLevel: "error",
    appType: "custom",
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    plugins: [nodeHostPlugin],
    environments: {
      client: {
        resolve: { noExternal: true },
        dev: {
          moduleRunnerTransform: true,
          createEnvironment: (name, config) =>
            createRunnableDevEnvironment(name, config, { runnerOptions: { hmr: false } }),
        },
      },
    },
  });
  const { runner } = server.environments.client as RunnableDevEnvironment;
  return {
    /** `path` starts at the UI root, for example `/src/pages/chat/chat-view.tsx`. */
    load: <T>(path: string): Promise<T> => runner.import(path) as Promise<T>,
    close: () => server.close(),
  };
}
