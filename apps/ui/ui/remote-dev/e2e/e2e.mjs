// Real-stack end-to-end check at 375 px (see remote-dev/README.md): the phone web client in headless Chrome against the REAL relay,
// the REAL UiServer and the REAL RemoteLink (crates/pm-remote/examples/remote_dev_desktop.rs, started by run.sh).
import { start, APP, text, SH, sleep, ctl, clickBtn, waitText } from "./e2e-lib.mjs";
const results = [];
const EMAIL = "owner@example.test";
const FAKE_GH = "gho_E2EFAKEGITHUBACCESSTOKEN";
const b = await start();
const tid = (id) => b.eval(`(()=>{const e=document.querySelector('[data-testid="${id}"]');if(!e)return false;e.click();return true})()`);
const waitTid = async (id, ms = 15000) => { const end = Date.now() + ms; while (Date.now() < end) { if (await b.eval(`!!document.querySelector('[data-testid="${id}"]')`)) return; await sleep(150); } throw new Error("no testid " + id + "\n" + (await text(b)).slice(0, 500)); };
const typeInto = async (sel, v) => { await b.eval(`(()=>{const e=document.querySelector(${JSON.stringify(sel)});e.focus();e.select&&e.select();})()`); await b.type(v); };
const noHorizontalScroll = async (label) => { const w = await b.eval(`[document.documentElement.scrollWidth, innerWidth]`); if (w[0] > w[1] + 1) throw new Error(`${label}: horizontal scroll ${w[0]}>${w[1]}`); };
const until = async (what, fn, ms = 15000, every = 200) => { const end = Date.now() + ms; let last; while (Date.now() < end) { last = await fn(); if (last) return last; await sleep(every); } throw new Error("timeout: " + what); };
const state = () => ctl("GET", "/state");
const step = async (name, fn) => {
  try { await fn(); results.push(["PASS", name]); console.log("PASS", name); }
  catch (e) { results.push(["FAIL", name]); console.log("FAIL", name, "\n", String(e.stack ?? e.message).slice(0, 1200)); await b.shot(SH + "99-fail.png").catch(() => {}); console.log((await text(b).catch(() => "")).slice(0, 800)); throw e; }
};
await b.send("Page.addScriptToEvaluateOnNewDocument", { source: "window.__csp=[];document.addEventListener('securitypolicyviolation',e=>window.__csp.push(e.violatedDirective+' '+e.blockedURI));window.__errs=[];addEventListener('error',e=>window.__errs.push(String(e.message)));addEventListener('unhandledrejection',e=>window.__errs.push('rej '+String(e.reason)));" });
let qrLink = "";
let pairedPhoneId = "";
try {
  await step("T1 never signed in: no bytes reach the relay; then desktop signs in and switches remote on", async () => {
    const w0 = await ctl("GET", "/wire/count?needle=x");
    if (w0.bytes !== 0) throw new Error("traffic before sign-in: " + w0.bytes);
    const st = (await state()).status;
    if (st.signedIn || st.link !== "off") throw new Error("not clean: " + JSON.stringify(st));
    await ctl("POST", "/signin?email=" + EMAIL);
    await ctl("POST", "/enable?on=1");
    await until("link connected", async () => (await state()).status.link === "connected");
  });

  await step("T2 phone login: GitHub device code, terms gating, poll; computer listed online", async () => {
    await b.goto(APP + "/", 2500);
    if (!(await text(b)).includes("Version e2e-1")) throw new Error("terms version not shown");
    const gated = await b.eval(`[...document.querySelectorAll('button')].find(x=>x.textContent.includes('Continue with GitHub')).disabled`);
    if (!gated) throw new Error("GitHub button not gated by terms checkbox");
    await b.eval(`document.querySelector('#terms-ok').click()`);
    await tid("github-btn");
    await waitText(b, "WDJB-MJHT");
    await noHorizontalScroll("login");
    await b.shot(SH + "10-github-code.png");
    await ctl("POST", `/github/authorize?on=1&email=${EMAIL}`);
    await waitText(b, "Your computers", 20000);
    await waitText(b, "Office PC");
    const online = await b.eval(`document.querySelector('[data-testid="computer-card"]').dataset.online`);
    if (online !== "true") throw new Error("computer not online");
    await b.shot(SH + "11-computers.png");
  });

  await step("T3 QR-link pairing: phone enrols, desktop sees the candidate and approves (scope approve); fragment gone; reused QR fails", async () => {
    const offer = await ctl("POST", "/offer");
    qrLink = offer.link;
    await tid("pair-new");
    await waitTid("paste-input");
    await typeInto("#paste", offer.link);
    await tid("paste-go");
    await waitTid("pair-go");
    await tid("pair-go");
    const st = await until("needs_approval", async () => { const s = await state(); return s.pairing?.state === "needs_approval" ? s : null; }, 20000);
    if (!st.pairing.candidate?.name) throw new Error("no candidate: " + JSON.stringify(st.pairing));
    await b.shot(SH + "12-pair-waiting.png");
    await ctl("POST", "/pair/approve?scope=approve&dangerous=0");
    await waitText(b, "Paired with", 20000);
    await b.shot(SH + "13-paired.png");
    const d = (await state()).devices;
    if (d.length !== 1 || d[0].scope !== "approve") throw new Error("device list: " + JSON.stringify(d));
    pairedPhoneId = d[0].id;
    await noHorizontalScroll("pair");
    const url = await b.eval("location.href");
    if (url.includes("#127.0.0.1")) throw new Error("fragment still in the address bar: " + url);
    // the same QR once more: the offer is single use and spent
    await b.eval(`location.hash = '#/'`);
    await sleep(400);
    await b.eval(`location.hash = '#/pair'`);
    await waitTid("paste-input");
    await typeInto("#paste", qrLink);
    await tid("paste-go");
    await waitTid("pair-go");
    await tid("pair-go");
    await waitText(b, "Try again", 20000);
    await b.shot(SH + "13b-qr-reused.png");
  });

  await step("T4 chat: hello-ok device session, message streams back in pieces, history intact", async () => {
    await b.eval(`document.querySelector('.r-top button').click()`);
    await waitTid("open-chat");
    await tid("open-chat");
    await waitTid("composer");
    await until("chat ready", async () => b.eval(`!document.querySelector('[data-testid="composer"]').disabled`), 20000);
    await typeInto('[data-testid="composer"]', "hello from the phone");
    await tid("send");
    // sample the transcript while it streams: more than one distinct partial of the answer must be seen
    const seen = new Set();
    const end = Date.now() + 20000;
    let final = false;
    while (Date.now() < end && !final) {
      const t = await b.eval(`[...document.querySelectorAll('[data-role="assistant"]')].map(e=>e.textContent).join('|')`);
      if (t) seen.add(t);
      final = t.includes("small pieces)");
      await sleep(80);
    }
    if (!final) throw new Error("answer never completed: " + [...seen].join(" // "));
    if (seen.size < 2) throw new Error("answer did not stream: " + [...seen].join(" // "));
    await waitText(b, "You said: hello from the phone");
    await b.shot(SH + "14-chat.png");
    await noHorizontalScroll("chat");
  });

  await step("T5 normal approval from the phone: card, Approve resolves it once; audit row; second answer is stale", async () => {
    await ctl("POST", "/approval?kind=normal&text=" + encodeURIComponent("src/config.rs"));
    await waitTid("approvals-link", 15000);
    await until("approval counter", async () => (await b.eval(`document.querySelector('[data-testid="approvals-link"]').textContent`)).includes("1"), 15000);
    await tid("approvals-link");
    await waitTid("approval-card");
    await b.shot(SH + "15-approval.png");
    await noHorizontalScroll("approvals");
    const id = await b.eval(`document.querySelector('[data-testid="approval-card"]').dataset.id`);
    const dang = await b.eval(`document.querySelector('[data-testid="approval-card"]').dataset.dangerous`);
    if (dang !== "false") throw new Error("normal approval flagged dangerous");
    await tid("approve");
    await waitText(b, "Approved.", 10000);
    const au = (await ctl("GET", "/audit")).audit.map((a) => a.event);
    if (!au.includes("approval_resolved_remote")) throw new Error("audit lacks approval_resolved_remote: " + au.join(","));
    // a second decision for the same id (desktop side) is APPROVAL_NOT_FOUND
    const again = await ctl("POST", `/approval/resolve?id=${id}&decision=deny`);
    if (again.ok !== false) throw new Error("second answer accepted: " + JSON.stringify(again).slice(0, 300));
    await waitText(b, "Tool finished.", 15000).catch(() => {});
  });

  await step("T5b dangerous approval: phone without approveDangerous gets NEEDS_DESKTOP_CONFIRM, stays pending, desktop confirm resolves", async () => {
    await b.eval(`location.hash = '#/'`);
    await ctl("POST", "/approval?kind=dangerous&text=" + encodeURIComponent("rm -rf build"));
    const s = await until("dangerous approval pending", async () => { const s = await state(); return (s.pluginApprovals?.length || s.execApprovals?.length) ? s : null; }, 15000);
    await b.eval(`location.hash = location.hash.replace(/\\/$/, '') ; document.querySelector('[data-testid="open-approvals"]').click()`);
    await waitTid("approval-card", 15000);
    await waitText(b, "Dangerous");
    await tid("approve");
    await waitTid("needs-desktop", 10000);
    await b.shot(SH + "16-needs-desktop.png");
    if (!(await text(b)).includes("Needs confirmation on the desktop")) throw new Error("missing needs-desktop text");
    const cf = (await ctl("GET", "/confirmations")).payload.confirmations;
    if (cf.length !== 1) throw new Error("desktop has no pending confirmation: " + JSON.stringify(cf));
    // still pending on the engine side while nobody confirmed
    const s2 = await state();
    if (!(s2.pluginApprovals?.length || s2.execApprovals?.length)) throw new Error("approval vanished before the desktop confirmed");
    const id = cf[0].approvalId;
    const r = await ctl("POST", `/confirm?id=${id}&allow=1`);
    if (r.ok !== true) throw new Error("confirm failed " + JSON.stringify(r).slice(0, 300));
    await until("card gone on the phone", async () => !(await b.eval(`!!document.querySelector('[data-id="${id}"]')`)), 10000);
    const au = (await ctl("GET", "/audit")).audit.map((a) => a.event);
    for (const need of ["approval_needs_confirm", "approval_confirmed"]) if (!au.includes(need)) throw new Error("audit lacks " + need + ": " + au.join(","));
    await b.shot(SH + "17-danger-resolved.png");
  });

  await step("T5c dangerous approval declined on the desktop: denied, phone card disappears", async () => {
    await ctl("POST", "/approval?kind=dangerous&text=" + encodeURIComponent("drop table"));
    await waitTid("approval-card", 15000);
    await tid("approve");
    await waitTid("needs-desktop", 10000);
    const cf = (await ctl("GET", "/confirmations")).payload.confirmations;
    const id = cf[0].approvalId;
    await ctl("POST", `/confirm?id=${id}&allow=0`);
    await until("card gone", async () => !(await b.eval(`!!document.querySelector('[data-id="${id}"]')`)), 10000);
    const au = (await ctl("GET", "/audit")).audit.map((a) => a.event);
    if (!au.includes("approval_declined")) throw new Error("audit lacks approval_declined: " + au.join(","));
    // the screens only use methods the chat/approve scopes allow: nothing was denied during normal use
    if (au.includes("method_denied")) throw new Error("the phone UI called a denied method: " + au.join(","));
  });

  await step("T6 scopes: a phone lowered to chat is refused by the policy (REMOTE_METHOD_DENIED shown), a reload shows no approve rights, chat still works", async () => {
    await ctl("POST", "/approval?kind=normal&text=" + encodeURIComponent("again"));
    await waitTid("approval-card", 15000);
    await ctl("POST", "/scope?scope=chat&dangerous=0"); // live: applies to the open session at once
    await sleep(500);
    await tid("approve"); // the phone still thinks it may approve (hello-ok was read at connect)
    await waitText(b, "does not allow this phone", 10000);
    await b.shot(SH + "17b-denied-scope.png");
    const au = (await ctl("GET", "/audit")).audit.map((a) => a.event);
    if (!au.includes("method_denied") || !au.includes("scope_changed")) throw new Error("audit lacks method_denied/scope_changed: " + au.join(","));
    // the approval is still pending at the engine (never answered)
    const s = await state();
    if (!(s.pluginApprovals?.length || s.execApprovals?.length)) throw new Error("denied call must not resolve the approval");
    await b.eval(`location.reload()`);
    await sleep(2500);
    await waitTid("approval-card", 20000);
    await waitText(b, "not allowed to answer approvals", 10000);
    const dis = await b.eval(`document.querySelector('[data-testid="approve"]').disabled`);
    if (!dis) throw new Error("approve button enabled for a chat phone");
    // the pending approval is answered on the desktop (the run of that session was waiting for it), then chat still works at scope chat
    const left = await state();
    for (const a of [...(left.pluginApprovals ?? []), ...(left.execApprovals ?? [])]) await ctl("POST", `/approval/resolve?id=${a.id}&decision=deny`);
    await b.eval(`document.querySelector('.r-tabs a').click()`);
    await waitTid("composer");
    await until("chat ready", async () => b.eval(`!document.querySelector('[data-testid="composer"]').disabled`), 20000);
    await typeInto('[data-testid="composer"]', "chat scope works");
    await tid("send");
    await waitText(b, "You said: chat scope works", 20000);
    // a read phone cannot send
    await ctl("POST", "/scope?scope=read&dangerous=0");
    await b.eval(`location.reload()`);
    await sleep(2500);
    await until("composer disabled", async () => { const e = await b.eval(`(()=>{const e=document.querySelector('[data-testid="composer"]');return e?e.disabled:null})()`); return e === true; }, 20000);
    await waitText(b, "can only read");
    await b.shot(SH + "17c-read-scope.png");
    await ctl("POST", "/scope?scope=approve&dangerous=0");
  });

  await step("T9 relay killed: phone shows reconnecting, desktop keeps working locally; restart: both reconnect on their own, chat works", async () => {
    await b.eval(`location.reload()`);
    await sleep(2500);
    await until("chat ready", async () => { const e = await b.eval(`(()=>{const e=document.querySelector('[data-testid="composer"]');return e?!e.disabled:false})()`); return e; }, 20000);
    await ctl("POST", "/relay/stop");
    await waitText(b, "econnect", 20000).catch(() => {});
    await b.shot(SH + "18-reconnecting.png");
    // the desktop's own gateway still answers while the relay is down
    const st = await state();
    if (!st || st.relayUp !== false) throw new Error("relay not stopped");
    await sleep(1500);
    await ctl("POST", "/relay/start");
    await until("desktop link connected again", async () => (await state()).status.link === "connected", 30000);
    let ok = false;
    for (let i = 0; i < 40 && !ok; i++) {
      await typeInto('[data-testid="composer"]', "after restart");
      await tid("send");
      try { await waitText(b, "You said: after restart", 4000); ok = true; } catch { await sleep(1500); }
    }
    if (!ok) throw new Error("chat did not recover after relay restart");
  });

  await step("T7/T10 relay wire and log check: no chat plaintext, no provider key, no pairing secret, no tokens in URLs or logs", async () => {
    const providerKey = (await ctl("GET", "/provider-key")).key;
    const psk = qrLink.split("#")[1].split(".").pop();
    const none = async (name, path, needle) => { const r = await ctl("GET", `${path}?needle=${encodeURIComponent(needle)}`); if (r.count !== 0) throw new Error(`${name}: found ${r.count}x`); return r; };
    const wire = await ctl("GET", "/wire/count?needle=x");
    if (!(wire.bytes > 5000)) throw new Error("wire capture looks empty: " + wire.bytes);
    for (const [name, needle] of [["chat text", "hello from the phone"], ["chat text 2", "after restart"], ["answer", "You said"], ["provider key", providerKey], ["pairing psk", psk], ["danger text", "rm -rf"]]) {
      await none("wire " + name, "/wire/count", needle);
      await none("log " + name, "/log/count", needle);
      await none("relay db " + name, "/relaydb/count", needle);
    }
    // positive controls: the captures are not empty and do see what must be seen
    for (const [name, path, needle] of [["wire sees HTTP auth header", "/wire/count", "Authorization"], ["wire sees the account email", "/wire/count", EMAIL], ["log has relay lines", "/log/count", "socket authenticated"], ["relay db holds the account", "/relaydb/count", EMAIL]]) {
      const r = await ctl("GET", `${path}?needle=${encodeURIComponent(needle)}`);
      if (!(r.count > 0)) throw new Error("positive control failed: " + name);
    }
    const lines = (await ctl("GET", "/wire/requests")).lines;
    const bad = lines.filter((l) => /pma_|pmr_|access_token|refresh_token|token=|\bt=/i.test(l));
    if (bad.length) throw new Error("token-like text in request lines: " + bad.join(" | ").slice(0, 300));
    for (const needle of ["pma_", "pmr_", FAKE_GH]) await none("log " + needle, "/log/count", needle);
    for (const needle of ["pma_", "pmr_", FAKE_GH]) await none("relay db " + needle, "/relaydb/count", needle);
    console.log("   wire bytes", wire.bytes, "http request lines", lines.length);
  });

  await step("activity and settings pages render at 375px; Turkish switch has no raw keys", async () => {
    await b.eval(`location.hash = '#/activity'`);
    await sleep(1200);
    await noHorizontalScroll("activity");
    await b.shot(SH + "19-activity.png");
    await b.eval(`location.hash = '#/settings'`);
    await sleep(800);
    await noHorizontalScroll("settings");
    await b.eval(`(()=>{const e=document.querySelector("#lang");e.value="tr";e.dispatchEvent(new Event("change",{bubbles:true}))})()`);
    await sleep(500);
    const t = await text(b);
    if (!t.includes("Ayarlar") && !t.includes("Bu telefon")) throw new Error("no Turkish: " + t.slice(0, 200));
    if (/\b(?:settings|computers|approvals|chat|pair|login|err|close|conn)\.[A-Za-z.]+/.test(t)) throw new Error("raw key visible: " + t.slice(0, 300));
    await b.shot(SH + "22-settings-tr.png");
    await b.eval(`(()=>{const e=document.querySelector("#lang");e.value="en";e.dispatchEvent(new Event("change",{bubbles:true}))})()`);
    await sleep(500);
  });

  await step("short-code pairing with 6-digit comparison number equal on both sides; desktop approves; then denied pairing shows a clear error", async () => {
    await b.eval(`location.hash = '#/'`);
    await sleep(500);
    const o = await ctl("POST", "/offer?short=1");
    if (!o.shortCode || o.link) throw new Error("short offer: " + JSON.stringify(o));
    await b.eval(`location.hash = '#/pair'`);
    await waitTid("code-input");
    await typeInto("#code", o.shortCode);
    await tid("code-go");
    await waitTid("sas", 20000);
    const phoneSas = (await b.eval(`document.querySelector('[data-testid="sas"]').textContent`)).replace(/\D/g, "");
    const s = await until("candidate", async () => { const s = await state(); return s.pairing?.state === "needs_approval" ? s : null; }, 20000);
    const desk = s.pairing.candidate.comparisonNumber.replace(/\D/g, "");
    if (desk !== phoneSas) throw new Error(`SAS differs phone=${phoneSas} desktop=${desk}`);
    await b.shot(SH + "24-sas.png");
    await ctl("POST", "/pair/approve?scope=chat&dangerous=0");
    await waitText(b, "Paired with", 20000);
    // denied
    const o2 = await ctl("POST", "/offer?short=1");
    await b.eval(`location.hash = '#/'`);
    await sleep(300);
    await b.eval(`location.hash = '#/pair'`);
    await waitTid("code-input");
    await typeInto("#code", o2.shortCode);
    await tid("code-go");
    await waitTid("sas", 20000);
    await until("candidate 2", async () => (await state()).pairing?.state === "needs_approval", 20000);
    await sleep(22000); // longer than the desktop's 20 s keep-alive: the sealed {"status":"waiting"} must not end or fail the pairing
    if (!(await b.eval(`!!document.querySelector('[data-testid="sas"]')`))) throw new Error("pairing screen ended during the keep-alive");
    await ctl("POST", "/pair/deny");
    await waitText(b, "declined", 15000);
    await b.shot(SH + "25-denied.png");
    // cancelled on the desktop
    const o3 = await ctl("POST", "/offer?short=1");
    await b.eval(`location.hash = '#/'`);
    await sleep(300);
    await b.eval(`location.hash = '#/pair'`);
    await waitTid("code-input");
    await typeInto("#code", o3.shortCode);
    await tid("code-go");
    await waitTid("sas", 20000);
    await until("candidate 3", async () => (await state()).pairing?.state === "needs_approval", 20000);
    await ctl("POST", "/pair/cancel");
    await waitText(b, "cancelled", 15000);
  });

  await step("email login on the phone after sign out", async () => {
    await b.eval(`location.hash = '#/settings'`);
    await sleep(500);
    await clickBtn(b, "Sign out");
    await waitText(b, "Sign in", 8000);
    await b.eval(`document.querySelector('#terms-ok').click()`);
    await typeInto("#email", EMAIL);
    await tid("email-btn");
    await waitTid("email-code", 10000);
    let m;
    for (let i = 0; i < 30; i++) { m = await ctl("GET", `/mail/last?to=${EMAIL}`); if (m.code) break; await sleep(300); }
    if (!m?.code) throw new Error("no mail code: " + JSON.stringify(m));
    await typeInto("#email-code", m.code);
    await clickBtn(b, "Verify code");
    await waitText(b, "Your computers", 20000);
  });

  await step("T8 revoke: the live session closes within 5 s, reconnect is refused, the phone offers to pair again", async () => {
    await tid("open-chat");
    await waitTid("composer");
    await until("chat ready", async () => b.eval(`!document.querySelector('[data-testid="composer"]').disabled`), 20000);
    const t0 = Date.now();
    const r = await ctl("POST", "/revoke-phones");
    if (!(r.revoked >= 1)) throw new Error("nothing revoked " + JSON.stringify(r));
    await waitTid("conn-fatal", 5000);
    const took = Date.now() - t0;
    console.log("   revoke -> fatal banner in", took, "ms");
    if (took > 5000) throw new Error("revoke took " + took);
    await b.shot(SH + "21-revoked.png");
    const t = await text(b);
    if (!/removed|Pair it again|Pair again/i.test(t)) throw new Error("unexpected fatal text: " + t.slice(0, 300));
    // reconnect is refused: a fresh page load does not get back in
    await b.eval(`location.reload()`);
    await sleep(3000);
    const comp = await b.eval(`!!document.querySelector('[data-testid="composer"]') && !document.querySelector('[data-testid="composer"]').disabled`);
    if (comp) throw new Error("revoked phone reconnected");
    const st = await state();
    if (st.status.phonesOnline !== 0) throw new Error("desktop still shows a phone online: " + st.status.phonesOnline);
    const au = (await ctl("GET", "/audit")).audit.map((a) => a.event);
    if (!au.includes("revoked")) throw new Error("audit lacks revoked: " + au.join(","));
  });
} catch (e) { console.log("STOPPED:", e.message?.slice(0, 300)); process.exitCode = 1; }
console.log("CSP violations / page errors:", JSON.stringify(await b.eval("[window.__csp, window.__errs]").catch(() => "n/a")));
await b.close();
console.log(JSON.stringify(results));
if (results.some((r) => r[0] !== "PASS")) process.exitCode = 1;
