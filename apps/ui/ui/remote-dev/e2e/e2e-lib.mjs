// Headless-Chrome driver: the tiny CDP helper used by the project walk-throughs (launch/goto/eval/shot/type/click/clickText/close).
// Point CDP_DRIVER at it (absolute path to cdp.mjs).
const { launch, sleep } = await import(process.env.CDP_DRIVER ?? (() => { throw new Error("set CDP_DRIVER=/abs/path/to/cdp.mjs"); })());
export { sleep };
const PORTS = { base: Number(process.env.E2E_BASE ?? 19262), cdp: Number(process.env.E2E_CDP ?? 9561) };
export const CTL = `http://127.0.0.1:${PORTS.base + 4}`;
export const APP = `http://127.0.0.1:${PORTS.base + 2}`;
export const ctl = async (m, p) => (await fetch(CTL + p, { method: m })).json();
export const SH = (process.env.E2E_SHOTS ?? "/tmp/pm-remote-e2e-shots") + "/";
import { mkdirSync } from "node:fs";
mkdirSync(SH, { recursive: true });
export async function start(lang = "en-US") {
  const b = await launch({ lang, width: 375, height: 812, port: PORTS.cdp, dark: true });
  await b.send("Emulation.setDeviceMetricsOverride", { width: 375, height: 812, deviceScaleFactor: 2, mobile: true });
  const logs = [];
  b.errors = logs;
  return b;
}
export const text = (b) => b.eval("document.body.innerText");
export async function waitText(b, t, ms = 15000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if ((await text(b)).includes(t)) return true;
    await sleep(200);
  }
  throw new Error(`timeout waiting for "${t}". Page:\n${(await text(b)).slice(0, 800)}`);
}
export async function clickBtn(b, t) {
  for (let i = 0; i < 25; i++) {
    // clicks go to screen coordinates: bring the button into the 375 px viewport first
    await b.eval(`(()=>{const e=[...document.querySelectorAll('button,a,[role=tab],[role=button]')].find(e=>e.offsetParent&&(e.textContent||'').trim().toLowerCase().includes(${JSON.stringify(t.toLowerCase())}));if(e)e.scrollIntoView({block:"center"});return !!e})()`);
    await sleep(50);
    if (await b.clickText(t)) return;
    await sleep(200);
  }
  throw new Error(`no button "${t}". Page:\n${(await text(b)).slice(0, 600)}`);
}
export const setInput = (b, sel, val) =>
  b.eval(`(()=>{const e=document.querySelector(${JSON.stringify(sel)});if(!e)return false;e.focus();const d=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value');d.set.call(e,${JSON.stringify(val)});e.dispatchEvent(new Event('input',{bubbles:true}));return true})()`);
