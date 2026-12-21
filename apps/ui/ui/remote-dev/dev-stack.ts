// Local test stack for the remote (phone) client. Starts, all on 127.0.0.1:
//   * the REAL pm-relay binary (target/debug/relay),
//   * a fake GitHub (device flow + profile), a fake SMTP server (implicit TLS, self-signed cert trusted via SSL_CERT_FILE),
//   * a static server for the built remote UI (apps/ui/dist/remote-ui or REMOTE_UI_DIR),
//   * a fake desktop peer (remote-dev/fake-desktop.ts) signed in to the same fake GitHub account,
//   * a small control API for the e2e driver.
//
//   node remote-dev/dev-stack.ts [--base 19262] [--ui-dir <dir>] [--proxy <ws url> --proxy-token <token>]
//
// Ports (base = 19262): relay base, fake GitHub +1, static app +2, fake SMTP +3, control +4.
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { createServer as createHttp, type IncomingMessage, type ServerResponse } from "node:http";
import { createServer as createTls } from "node:tls";
import { existsSync, mkdtempSync, readFileSync, writeFileSync, statSync, createReadStream } from "node:fs";
import { tmpdir } from "node:os";
import { extname, join, normalize, resolve } from "node:path";
import { FakeDesktop, loadProtoNode, type GatewayWs, type Proto } from "./fake-desktop.ts";

const argv = process.argv.slice(2);
const arg = (n: string, d?: string) => {
  const i = argv.indexOf(n);
  return i >= 0 ? argv[i + 1] : d;
};
const BASE = Number(arg("--base", "19262"));
const P = { relay: BASE, gh: BASE + 1, app: BASE + 2, smtp: BASE + 3, ctl: BASE + 4 };
const here = new URL(".", import.meta.url).pathname;
const repo = resolve(here, "../../../..");
const uiDir = resolve(arg("--ui-dir", process.env.REMOTE_UI_DIR ?? join(repo, "apps/ui/dist/remote-ui"))!);
const relayBin = process.env.PM_RELAY_BIN ?? join(repo, "target/debug/relay");
const tmp = mkdtempSync(join(tmpdir(), "pm-remote-dev-"));
const log = (s: string) => console.log(`[dev-stack] ${s}`);
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
const b64u = (b: Uint8Array) => Buffer.from(b).toString("base64url");
const hex = (b: Uint8Array) => Buffer.from(b).toString("hex");

// ------------------------------------------------------------------ fake GitHub
const gh = { authorized: false, userId: 4242, email: "dev-user@example.test", token: "gho_FAKE_DEV_TOKEN", polls: 0, autoApproveAfterPolls: 0 };
function fakeGithub() {
  return createHttp(async (req, res) => {
    const body = await readBody(req);
    const url = new URL(req.url ?? "/", "http://x");
    const json = (o: unknown, status = 200) => (res.writeHead(status, { "content-type": "application/json" }), res.end(JSON.stringify(o)));
    if (url.pathname === "/login/device/code") return json({ device_code: "fake-device-code", user_code: "WDJB-MJHT", verification_uri: `http://127.0.0.1:${P.gh}/login/device`, expires_in: 900, interval: 5 });
    if (url.pathname === "/login/oauth/access_token") {
      gh.polls++;
      if (gh.autoApproveAfterPolls && gh.polls >= gh.autoApproveAfterPolls) gh.authorized = true;
      return json(gh.authorized ? { access_token: gh.token, token_type: "bearer" } : { error: "authorization_pending" });
    }
    if (url.pathname === "/user") return req.headers.authorization === `Bearer ${gh.token}` ? json({ id: gh.userId, login: "dev-user" }) : json({}, 401);
    if (url.pathname === "/user/emails") return json([{ email: gh.email, primary: true, verified: true }]);
    if (url.pathname === "/login/device") return res.end("fake github device page");
    void body;
    json({ error: "not found" }, 404);
  });
}

function readBody(req: IncomingMessage): Promise<string> {
  return new Promise((r) => {
    let s = "";
    req.on("data", (c) => (s += c));
    req.on("end", () => r(s));
  });
}

