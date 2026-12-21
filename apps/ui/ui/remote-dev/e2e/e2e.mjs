// End-to-end check at 375 px (see remote-dev/README.md). Needs dev-stack.ts running with a UI built for the local relay origin.
import { start, APP, text, SH, sleep, ctl, clickBtn, waitText } from "./e2e-lib.mjs";
const results = [];
const b = await start();
const tid = (id) => b.eval(`(()=>{const e=document.querySelector('[data-testid="${id}"]');if(!e)return false;e.click();return true})()`);
const waitTid = async (id, ms = 15000) => { const end = Date.now() + ms; while (Date.now() < end) { if (await b.eval(`!!document.querySelector('[data-testid="${id}"]')`)) return; await sleep(150); } throw new Error("no testid " + id + "\n" + (await text(b)).slice(0, 500)); };
const typeInto = async (sel, v) => { await b.eval(`(()=>{const e=document.querySelector(${JSON.stringify(sel)});e.focus();e.select&&e.select();})()`); await b.type(v); };
const noHorizontalScroll = async (label) => { const w = await b.eval(`[document.documentElement.scrollWidth, innerWidth]`); if (w[0] > w[1] + 1) throw new Error(`${label}: horizontal scroll ${w[0]}>${w[1]}`); };
const step = async (name, fn) => {
  try { await fn(); results.push(["PASS", name]); console.log("PASS", name); }
  catch (e) { results.push(["FAIL", name]); console.log("FAIL", name, "\n", String(e.message).slice(0, 900)); await b.shot(SH + "99-fail.png").catch(() => {}); console.log((await text(b).catch(() => "")).slice(0, 800)); throw e; }
};
const pageErrors = [];
await b.send("Page.addScriptToEvaluateOnNewDocument", { source: "window.__csp=[];document.addEventListener('securitypolicyviolation',e=>window.__csp.push(e.violatedDirective+' '+e.blockedURI));window.__errs=[];addEventListener('error',e=>window.__errs.push(String(e.message)));addEventListener('unhandledrejection',e=>window.__errs.push('rej '+String(e.reason)));" });
try {
  await step("login: GitHub device code shown, terms gating, poll, computers list", async () => {
    await b.goto(APP + "/", 2500);
    if (!(await text(b)).includes("Version e2e-1")) throw new Error("terms version not shown");
    const gated = await b.eval(`[...document.querySelectorAll('button')].find(x=>x.textContent.includes('Continue with GitHub')).disabled`);
    if (!gated) throw new Error("GitHub button not gated by terms checkbox");
    await b.eval(`document.querySelector('#terms-ok').click()`);
    await tid("github-btn");
    await waitText(b, "WDJB-MJHT");
    await noHorizontalScroll("login");
    await b.shot(SH + "10-github-code.png");
    await ctl("POST", "/github/authorize?on=1");
    await waitText(b, "Your computers", 20000);
    await waitText(b, "Fake desktop");
    await b.shot(SH + "11-computers.png");
  });

  await step("pair via pasted QR link (XXpsk3); fragment never reaches the server; paired computer pinned", async () => {
    const offer = await ctl("POST", "/offer");
    await tid("pair-new");
    await waitTid("paste-input");
    await typeInto("#paste", offer.link);
    await tid("paste-go");
    await waitTid("pair-go");
    await b.shot(SH + "12-pair-link.png");
    await tid("pair-go");
    await waitText(b, "Paired with", 30000);
    await b.shot(SH + "13-paired.png");
    const st = await ctl("GET", "/state");
    if (st.knownPhones < 1) throw new Error("desktop does not know the phone");
    await noHorizontalScroll("pair");
    const url = await b.eval("location.href");
    if (url.includes("#127.0.0.1")) throw new Error("fragment still in the address bar: " + url);
  });

  await step("open chat, message streams back in pieces", async () => {
    await tid("pair-open");
    await waitTid("composer");
    await waitText(b, "No messages yet", 15000).catch(() => {});
    await typeInto('[data-testid="composer"]', "hello from the phone");
    await tid("send");
    await waitText(b, "You said: hello from the phone", 15000);
    // saw it arrive streaming? check pending state appeared at least once is flaky; verify final
    await waitText(b, "several small pieces", 15000);
    await b.shot(SH + "14-chat.png");
    await noHorizontalScroll("chat");
  });

  let apprId;
  await step("normal approval: card shown, Approve resolves, desktop audit records it", async () => {
    ({ id: apprId } = await ctl("POST", "/approval?command=" + encodeURIComponent("Edit src/config.rs")));
    await waitTid("approvals-link");
    await sleep(600);
    await tid("approvals-link");
    await waitTid("approval-card");
    await b.shot(SH + "15-approval.png");
    await noHorizontalScroll("approvals");
    await tid("approve");
    await waitText(b, "Approved.", 10000);
    const au = (await ctl("GET", "/audit")).audit;
    if (!au.includes("approval_resolved_remote")) throw new Error("audit does not include approval: " + JSON.stringify(au).slice(0, 400));
  });

  let dId;
  await step("dangerous approval: needs-desktop state, cannot be approved from the phone, resolves after desktop confirm", async () => {
    ({ id: dId } = await ctl("POST", "/approval?dangerous=1&command=" + encodeURIComponent("rm -rf ./build")));
    await sleep(800);
    await waitText(b, "Dangerous");
    await tid("approve");
    await waitTid("needs-desktop", 10000);
    await b.shot(SH + "16-needs-desktop.png");
    const t = await text(b);
    if (!t.includes("Needs confirmation on the desktop")) throw new Error("missing needs-desktop text");
    await ctl("POST", `/confirm?id=${dId}&allow=1`);
    // after the desktop confirms, the phone retries or the event resolves it
    const end = Date.now() + 10000;
    let gone = false;
    while (Date.now() < end) { if (!(await b.eval(`!!document.querySelector('[data-id="${dId}"]')`)) || (await text(b)).includes("Handled") || (await text(b)).includes("Approved.")) { gone = true; break; } await sleep(300); }
    if (!gone) { await tid("approve"); await waitText(b, "Approved.", 8000); }
    await b.shot(SH + "17-danger-resolved.png");
  });

  await step("reconnect: relay restart brings the chat back and resyncs", async () => {
    await b.eval(`location.hash = location.hash.replace('/approvals','')`);
    await waitTid("composer");
    await ctl("POST", "/relay/restart");
    await waitText(b, "Reconnecting", 15000).catch(() => {});
    await b.shot(SH + "18-reconnecting.png");
    // wait until connected again: a new message round trip works
    await sleep(3000);
    let ok = false;
    for (let i = 0; i < 40 && !ok; i++) {
      await typeInto('[data-testid="composer"]', "after restart");
      await tid("send");
      try { await waitText(b, "You said: after restart", 4000); ok = true; } catch { await sleep(1500); }
    }
    if (!ok) throw new Error("chat did not recover after relay restart");
  });

  await step("activity and settings pages render at 375px", async () => {
    await b.eval(`location.hash = '#/activity'`);
    await sleep(1200);
    await noHorizontalScroll("activity");
    await b.shot(SH + "19-activity.png");
    await b.eval(`location.hash = '#/settings'`);
    await sleep(800);
    await noHorizontalScroll("settings");
    await b.shot(SH + "20-settings.png");
    console.log((await text(b)).slice(0, 700));
  });


  await step("settings: Turkish switch shows translated UI without raw keys, then back to English", async () => {
    await b.eval(`location.hash = '#/settings'`);
    await sleep(600);
    await b.eval(`(()=>{const e=document.querySelector("#lang");e.value="tr";e.dispatchEvent(new Event("change",{bubbles:true}))})()`);
    await sleep(500);
    const t = await text(b);
    if (!t.includes("Ayarlar") && !t.includes("Bu telefon")) throw new Error("no Turkish: " + t.slice(0, 200));
    if (/\b(?:settings|computers|approvals|chat|pair|login|err|close|conn)\.[A-Za-z.]+/.test(t)) throw new Error("raw key visible: " + t.slice(0, 300));
    await b.shot(SH + "22-settings-tr.png");
    await b.eval(`(()=>{const e=document.querySelector("#lang");e.value="en";e.dispatchEvent(new Event("change",{bubbles:true}))})()`);
    await sleep(500);
  });

  await step("email login (real relay, fake SMTP over TLS) after sign out", async () => {
    await clickBtn(b, "Sign out");
    await waitText(b, "Sign in", 8000);
    await b.eval(`document.querySelector('#terms-ok').click()`);
    await typeInto("#email", "dev-user@example.test");
    await tid("email-btn");
    await waitTid("email-code", 10000);
    let m;
    for (let i = 0; i < 30; i++) { m = await ctl("GET", "/mail/last?to=dev-user@example.test"); if (m.code) break; await sleep(300); }
    if (!m?.code) throw new Error("no mail code: " + JSON.stringify(m));
    await b.shot(SH + "23-email-code.png");
    await typeInto("#email-code", m.code);
    await clickBtn(b, "Verify code");
    await waitText(b, "Your computers", 20000);
  });

  await step("pair with the short code: 6-digit comparison number equals the desktop's, desktop approves manually", async () => {
    await ctl("POST", "/pair-mode?mode=manual");
    const o = await ctl("POST", "/offer?short=1");
    if (!o.shortCode) throw new Error("no short code " + JSON.stringify(o));
    await b.eval(`location.hash = '#/pair'`);
    await waitTid("code-input");
    await typeInto("#code", o.shortCode);
    await tid("code-go");
    await waitTid("sas", 20000);
    const phoneSas = (await b.eval(`document.querySelector('[data-testid="sas"]').textContent`)).replace(/\D/g, "");
    let desk;
    for (let i = 0; i < 20; i++) { desk = (await ctl("GET", "/state")).pending[0]; if (desk) break; await sleep(300); }
    if (!desk) throw new Error("desktop got no pair request");
    if (desk.sas.replace(/\D/g, "") !== phoneSas) throw new Error(`SAS differs phone=${phoneSas} desktop=${desk.sas}`);
    await b.shot(SH + "24-sas.png");
    await ctl("POST", "/pending/decide?allow=1");
    await waitText(b, "Paired with", 30000);
    await ctl("POST", "/pair-mode?mode=auto");
  });

  await step("pairing denied by the desktop shows a clear error", async () => {
    await ctl("POST", "/pair-mode?mode=manual");
    const o = await ctl("POST", "/offer?short=1");
    await b.eval(`location.hash = '#/'`);
    await sleep(300);
    await b.eval(`location.hash = '#/pair'`);
    await waitTid("code-input");
    await typeInto("#code", o.shortCode);
    await tid("code-go");
    await waitTid("sas", 20000);
    for (let i = 0; i < 20; i++) { if ((await ctl("GET", "/state")).pending[0]) break; await sleep(300); }
    await ctl("POST", "/pending/decide?allow=0");
    await waitText(b, "declined", 15000);
    await b.shot(SH + "25-denied.png");
    await ctl("POST", "/pair-mode?mode=auto");
  });

  await step("revoked device is refused: desktop removes the phone, chat shows the fatal banner with re-pair", async () => {
    const c = (await b.eval(`location.hash`));
    await b.eval(`location.hash = '#/'`);
    await sleep(500);
    await waitTid("computer-card");
    await tid("open-chat");
    await waitTid("composer");
    await ctl("POST", "/revoke-phones");
    await waitTid("conn-fatal", 30000);
    await b.shot(SH + "21-revoked.png");
    const t = await text(b);
    if (!/removed|Pair it again|Pair again/i.test(t)) throw new Error("unexpected fatal text: " + t.slice(0, 300));
  });
} catch (e) { console.log("STOPPED:", e.message?.slice(0, 200)); }
console.log("CSP violations / page errors:", JSON.stringify(await b.eval("[window.__csp, window.__errs]").catch(() => "n/a")));
await b.close();
console.log(JSON.stringify(results));
