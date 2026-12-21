// Mock backend: app, projects, sessions, messages, runs, checkpoints, agents, slash commands.
// Simulates a realistic streamed agent run through the mock event bus.
import type { Handler } from "./mock";
import type {
  AgentProfile, AppSettings, Checkpoint, ContentPart, CreateSessionArgs, Message, PermissionDecision, Project, RoutingPrefs,
  SendMessageArgs, SessionMeta, RunTeamArgs, RouteTarget, AgentMode,
} from "./types";
import { emit } from "./mock-bus";

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
let seq = 100;
const nid = (p: string) => `${p}-${(seq++).toString(36)}${Math.random().toString(36).slice(2, 5)}`;
const now = () => Date.now();
const MIN = 60_000, HOUR = 3_600_000, DAY = 86_400_000;

const routing: RoutingPrefs = { sort: "free_first", order: [], only: [], ignore: [], allowFallbacks: true, requireCapabilities: true, freeOnly: false };
const mt = (model: string): RouteTarget => ({ type: "model", model, fallbacks: [] });
const SONNET = "anthropic/claude-sonnet-4-5", GPT = "openai/gpt-5", GEMINI = "gemini/gemini-2.5-pro", LLAMA = "groq/llama-3.3-70b", NIM = "nim/deepseek-r1";

let settings: AppSettings = {
  theme: "dark", language: "tr", defaultTarget: { type: "auto", tags: ["free"] }, defaultPlanTarget: null, routing,
  autoApprove: { readProject: true, readAll: false, editProject: false, editAll: false, executeSafe: true, executeAll: false, browser: false, network: false, mcp: false, mcpToolAllowlist: [], notify: true, yolo: false },
  checkpointsEnabled: true, globalInstructions: "",
  aliases: [
    { handle: "claude", target: mt(SONNET) }, { handle: "gpt", target: mt(GPT) }, { handle: "gemini", target: mt(GEMINI) },
    { handle: "deepseek", target: mt(NIM) }, { handle: "groq", target: mt(LLAMA) }, { handle: "local", target: mt("ollama/qwen2.5-coder:7b") }, { handle: "free", target: { type: "auto", tags: ["free"] } },
  ],
  mediaOutputDir: null, sendWithEnter: true,
};

const agents: AgentProfile[] = [
  { id: "ag-reviewer", handle: "reviewer", name: "Code Reviewer", description: "Hataları ve stil sorunlarını bulur", target: mt(SONNET), systemPrompt: "", tools: [], mcpServers: [], color: "#8b7bff", icon: null, builtin: true },
  { id: "ag-researcher", handle: "researcher", name: "Researcher", description: "Web ve dokümanlarda araştırma yapar", target: mt(GEMINI), systemPrompt: "", tools: [], mcpServers: [], color: "#22d3ee", icon: null, builtin: true },
  { id: "ag-architect", handle: "architect", name: "Architect", description: "Tasarım ve plan çıkarır", target: mt(NIM), systemPrompt: "", tools: [], mcpServers: [], color: "#fbbf24", icon: null, builtin: true },
];

const projects: Project[] = [
  { id: "p1", name: "polymind", path: "C:/dev/polymind", createdAt: now() - 30 * DAY, lastOpenedAt: now() - HOUR },
  { id: "p2", name: "shop-api", path: "C:/work/shop-api", createdAt: now() - 12 * DAY, lastOpenedAt: now() - 2 * DAY },
];

const FILES = ["Cargo.toml", "README.md", "crates/pm-router/src/lib.rs", "crates/pm-router/src/fallback.rs", "crates/pm-engine/src/agent.rs", "crates/pm-store/src/sqlite.rs", "apps/desktop/src/App.tsx", "apps/desktop/package.json", "src/orders/handler.ts", "src/orders/pagination.ts", "package.json"];

// ------------------------------------------------------------------ seed
const sessions = new Map<string, SessionMeta>();
const messages: Record<string, Message[]> = {};
const checkpoints: Record<string, Checkpoint[]> = {};

function mkSession(p: Partial<SessionMeta> & { id: string; title: string }): SessionMeta {
  const s: SessionMeta = {
    projectId: null, parentId: null, parentMessageId: null, kind: "chat", cwd: null, target: mt(SONNET), planTarget: null, compareModels: [], agentProfileId: null,
    mode: "act", routing, autoApprove: null, createdAt: now() - DAY, updatedAt: now() - HOUR, archived: false, pinned: false, costUsd: 0, totalTokens: 0, ...p,
  };
  sessions.set(s.id, s);
  messages[s.id] ??= [];
  return s;
}
const U = (text: string, at: number, extra: ContentPart[] = []): Message => ({ id: nid("m"), role: "user", parts: [...extra, { type: "text", text }], createdAt: at });
const A = (parts: ContentPart[], at: number, model = SONNET, agent?: string): Message => ({ id: nid("m"), role: "assistant", parts, model, agent: agent ?? null, createdAt: at });
const TR = (callId: string, name: string, content: string, at: number, isError = false): Message => ({ id: nid("m"), role: "tool", parts: [{ type: "tool_result", callId, name, content, isError }], createdAt: at });