// ------------------------------------------------------------------ fake SMTP (implicit TLS)
const mails: Array<{ to: string; body: string; at: number }> = [];
function makeCert(): { key: string; cert: string } {
  const key = join(tmp, "smtp.key");
  const cert = join(tmp, "smtp.crt");
  const r = spawnSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", cert, "-days", "2", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1"], { encoding: "utf8" });
  if (r.status !== 0) throw new Error("openssl failed: " + r.stderr);
  return { key, cert };
}
function fakeSmtp(cert: { key: string; cert: string }) {
  return createTls({ key: readFileSync(cert.key), cert: readFileSync(cert.cert) }, (sock) => {
    let to = "";
    let inData = false;
    let data = "";
    let buf = "";
    let authStage: "none" | "user" | "pass" = "none";
    const w = (s: string) => sock.write(s + "\r\n");
    w("220 fake-smtp ready");
    sock.on("data", (chunk) => {
      buf += chunk.toString("utf8");
      let i: number;
      while ((i = buf.indexOf("\r\n")) >= 0) {
        const line = buf.slice(0, i);
        buf = buf.slice(i + 2);
        if (inData) {
          if (line === ".") {
            inData = false;
            mails.push({ to, body: decodeBody(data), at: Date.now() });
            data = "";
            w("250 queued");
          } else data += (line.startsWith("..") ? line.slice(1) : line) + "\n";
          continue;
        }
        const up = line.toUpperCase();
        if (authStage === "user") {
          authStage = "pass";
          w("334 " + Buffer.from("Password:").toString("base64"));
        } else if (authStage === "pass") {
          authStage = "none";
          w("235 ok");
        } else if (up.startsWith("EHLO") || up.startsWith("HELO")) {
          sock.write("250-fake-smtp\r\n250-AUTH PLAIN LOGIN\r\n250 8BITMIME\r\n");
        } else if (up.startsWith("AUTH PLAIN")) w("235 ok");
        else if (up.startsWith("AUTH LOGIN")) {
          authStage = "user";
          w("334 " + Buffer.from("Username:").toString("base64"));
        } else if (up.startsWith("MAIL FROM")) w("250 ok");
        else if (up.startsWith("RCPT TO")) {
          to = /<([^>]+)>/.exec(line)?.[1] ?? "";
          w("250 ok");
        } else if (up === "DATA") {
          inData = true;
          w("354 go");
        } else if (up === "QUIT") {
          w("221 bye");
          sock.end();
        } else if (up === "RSET" || up === "NOOP") w("250 ok");
        else w("250 ok");
      }
    });
    sock.on("error", () => {});
  });
}
function decodeBody(raw: string): string {
  // plain text, maybe quoted-printable: good enough to find "NNNNNNNN" and the link
  return raw.replace(/=\r?\n/g, "").replace(/=([0-9A-F]{2})/g, (_, h: string) => String.fromCharCode(parseInt(h, 16)));
}

// ------------------------------------------------------------------ static app server
const MIME: Record<string, string> = { ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".css": "text/css", ".json": "application/json", ".svg": "image/svg+xml", ".png": "image/png", ".wasm": "application/wasm", ".webmanifest": "application/manifest+json" };
function staticServer(csp: string) {
  return createHttp((req, res) => {
    const url = new URL(req.url ?? "/", "http://x");
    let rel = decodeURIComponent(url.pathname);
    const headers: Record<string, string> = {
      "content-security-policy": csp + "; frame-ancestors 'none'",
      "x-content-type-options": "nosniff",
      "referrer-policy": "no-referrer",
      "cross-origin-opener-policy": "same-origin",
    };
    if (rel === "/config.json") {
      res.writeHead(200, { ...headers, "content-type": "application/json", "cache-control": "no-store" });
      return res.end(JSON.stringify({ relayUrl: `http://127.0.0.1:${P.relay}`, termsUrl: `http://127.0.0.1:${P.app}/terms-placeholder` }));
    }
    let file = normalize(join(uiDir, rel));
    if (!file.startsWith(uiDir) || !existsSync(file) || statSync(file).isDirectory()) {
      if (extname(rel) && rel !== "/p") {
        res.writeHead(404, headers);
        return res.end("not found");
      }
      file = join(uiDir, "index.html"); // SPA fallback, also for /p (the pairing link)
      rel = "/index.html";
    }
    res.writeHead(200, { ...headers, "content-type": MIME[extname(file)] ?? "application/octet-stream", "cache-control": rel === "/sw.js" || rel === "/index.html" ? "no-cache" : "public, max-age=3600" });
    createReadStream(file).pipe(res);
  });
}

