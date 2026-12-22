/* Polymind remote service worker.
 * - Caches ONLY the static app shell listed at build time (hashed assets, index.html, icons). Never API calls, never the relay
 *   WebSocket, never config.json: the relay origin is cross-origin and is not intercepted at all.
 * - Update flow: a new worker waits; the page shows "new version" and posts SKIP_WAITING when the user taps it.
 * - Push (Phase 2 stub): shows a FIXED local string. The push body is never rendered, only validated for its kind and
 *   computer id (docs/REMOTE_ACCESS.md section 5). No subscription is made here; that needs relay push support.
 * The two placeholders in the constants below are replaced by the build (vite.remote.config.ts). */
const BUILD_ID = "__BUILD_ID__";
const PRECACHE = __PRECACHE__;
const CACHE = "pm-shell-" + BUILD_ID;

self.addEventListener("install", (event) => {
  event.waitUntil(caches.open(CACHE).then((c) => c.addAll(PRECACHE)));
});

self.addEventListener("message", (event) => {
  if (event.data && event.data.type === "SKIP_WAITING") self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    (async () => {
      for (const k of await caches.keys()) if (k.startsWith("pm-shell-") && k !== CACHE) await caches.delete(k);
      await self.clients.claim();
    })(),
  );
});

self.addEventListener("fetch", (event) => {
  const req = event.request;
  if (req.method !== "GET") return;
  const url = new URL(req.url);
  if (url.origin !== self.location.origin) return; // relay API and WSS are cross-origin: untouched
  if (url.pathname === "/config.json" || url.pathname === "/sw.js") return;
  if (req.mode === "navigate") {
    // SPA shell, also for /p (the pairing link): network first so a deploy is picked up, cached shell when offline.
    event.respondWith(
      fetch(req).catch(async () => (await caches.match("/index.html")) || Response.error()),
    );
    return;
  }
  if (PRECACHE.includes(url.pathname)) {
    event.respondWith(caches.match(req).then((hit) => hit || fetch(req)));
  }
});

const KINDS = ["approval", "run_done", "council_done", "automation_failed"];
const TEXT = {
  en: { title: "Polymind", approval: "An approval is waiting", other: "Something needs your attention" },
  tr: { title: "Polymind", approval: "Bir onay bekliyor", other: "Dikkatinizi bekleyen bir şey var" },
};

self.addEventListener("push", (event) => {
  let kind = "approval";
  let computer = "";
  try {
    const d = event.data ? event.data.json() : {};
    if (d && d.v === 1 && KINDS.includes(d.k)) kind = d.k;
    if (d && typeof d.c === "string" && /^[0-9a-f]{32}$/.test(d.c)) computer = d.c;
  } catch (_) {
    /* fixed string below */
  }
  const lang = (self.navigator.language || "en").toLowerCase().startsWith("tr") ? "tr" : "en";
  const t = TEXT[lang];
  event.waitUntil(self.registration.showNotification(t.title, { body: kind === "approval" ? t.approval : t.other, tag: computer || "polymind", data: { c: computer, k: kind } }));
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const c = event.notification.data && event.notification.data.c;
  const target = c && /^[0-9a-f]{32}$/.test(c) ? "/#/c/" + c + "/approvals" : "/";
  event.waitUntil(
    (async () => {
      const all = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      for (const w of all) {
        if ("focus" in w) {
          await w.focus();
          if ("navigate" in w) await w.navigate(target).catch(() => {});
          return;
        }
      }
      await self.clients.openWindow(target);
    })(),
  );
});