function svgDataUrl(): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="420" height="200" viewBox="0 0 420 200"><rect width="420" height="200" rx="10" fill="#1b1b21"/><rect x="0" y="0" width="420" height="28" fill="#23232b"/><circle cx="16" cy="14" r="5" fill="#f87171"/><circle cx="32" cy="14" r="5" fill="#fbbf24"/><circle cx="48" cy="14" r="5" fill="#34d399"/><g fill="#8b7bff"><rect x="24" y="52" width="150" height="12" rx="3"/><rect x="24" y="76" width="260" height="10" rx="3" opacity=".5"/><rect x="24" y="96" width="220" height="10" rx="3" opacity=".5"/></g><rect x="24" y="130" width="120" height="34" rx="8" fill="#22d3ee"/></svg>`;
  return "data:image/svg+xml;base64," + btoa(svg);
}

const DIFF_ROUTER = `--- a/crates/pm-router/src/fallback.rs
+++ b/crates/pm-router/src/fallback.rs
@@ -12,7 +12,8 @@ impl KeyPool {
-    const COOLDOWN: Duration = Duration::from_secs(60);
+    pub fn cooldown(&self) -> Duration {
+        Duration::from_secs(self.cfg.cooldown_secs.unwrap_or(60))
+    }

     pub fn mark_rate_limited(&mut self, label: &str) {
-        self.until.insert(label.into(), Instant::now() + Self::COOLDOWN);
+        self.until.insert(label.into(), Instant::now() + self.cooldown());
     }`;

function seed() {
  const t0 = now();
  const main = mkSession({ id: "s-main", projectId: "p1", cwd: projects[0].path, title: "Router fallback cooldown yapılandırılabilir olsun", pinned: true, createdAt: t0 - 3 * HOUR, updatedAt: t0 - 5 * MIN, costUsd: 0.042, totalTokens: 18400 });
  const u1 = U("Router'daki fallback mantığını incele ve cooldown süresini yapılandırılabilir yap. Testleri de çalıştır.", t0 - 3 * HOUR, [{ type: "file", path: "crates/pm-router/src/fallback.rs", text: "" }]);
  const a1id = nid("m"), a2id = nid("m"), a3id = nid("m"), a4id = nid("m");
  const a1: Message = { id: a1id, role: "assistant", model: SONNET, agent: null, createdAt: t0 - 3 * HOUR + 4000, parts: [
    { type: "thinking", text: "Önce fallback.rs dosyasını okuyup COOLDOWN sabitinin nerelerde kullanıldığına bakmalıyım. Sonra yapılandırma yapısına bir `cooldown_secs` alanı eklemek gerekir." },
    { type: "text", text: "Önce mevcut fallback uygulamasına bakıyorum.\n\n```rust\nconst COOLDOWN: Duration = Duration::from_secs(60);\n```\n\nSabit değer anahtar havuzunda sert kodlanmış; bunu `RoutingPrefs` üzerinden okunabilir hale getireceğim." },
    { type: "tool_call", id: "c1", name: "read_file", arguments: { path: "crates/pm-router/src/fallback.rs" } },
    { type: "tool_call", id: "c2", name: "grep", arguments: { pattern: "COOLDOWN", path: "crates/" } },
  ] };
  const a2: Message = { id: a2id, role: "assistant", model: SONNET, agent: null, createdAt: t0 - 3 * HOUR + 9000, parts: [
    { type: "text", text: "Sabit yalnızca iki yerde kullanılıyor. Yapılandırma alanını ekleyip testleri çalıştırıyorum; paralelde bir alt ajan sınır durumlarını inceleyecek." },
    { type: "tool_call", id: "c3", name: "edit_file", arguments: { path: "crates/pm-router/src/fallback.rs", diff: DIFF_ROUTER } },
    { type: "tool_call", id: "c4", name: "bash", arguments: { command: "cargo test -p pm-router" } },
    { type: "tool_call", id: "c5", name: "spawn_agent", arguments: { agent: "reviewer", task: "cooldown değişikliğinin sınır durumlarını incele", model: SONNET } },
    { type: "tool_call", id: "c6", name: "web_fetch", arguments: { url: "https://docs.rs/tokio/latest/tokio/time/struct.Instant.html" } },
    { type: "tool_call", id: "c7", name: "screenshot", arguments: { target: "desktop" } },
  ] };
  const a3: Message = { id: a3id, role: "assistant", model: SONNET, agent: null, createdAt: t0 - 3 * HOUR + 20000, parts: [
    { type: "text", text: "Tamamlandı. Özet:\n\n| Dosya | Değişiklik |\n|---|---|\n| `fallback.rs` | `COOLDOWN` sabiti yerine `cooldown()` |\n| `config.rs` | yeni `cooldown_secs: Option<u64>` |\n\n- Varsayılan **60 sn** korunuyor\n- `cargo test -p pm-router`: 14 test geçti\n- Alt ajan 1 uyarı buldu: `Instant` overflow kontrolü\n\n```toml\n[routing]\ncooldown_secs = 120\n```" },
  ] };
  const u2 = U("Harika. Şimdi aynı değişikliği Groq anahtarları için ayrı ayarlanabilir yap.", t0 - 40 * MIN);
  const sys: Message = { id: nid("m"), role: "system", parts: [{ type: "text", text: "Model değişti: anthropic/claude-sonnet-4-5 → groq/llama-3.3-70b (rate limit)" }], createdAt: t0 - 39 * MIN };
  const a4: Message = { id: a4id, role: "assistant", model: LLAMA, agent: null, createdAt: t0 - 38 * MIN, parts: [{ type: "text", text: "Groq için `per_provider_cooldown` haritası ekleyebiliriz: `{ groq = 30, nim = 90 }`. Plan modunda tasarımı çıkarıp onayına sunayım mı?" }] };
  messages[main.id] = [u1, a1, TR("c1", "read_file", "pub struct KeyPool {\n    until: HashMap<String, Instant>,\n    cfg: PoolConfig,\n}\n// ... 212 lines", a1.createdAt + 500), TR("c2", "grep", "crates/pm-router/src/fallback.rs:12:    const COOLDOWN: Duration = Duration::from_secs(60);\ncrates/pm-router/src/fallback.rs:18:        self.until.insert(label.into(), Instant::now() + Self::COOLDOWN);", a1.createdAt + 900),
    a2, TR("c3", "edit_file", "OK: 1 değişiklik uygulandı", a2.createdAt + 500), TR("c4", "bash", "   Compiling pm-router v0.1.0\n    Finished `test` profile in 4.21s\n     Running unittests src/lib.rs\n\nrunning 14 tests\ntest fallback::cooldown_default ... ok\ntest fallback::cooldown_custom ... ok\n\ntest result: ok. 14 passed; 0 failed", a2.createdAt + 4000),
    TR("c5", "spawn_agent", JSON.stringify({ sessionId: "s-agent1" }), a2.createdAt + 5000), TR("c6", "web_fetch", "Instant: A measurement of a monotonically nondecreasing clock. Opaque and useful only with Duration.", a2.createdAt + 6000), TR("c7", "screenshot", svgDataUrl(), a2.createdAt + 7000),
    a3, u2, sys, a4];
  checkpoints[main.id] = [{ id: "cp-1", sessionId: main.id, messageId: a3id, commit: "a1b2c3d", createdAt: a3.createdAt + 100, filesChanged: 3, label: "Cooldown yapılandırması" }];

  mkSession({ id: "s-sub1", projectId: "p1", parentId: "s-main", parentMessageId: a2id, kind: "sub_chat", cwd: projects[0].path, title: "Cooldown için edge-case testleri", createdAt: t0 - 2 * HOUR, updatedAt: t0 - 90 * MIN });
  messages["s-sub1"] = [U("cooldown_secs = 0 ve çok büyük değerler için test senaryoları öner.", t0 - 2 * HOUR), A([{ type: "text", text: "Önerilen senaryolar:\n1. `0` → cooldown kapalı\n2. `u64::MAX` → saturating add\n3. Eş zamanlı iki 429" }], t0 - 2 * HOUR + 3000)];
  mkSession({ id: "s-agent1", projectId: "p1", parentId: "s-main", parentMessageId: a2id, kind: "sub_agent", cwd: projects[0].path, title: "reviewer: sınır durumları", agentProfileId: "ag-reviewer", createdAt: t0 - 3 * HOUR + 10000, updatedAt: t0 - 3 * HOUR + 18000 });
  messages["s-agent1"] = [U("cooldown değişikliğinin sınır durumlarını incele", t0 - 3 * HOUR + 10000), A([{ type: "text", text: "`Instant::now() + duration` taşabilir. `checked_add` kullan." }], t0 - 3 * HOUR + 15000, SONNET, "reviewer")];

  const cmp = mkSession({ id: "s-compare", projectId: "p1", cwd: projects[0].path, kind: "compare", title: "Rust async hata yönetimi", compareModels: [SONNET, GPT, GEMINI], createdAt: t0 - 5 * HOUR, updatedAt: t0 - 4 * HOUR });
  const cu = U("Rust'ta async fonksiyonlarda hata yönetimi için en iyi pratik nedir? Kısa cevapla.", t0 - 4 * HOUR);
  messages[cmp.id] = [cu,
    A([{ type: "text", text: "`thiserror` ile kütüphane hataları, `anyhow` ile uygulama hataları. `?` operatörü ve `Result<T, E>` döndür; `tokio::spawn` içinde `JoinError`'u da ele al." }], t0 - 4 * HOUR + 3000, SONNET),
    A([{ type: "text", text: "Hata türlerini `enum` ile tanımla (`thiserror`), `?` ile yay. Üst katmanda `anyhow::Context` ekle." }], t0 - 4 * HOUR + 2500, GPT),
    A([{ type: "text", text: "1. `thiserror`\n2. `?`\n3. `tracing` ile logla\n\n```rust\nasync fn run() -> anyhow::Result<()> { Ok(()) }\n```" }], t0 - 4 * HOUR + 3500, GEMINI)];

  mkSession({ id: "s-team", projectId: "p1", cwd: projects[0].path, kind: "team", title: "Ekip: caching stratejisi", createdAt: t0 - 26 * HOUR, updatedAt: t0 - 25 * HOUR });
  messages["s-team"] = [U("Router için önbellek stratejisi öner.", t0 - 26 * HOUR), A([{ type: "text", text: "**Konsey sonucu:** İstek-özet anahtarlı LRU önbellek + TTL 5 dk." }], t0 - 26 * HOUR + 9000, SONNET)];
  mkSession({ id: "s-team-a", projectId: "p1", parentId: "s-team", kind: "sub_agent", title: "architect", agentProfileId: "ag-architect", createdAt: t0 - 26 * HOUR + 1000, updatedAt: t0 - 26 * HOUR + 5000 });
  mkSession({ id: "s-team-b", projectId: "p1", parentId: "s-team", kind: "sub_agent", title: "researcher", agentProfileId: "ag-researcher", createdAt: t0 - 26 * HOUR + 1200, updatedAt: t0 - 26 * HOUR + 6000 });

  mkSession({ id: "s-api", projectId: "p2", cwd: projects[1].path, title: "/orders için sayfalama ekle", createdAt: t0 - 2 * DAY, updatedAt: t0 - 2 * DAY, target: mt(GPT) });
  messages["s-api"] = [U("/orders endpoint'ine cursor tabanlı sayfalama ekle.", t0 - 2 * DAY), A([{ type: "text", text: "Cursor için `createdAt` + `id` birleşik anahtarı kullanacağım." }, { type: "tool_call", id: "d1", name: "read_file", arguments: { path: "src/orders/handler.ts" } }], t0 - 2 * DAY + 2000, GPT), TR("d1", "read_file", "export async function listOrders(req) { /* ... */ }", t0 - 2 * DAY + 2500)];
  mkSession({ id: "s-api2", projectId: "p2", cwd: projects[1].path, title: "Docker compose hatası", createdAt: t0 - 5 * DAY, updatedAt: t0 - 5 * DAY, target: { type: "auto", tags: ["free"] } });
  mkSession({ id: "s-misc", title: "Hızlı soru: regex", createdAt: t0 - 9 * HOUR, updatedAt: t0 - 8 * HOUR, target: mt(LLAMA) });
  messages["s-misc"] = [U("E-posta doğrulayan kısa bir regex yaz.", t0 - 9 * HOUR), A([{ type: "text", text: "```regex\n^[^\\s@]+@[^\\s@]+\\.[^\\s@]+$\n```" }], t0 - 9 * HOUR + 1500, LLAMA)];
}
seed();

// ------------------------------------------------------------------ run simulation
interface RunState { cancelled: boolean; sessionId: string }
const runStates = new Map<string, RunState>();
const permWaiters = new Map<string, { resolve: (d: PermissionDecision) => void; runId: string }>();
class Cancelled extends Error {}

function complete(sessionId: string, msg: Message) {
  (messages[sessionId] ??= []).push(msg);
  emit({ type: "message_completed", sessionId, message: msg });
}
function touch(sessionId: string, patch: Partial<SessionMeta> = {}) {
  const s = sessions.get(sessionId); if (!s) return;
  Object.assign(s, { updatedAt: now() }, patch);
  emit({ type: "session_updated", session: { ...s } });
}

async function streamTo(st: RunState, runId: string, sessionId: string, messageId: string, kind: "text" | "thinking", text: string, speed = 1) {
  const words = text.split(/(?<=\s)/);
  for (let i = 0; i < words.length; i += 3) {
    if (st.cancelled) throw new Cancelled();
    emit({ type: kind === "text" ? "text_delta" : "thinking_delta", runId, sessionId, messageId, text: words.slice(i, i + 3).join("") });
    await sleep(28 / speed);
  }
}
async function wait(st: RunState, ms: number) {
  const end = now() + ms;
  while (now() < end) { if (st.cancelled) throw new Cancelled(); await sleep(Math.min(60, end - now())); }
  if (st.cancelled) throw new Cancelled();
}

function replyFor(text: string, model: string): string {
  const short = model.split("/").pop();
  return `**${short}** burada. Sorunuz: _“${text.slice(0, 80)}”_\n\nKısa bir cevap:\n\n1. Önce mevcut durumu netleştirin\n2. Küçük, test edilebilir adımlara bölün\n3. Her adımdan sonra doğrulayın\n\n\`\`\`ts\nconst result = await run(task);\nconsole.log(result);\n\`\`\``;
}