// ------------------------------------------------------------------ relay process
let relay: ChildProcess | null = null;
const relayLog: string[] = [];
function startRelay(certFile: string, pwFile: string) {
  const env = {
    ...process.env,
    PM_RELAY_LISTEN: `127.0.0.1:${P.relay}`,
    PM_RELAY_DB_PATH: join(tmp, "relay.db"),
    PM_RELAY_PUBLIC_URL: `http://127.0.0.1:${P.relay}`,
    PM_RELAY_ALLOWED_ORIGINS: `http://127.0.0.1:${P.app}`,
    PM_RELAY_TERMS_VERSION: "e2e-1",
    PM_RELAY_GITHUB_CLIENT_ID: "dev-client-id",
    PM_RELAY_GITHUB_WEB_URL: `http://127.0.0.1:${P.gh}`,
    PM_RELAY_GITHUB_API_URL: `http://127.0.0.1:${P.gh}`,
    PM_RELAY_SMTP_HOST: "localhost",
    PM_RELAY_SMTP_PORT: String(P.smtp),
    PM_RELAY_SMTP_TLS: "implicit",
    PM_RELAY_SMTP_USER: "dev@example.test",
    PM_RELAY_SMTP_PASSWORD_FILE: pwFile,
    PM_RELAY_MAIL_PER_ADDRESS_HOUR: "50",
    SSL_CERT_FILE: certFile,
    RUST_LOG: "info",
  };
  relay = spawn(relayBin, ["serve"], { env, stdio: ["ignore", "pipe", "pipe"] });
  relay.stdout?.on("data", (d) => relayLog.push(String(d)));
  relay.stderr?.on("data", (d) => relayLog.push(String(d)));
  relay.on("exit", (c) => log(`relay exited (${c})`));
}
async function waitRelay() {
  for (let i = 0; i < 100; i++) {
    try {
      const r = await fetch(`http://127.0.0.1:${P.relay}/healthz`);
      if (r.ok) return;
    } catch {
      /* not yet */
    }
    await sleep(100);
  }
  throw new Error("relay did not start:\n" + relayLog.join(""));
}

// ------------------------------------------------------------------ desktop side
type Api = <T = any>(method: string, path: string, body?: unknown, token?: string) => Promise<T>;
const api: Api = async (method, path, body, token) => {
  const r = await fetch(`http://127.0.0.1:${P.relay}${path}`, { method, headers: { "content-type": "application/json", ...(token ? { authorization: `Bearer ${token}` } : {}) }, body: body === undefined ? undefined : JSON.stringify(body) });
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(`${method} ${path} -> ${r.status} ${JSON.stringify(j)}`);
  return j as never;
};

async function desktopSignIn(): Promise<string> {
  gh.authorized = true;
  const s = await api("POST", "/v1/auth/github/start", { terms_version: "e2e-1" });
  for (let i = 0; i < 40; i++) {
    await sleep(5200);
    const r = await api("POST", "/v1/auth/github/poll", { request_id: s.request_id });
    if (r.status === "approved") return r.session.access_token;
  }
  throw new Error("desktop sign-in timed out");
}

const pendingPairs: Array<{ id: number; pairId: string; sas: string; resolve: (ok: boolean) => void }> = [];
let pairMode: "auto" | "manual" = "auto";
let pairSeq = 0;

