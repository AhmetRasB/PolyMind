// Entry of the remote (phone) build. Separate from the desktop UI entry (src/main.ts) on purpose: small bundle, no gateway
// token, no local-server assumptions. See remote-dev/README.md.
import "./pages/remote/remote.css";
import { App, loadConfig } from "./remote/app.ts";
import { initLang } from "./remote/i18n.ts";
import { startShell } from "./pages/remote/shell.ts";

async function main(): Promise<void> {
  initLang();
  const root = document.getElementById("remote-root");
  if (!root) return;
  const cfg = await loadConfig();
  const app = new App(cfg);
  startShell(app, root);
  await app.boot().catch(() => app.set({ ready: true }));
}
void main();