interface SimOpts { sessionId: string; text: string; model?: string | null; agent?: string | null; parentRunId?: string | null; skipUser?: boolean; light?: boolean; mode?: AgentMode; userAlreadyAdded?: boolean }

async function simulateRun(o: SimOpts): Promise<void> {
  const s = sessions.get(o.sessionId)!;
  const model = o.model ?? (s.target.type === "model" ? s.target.model : "groq/llama-3.3-70b");
  const mode = o.mode ?? s.mode;
  const runId = nid("run");
  const st: RunState = { cancelled: false, sessionId: o.sessionId };
  runStates.set(runId, st);
  emit({ type: "run_started", runId, sessionId: o.sessionId, model, parentRunId: o.parentRunId ?? null, agent: o.agent ?? null, mode });
  if (!o.skipUser && !o.userAlreadyAdded) complete(o.sessionId, U(o.text, now()));
  if (s.title === "" || s.title === "Yeni sohbet") touch(o.sessionId, { title: o.text.slice(0, 48) });

  let cur: Message = { id: nid("m"), role: "assistant", parts: [], model, agent: o.agent ?? null, createdAt: now() };
  const push = (p: ContentPart) => cur.parts.push(p);
  const finishStep = () => { const m = cur; complete(o.sessionId, m); cur = { id: nid("m"), role: "assistant", parts: [], model, agent: o.agent ?? null, createdAt: now() }; return m; };
  let tokens = 0;
  try {
    await wait(st, 350);
    if (o.light || mode === "plan") {
      const think = mode === "plan" ? "Plan modundayım: dosyaları değiştirmeden bir plan çıkarmalıyım." : "Soruyu kısaca yanıtlayacağım.";
      await streamTo(st, runId, o.sessionId, cur.id, "thinking", think, 1.5); push({ type: "thinking", text: think });
      const body = mode === "plan" && !o.light
        ? `## Plan\n\n1. \`fallback.rs\` içindeki sabiti yapılandırmaya taşı\n2. \`PoolConfig\` içine \`cooldown_secs\` ekle\n3. Testleri güncelle\n4. Belgeleri yaz\n\n> Onaylarsan **Eylem** moduna geçip uygularım.`
        : replyFor(o.text, model);
      await streamTo(st, runId, o.sessionId, cur.id, "text", body); push({ type: "text", text: body });
      tokens = body.length / 3;
      finishStep();
    } else {
      emit({ type: "status", topic: "todos", payload: { sessionId: o.sessionId, items: [
        { id: "1", text: "Mevcut kodu oku", status: "in_progress" }, { id: "2", text: "Değişikliği uygula", status: "pending" }, { id: "3", text: "Testleri çalıştır", status: "pending" }] } });
      const th = "Önce ilgili dosyayı okuyup değişikliğin kapsamını anlamalıyım.";
      await streamTo(st, runId, o.sessionId, cur.id, "thinking", th, 1.5); push({ type: "thinking", text: th });
      const t1 = `“${o.text.slice(0, 60)}” için önce ilgili dosyaya bakıyorum.\n\n`;
      await streamTo(st, runId, o.sessionId, cur.id, "text", t1); push({ type: "text", text: t1 });
      const c1 = nid("call");
      emit({ type: "tool_call_started", runId, sessionId: o.sessionId, messageId: cur.id, callId: c1, name: "read_file", input: { path: "src/lib.rs" }, summary: "src/lib.rs" });
      push({ type: "tool_call", id: c1, name: "read_file", arguments: { path: "src/lib.rs" } });
      await wait(st, 600);
      const out1 = "pub fn run() {\n    // ...\n}\n";
      emit({ type: "tool_call_finished", runId, sessionId: o.sessionId, callId: c1, output: out1, isError: false });
      finishStep(); complete(o.sessionId, TR(c1, "read_file", out1, now()));

      const t2 = "Dosya net. Değişikliği yapıp testleri çalıştırıyorum.\n";
      await streamTo(st, runId, o.sessionId, cur.id, "text", t2); push({ type: "text", text: t2 });
      const c2 = nid("call"), c3 = nid("call");
      const wArgs = { path: "crates/pm-router/src/fallback.rs", diff: DIFF_ROUTER };
      emit({ type: "tool_call_started", runId, sessionId: o.sessionId, messageId: cur.id, callId: c3, name: "edit_file", input: wArgs, summary: wArgs.path });
      push({ type: "tool_call", id: c3, name: "edit_file", arguments: wArgs });
      const reqId = nid("perm");
      const decision = await new Promise<PermissionDecision>((resolve) => {
        permWaiters.set(reqId, { resolve, runId });
        emit({ type: "permission_requested", request: { id: reqId, sessionId: o.sessionId, runId, tool: "edit_file", input: wArgs, risk: "write", summary: `${wArgs.path} dosyasını düzenle`, diff: DIFF_ROUTER } });
      });
      permWaiters.delete(reqId);
      emit({ type: "permission_resolved", requestId: reqId, allowed: decision.type !== "deny" });
      if (st.cancelled) throw new Cancelled();
      const denied = decision.type === "deny";
      const out3 = denied ? `Kullanıcı reddetti${decision.reason ? ": " + decision.reason : ""}` : "OK: 1 değişiklik uygulandı";
      await wait(st, 300);
      emit({ type: "tool_call_finished", runId, sessionId: o.sessionId, callId: c3, output: out3, isError: denied, metadata: { diff: DIFF_ROUTER } });
      emit({ type: "tool_call_started", runId, sessionId: o.sessionId, messageId: cur.id, callId: c2, name: "bash", input: { command: "cargo test -p pm-router" }, summary: "cargo test -p pm-router" });
      push({ type: "tool_call", id: c2, name: "bash", arguments: { command: "cargo test -p pm-router" } });
      const lines = ["   Compiling pm-router v0.1.0", "    Finished `test` profile [unoptimized] in 3.8s", "     Running unittests src/lib.rs", "", "running 14 tests", "test fallback::cooldown_default ... ok", "test fallback::cooldown_custom ... ok", "test router::free_first ... ok", "", "test result: ok. 14 passed; 0 failed"];
      for (const l of lines) { emit({ type: "tool_call_progress", runId, sessionId: o.sessionId, callId: c2, text: l }); await wait(st, 170); }
      emit({ type: "tool_call_finished", runId, sessionId: o.sessionId, callId: c2, output: lines.join("\n"), isError: false });
      finishStep(); complete(o.sessionId, TR(c3, "edit_file", out3, now(), denied)); complete(o.sessionId, TR(c2, "bash", lines.join("\n"), now()));
      emit({ type: "status", topic: "todos", payload: { sessionId: o.sessionId, items: [
        { id: "1", text: "Mevcut kodu oku", status: "done" }, { id: "2", text: "Değişikliği uygula", status: denied ? "pending" : "done" }, { id: "3", text: "Testleri çalıştır", status: "done" }] } });

      const t3 = denied ? "Değişikliği uygulamadım. Farklı bir yaklaşım istersen söyle.\n" : "Değişiklik uygulandı ve **14 test** geçti.\n\n- `cooldown()` artık yapılandırmadan okuyor\n- Varsayılan 60 sn korunuyor\n\n```toml\n[routing]\ncooldown_secs = 120\n```\n";
      await streamTo(st, runId, o.sessionId, cur.id, "text", t3); push({ type: "text", text: t3 });
      tokens = 900;
      const last = finishStep();
      if (!denied) {
        const cp: Checkpoint = { id: nid("cp"), sessionId: o.sessionId, messageId: last.id, commit: Math.random().toString(16).slice(2, 9), createdAt: now(), filesChanged: 1, label: null };
        (checkpoints[o.sessionId] ??= []).push(cp);
        emit({ type: "checkpoint_created", sessionId: o.sessionId, checkpoint: cp });
      }
    }
    emit({ type: "usage_updated", runId, sessionId: o.sessionId, model, usage: { inputTokens: 1200, outputTokens: Math.round(tokens), cachedInputTokens: 0, reasoningTokens: 0 }, costUsd: model.startsWith("anthropic") || model.startsWith("openai") ? 0.004 : 0 });
    emit({ type: "run_finished", runId, sessionId: o.sessionId, stopReason: "end_turn", usage: null });
    touch(o.sessionId);
  } catch (e) {
    if (e instanceof Cancelled) {
      if (cur.parts.length) complete(o.sessionId, cur);
      emit({ type: "run_finished", runId, sessionId: o.sessionId, stopReason: "cancelled", error: null, usage: null });
    } else {
      emit({ type: "run_finished", runId, sessionId: o.sessionId, stopReason: "error", error: String(e), usage: null });
    }
  } finally { runStates.delete(runId); }
}