async function main() {
  if (!existsSync(join(uiDir, "index.html"))) throw new Error(`no built UI at ${uiDir} (run build:remote first)`);
  if (!existsSync(relayBin)) throw new Error(`no relay binary at ${relayBin} (cargo build -p pm-relay)`);
  const proto: Proto = await loadProtoNode();
  const cert = makeCert();
  const pwFile = join(tmp, "smtp.pw");
  writeFileSync(pwFile, "dev-password\n", { mode: 0o600 });
  const csp = `default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data:; media-src 'self' blob:; connect-src 'self' http://127.0.0.1:${P.relay} ws://127.0.0.1:${P.relay}; manifest-src 'self'; worker-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'`;

  fakeGithub().listen(P.gh, "127.0.0.1");
  fakeSmtp(cert).listen(P.smtp, "127.0.0.1");
  staticServer(csp).listen(P.app, "127.0.0.1");
  startRelay(cert.cert, pwFile);
  await waitRelay();
  log("relay up; signing the fake desktop in (about 6 s)...");
  const token = await desktopSignIn();
  gh.authorized = false; // the phone login in the e2e must authorize itself

  const dSign = proto.DeviceSigningKey.generate();
  const dKp = proto.Keypair.generate();
  const enr = await api("POST", "/v1/devices", { kind: "desktop", name: "Fake desktop", ed25519_pub: b64u(dSign.publicKey()), x25519_pub: b64u(dKp.publicKey()) }, token);
  const desktopId: string = enr.device.id;

  let proxy: ConstructorParameters<typeof FakeDesktop>[0]["proxy"] | undefined;
  const proxyUrl = arg("--proxy");
  if (proxyUrl) {
    proxy = {
      url: proxyUrl,
      token: arg("--proxy-token", "")!,
      origin: new URL(proxyUrl.replace(/^ws/, "http")).origin,
      wsFactory: (url, origin) => {
        const ws = new (WebSocket as any)(url, { headers: { Origin: origin } }) as WebSocket;
        const g: GatewayWs = { send: (s) => ws.send(s), close: () => ws.close(), onmessage: null, onclose: null, onopen: null };
        ws.onmessage = (ev) => g.onmessage?.(String(ev.data));
        ws.onclose = () => g.onclose?.();
        ws.onopen = () => g.onopen?.();
        return g;
      },
    };
  }

  const desktop = new FakeDesktop({
    proto,
    relayWsUrl: `ws://127.0.0.1:${P.relay}/v1/ws?role=desktop`,
    deviceId: desktopId,
    ed25519Seed: dSign.seed(),
    x25519Private: dKp.privateKey(),
    wsFactory: (url) => new WebSocket(url) as never,
    name: "Fake desktop",
    ...(proxy ? { proxy } : {}),
    log: (l) => log("desktop: " + l),
    onPairRequest: (info) => {
      if (pairMode === "auto") return true;
      return new Promise<boolean>((resolve) => pendingPairs.push({ id: ++pairSeq, pairId: info.pairId, sas: info.sas, resolve }));
    },
  });
  await desktop.connect();
  log(`desktop ${desktopId} online`);

  let lastShortCode: string | null = null;
  const control = createHttp(async (req: IncomingMessage, res: ServerResponse) => {
    const url = new URL(req.url ?? "/", "http://x");
    const q = url.searchParams;
    const send = (o: unknown, status = 200) => (res.writeHead(status, { "content-type": "application/json", "access-control-allow-origin": "*" }), res.end(JSON.stringify(o)));
    try {
      switch (`${req.method} ${url.pathname}`) {
        case "GET /state":
          return send({ relay: `http://127.0.0.1:${P.relay}`, app: `http://127.0.0.1:${P.app}`, desktopId, knownPhones: desktop.knownPhones.size, sessions: desktop.sessions.size, pairMode, pending: pendingPairs.map((p) => ({ id: p.id, sas: p.sas })), audit: desktop.audit, mails: mails.length });
        case "POST /offer": {
          // a pairing offer: QR link (XXpsk3) or short code (XX)
          const short = q.get("short") === "1";
          const pairId = crypto.getRandomValues(new Uint8Array(16));
          const psk = crypto.getRandomValues(new Uint8Array(32));
          const link = `http://127.0.0.1:${P.app}/p#127.0.0.1:${P.relay}.${b64u(pairId)}.${b64u(dKp.publicKey())}.${b64u(psk)}`;
          const offer = proto.PairingOffer.parseUrl(link);
          const pskHash = b64u(offer.pskHash());
          offer.free();
          const o = await api("POST", "/v1/offers", { desktop_device_id: desktopId, psk_hash: pskHash, ...(short ? { short_code: true } : {}) }, token);
          const pairHex = o.pair_id as string;
          desktop.offers.set(pairHex, short ? { pairId: pairHex, pattern: "XX" } : { pairId: pairHex, pattern: "XXpsk3", psk });
          lastShortCode = o.short_code ?? null;
          // the relay chose pair_id: rebuild the link with it
          const realLink = `http://127.0.0.1:${P.app}/p#127.0.0.1:${P.relay}.${b64u(Buffer.from(pairHex, "hex"))}.${b64u(dKp.publicKey())}.${b64u(psk)}`;
          return send({ link: short ? null : realLink, pairId: pairHex, shortCode: lastShortCode, expiresAt: o.expires_at });
        }
        case "POST /pair-mode":
          pairMode = q.get("mode") === "manual" ? "manual" : "auto";
          return send({ pairMode });
        case "POST /pending/decide": {
          const p = pendingPairs.shift();
          if (!p) return send({ error: "none pending" }, 404);
          p.resolve(q.get("allow") === "1");
          return send({ ok: true, sas: p.sas });
        }
        case "POST /github/authorize":
          gh.authorized = q.get("on") !== "0";
          return send({ authorized: gh.authorized });
        case "GET /mail/last": {
          const to = q.get("to") ?? "";
          const m = [...mails].reverse().find((x) => !to || x.to.toLowerCase() === to.toLowerCase());
          if (!m) return send({ error: "no mail" }, 404);
          const code = /\b(\d{8})\b/.exec(m.body)?.[1] ?? null;
          const link = /(https?:\/\/\S+)/.exec(m.body)?.[1] ?? null;
          return send({ to: m.to, code, link, at: m.at });
        }
        case "POST /approval": {
          const id = desktop.injectApproval(q.get("dangerous") === "1", q.get("command") ?? undefined);
          return send({ id });
        }
        case "POST /confirm":
          return send({ ok: desktop.confirmOnDesktop(q.get("id") ?? "", q.get("allow") !== "0") });
        case "GET /audit":
          return send({ audit: desktop.audit });
        case "POST /revoke-phones": {
          const l = await api("GET", "/v1/devices", undefined, token);
          const phones = (l.devices as Array<{ id: string; kind: string }>).filter((d) => d.kind === "phone");
          for (const p of phones) await api("DELETE", `/v1/devices/${p.id}`, undefined, token);
          return send({ revoked: phones.length });
        }
        case "POST /forget-phones":
          desktop.knownPhones.clear();
          return send({ ok: true });
        case "POST /relay/restart": {
          relay?.kill("SIGTERM");
          await sleep(300);
          startRelay(cert.cert, pwFile);
          await waitRelay();
          setTimeout(() => void desktop.connect().catch(() => {}), 500);
          return send({ ok: true });
        }
        case "GET /relay-log":
          return send({ log: relayLog.join("").slice(-4000) });
        default:
          return send({ error: "not found" }, 404);
      }
    } catch (e) {
      return send({ error: String(e instanceof Error ? e.message : e) }, 500);
    }
  });
  control.listen(P.ctl, "127.0.0.1");
  log(`READY app=http://127.0.0.1:${P.app} relay=http://127.0.0.1:${P.relay} control=http://127.0.0.1:${P.ctl} desktop=${desktopId}`);
  const shutdown = () => {
    relay?.kill("SIGTERM");
    process.exit(0);
  };
  process.on("SIGINT", shutdown);
  process.on("SIGTERM", shutdown);
}

main().catch((e) => {
  console.error("[dev-stack] failed:", e instanceof Error ? e.message : e);
  relay?.kill("SIGTERM");
  process.exit(1);
});