function startRun(o: SimOpts): string {
  void simulateRun(o);
  return nid("run");
}

// ------------------------------------------------------------------ handlers
const clone = <T,>(x: T): T => JSON.parse(JSON.stringify(x));

export const handlers: Record<string, Handler> = {
  get_settings: () => clone(settings),
  update_settings: ({ settings: s }) => { settings = clone(s); return clone(settings); },
  app_info: () => ({ version: "0.1.0", dataDir: "C:/Users/me/AppData/Roaming/dev.polymind.desktop", platform: /Mac/.test(navigator.platform) ? "macos" : "windows" }),

  list_projects: () => clone(projects),
  add_project: ({ path }) => {
    const name = String(path).replace(/[\\/]+$/, "").split(/[\\/]/).pop() || String(path);
    const ex = projects.find((p) => p.path === path); if (ex) return clone(ex);
    const p: Project = { id: nid("p"), name, path, createdAt: now(), lastOpenedAt: now() }; projects.push(p); return clone(p);
  },
  remove_project: ({ id }) => { const i = projects.findIndex((p) => p.id === id); if (i >= 0) projects.splice(i, 1); },
  list_files: ({ root, query }) => {
    const q = String(query ?? "").toLowerCase();
    return FILES.filter((f) => !q || f.toLowerCase().includes(q)).slice(0, 20).map((f) => ({ path: `${root}/${f}`, name: f.split("/").pop()!, isDir: false }));
  },

  list_sessions: ({ projectId, includeArchived }) =>
    clone([...sessions.values()].filter((s) => (!projectId || s.projectId === projectId) && (includeArchived || !s.archived))),
  create_session: ({ args }: { args: CreateSessionArgs }) => {
    const s = mkSession({
      id: nid("s"), title: args.title ?? "", projectId: args.projectId ?? null, parentId: args.parentId ?? null, parentMessageId: args.parentMessageId ?? null,
      kind: args.kind ?? "chat", cwd: args.cwd ?? null, target: args.target ?? clone(settings.defaultTarget), compareModels: args.compareModels ?? [], agentProfileId: args.agentProfileId ?? null,
      createdAt: now(), updatedAt: now(),
    });
    return clone(s);
  },
  update_session: ({ session }) => { sessions.set(session.id, { ...session, updatedAt: now() }); return clone(sessions.get(session.id)); },
  delete_session: ({ id }) => {
    const kill = new Set([id]); let g = true;
    while (g) { g = false; for (const s of sessions.values()) if (s.parentId && kill.has(s.parentId) && !kill.has(s.id)) { kill.add(s.id); g = true; } }
    kill.forEach((k) => { sessions.delete(k); delete messages[k]; delete checkpoints[k]; });
  },
  fork_session: ({ sessionId, messageId }) => {
    const src = sessions.get(sessionId)!;
    const list = messages[sessionId] ?? []; const i = list.findIndex((m) => m.id === messageId);
    const s = mkSession({ ...clone(src), id: nid("s"), title: src.title + " (fork)", pinned: false, parentId: null, createdAt: now(), updatedAt: now() });
    messages[s.id] = clone(list.slice(0, i + 1));
    return clone(s);
  },
  get_messages: ({ sessionId }) => clone(messages[sessionId] ?? []),
  search_messages: ({ query }) => {
    const q = String(query).toLowerCase(); const out: [SessionMeta, Message][] = [];
    for (const [sid, list] of Object.entries(messages)) for (const m of list) {
      const txt = m.parts.map((p) => (p.type === "text" ? p.text : "")).join(" ");
      if (txt.toLowerCase().includes(q) && sessions.get(sid)) { out.push([clone(sessions.get(sid)!), clone(m)]); break; }
    }
    return out.slice(0, 30);
  },

  send_message: ({ args }: { args: SendMessageArgs }) => {
    const s = sessions.get(args.sessionId)!;
    if (s.kind === "compare") {
      complete(s.id, U(args.text, now()));
      s.compareModels.forEach((m) => void simulateRun({ sessionId: s.id, text: args.text, model: m, light: true, userAlreadyAdded: true }));
      return "compare";
    }
    return startRun({ sessionId: args.sessionId, text: args.text, mode: args.mode ?? undefined });
  },
  edit_and_resend: ({ sessionId, messageId, text }) => {
    const list = messages[sessionId] ?? []; const i = list.findIndex((m) => m.id === messageId);
    if (i >= 0) messages[sessionId] = list.slice(0, i);
    return startRun({ sessionId, text });
  },
  regenerate: ({ sessionId }) => {
    const list = messages[sessionId] ?? [];
    while (list.length && list[list.length - 1].role !== "user") list.pop();
    const last = list[list.length - 1];
    return startRun({ sessionId, text: last ? last.parts.map((p) => (p.type === "text" ? p.text : "")).join("") : "", skipUser: true });
  },
  cancel_run: () => { runStates.forEach((st) => { st.cancelled = true; }); permWaiters.forEach((w) => w.resolve({ type: "deny", reason: "cancelled" })); },
  respond_permission: ({ requestId, decision }) => { permWaiters.get(requestId)?.resolve(decision); },
  set_mode: ({ sessionId, mode }) => { const s = sessions.get(sessionId); if (s) { s.mode = mode; emit({ type: "mode_changed", sessionId, mode }); } },

  run_team: ({ args }: { args: RunTeamArgs }) => {
    const parent = sessions.get(args.sessionId)!;
    const runId = nid("run");
    const st: RunState = { cancelled: false, sessionId: parent.id };
    runStates.set(runId, st);
    emit({ type: "run_started", runId, sessionId: parent.id, model: null, parentRunId: null, agent: "team", mode: "act" });
    complete(parent.id, U(args.task, now()));
    void (async () => {
      try {
        const kids = args.members.map((mid, idx) => {
          const ag = agents.find((a) => a.id === mid);
          const model = ag ? (ag.target.type === "model" ? ag.target.model : GPT) : mid.replace(/^model:/, "");
          const child = mkSession({ id: nid("s"), projectId: parent.projectId, cwd: parent.cwd, parentId: parent.id, kind: "sub_agent", title: ag ? ag.handle : model.split("/").pop()!, agentProfileId: ag?.id ?? null, target: mt(model), createdAt: now() + idx, updatedAt: now() });
          emit({ type: "session_updated", session: { ...child } });
          return { child, model, agent: ag?.handle ?? model.split("/").pop()! };
        });
        await wait(st, 300);
        await Promise.all(kids.map(async (k) => {
          emit({ type: "sub_agent_spawned", parentRunId: runId, parentSessionId: parent.id, childSessionId: k.child.id, childRunId: nid("run"), agent: k.agent, model: k.model, task: args.task });
          await simulateRun({ sessionId: k.child.id, text: args.task, model: k.model, agent: k.agent, parentRunId: runId, light: true });
        }));
        const mid = nid("m");
        const body = `## Ekip sonucu (${args.mode})\n\n${kids.length} üye görevi tamamladı. Ortak sonuç:\n\n- Yaklaşımlar büyük ölçüde örtüşüyor\n- En önemli risk: sınır durumları\n- Öneri: küçük adımlarla ilerle ve testleri önce yaz\n`;
        await streamTo(st, runId, parent.id, mid, "text", body);
        complete(parent.id, { id: mid, role: "assistant", parts: [{ type: "text", text: body }], model: null, agent: "team", createdAt: now() });
        emit({ type: "run_finished", runId, sessionId: parent.id, stopReason: "end_turn", usage: null });
      } catch {
        emit({ type: "run_finished", runId, sessionId: parent.id, stopReason: "cancelled", usage: null });
      } finally { runStates.delete(runId); }
    })();
    return runId;
  },
  list_slash_commands: () => [
    { name: "deep-planning", description: "Kodu inceleyip ayrıntılı plan çıkar", source: "workflow" },
    { name: "compact", description: "Konuşmayı özetleyip sıkıştır", source: "builtin" },
    { name: "init", description: "AGENTS.md oluştur", source: "builtin" },
    { name: "review", description: "Son değişiklikleri incele", source: "skill" },
    { name: "mcp", description: "MCP sunucularını yönet", source: "builtin" },
    { name: "memory-bank", description: "Proje hafızasını güncelle", source: "workflow" },
  ],

  list_checkpoints: ({ sessionId }) => clone(checkpoints[sessionId] ?? []),
  diff_checkpoint: () => ({
    files: [
      { path: "crates/pm-router/src/fallback.rs", status: "modified", diff: DIFF_ROUTER },
      { path: "crates/pm-router/src/config.rs", status: "modified", diff: "--- a/crates/pm-router/src/config.rs\n+++ b/crates/pm-router/src/config.rs\n@@ -4,6 +4,7 @@ pub struct PoolConfig {\n     pub max_retries: u32,\n+    pub cooldown_secs: Option<u64>,\n }" },
      { path: "crates/pm-router/tests/cooldown.rs", status: "added", diff: "--- /dev/null\n+++ b/crates/pm-router/tests/cooldown.rs\n@@ -0,0 +1,5 @@\n+#[test]\n+fn custom_cooldown() {\n+    let p = KeyPool::new(cfg(120));\n+    assert_eq!(p.cooldown().as_secs(), 120);\n+}" },
    ],
  }),
  restore_checkpoint: ({ checkpointId, mode }) => {
    if (mode === "files") return;
    for (const [sid, cps] of Object.entries(checkpoints)) {
      const cp = cps.find((c) => c.id === checkpointId); if (!cp) continue;
      const list = messages[sid]; const i = list.findIndex((m) => m.id === cp.messageId);
      if (i >= 0) messages[sid] = list.slice(0, i + 1);
    }
  },

  list_agents: () => clone(agents),
  save_agent: ({ agent }) => { const i = agents.findIndex((a) => a.id === agent.id); if (i >= 0) agents[i] = agent; else agents.push(agent); return clone(agent); },
  delete_agent: ({ id }) => { const i = agents.findIndex((a) => a.id === id); if (i >= 0) agents.splice(i, 1); },
  list_skills: () => [
    { id: "sk-review", name: "code-review", description: "Değişiklikleri hatalar için inceler", path: ".polymind/skills/code-review", enabled: true },
    { id: "sk-docs", name: "write-docs", description: "Belge ve README üretir", path: ".polymind/skills/write-docs", enabled: true },
  ],
};
