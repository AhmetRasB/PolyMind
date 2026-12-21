import clsx, { type ClassValue } from "clsx";
import type { ContentPart, Message, ModelInfo, ModelAlias, RouteTarget, SessionMeta } from "../types";
import { t } from "../i18n";

export const cn = (...a: ClassValue[]) => clsx(a);

let n = 0;
export const uid = (p = "id") => `${p}-${Date.now().toString(36)}${(n++).toString(36)}${Math.random().toString(36).slice(2, 6)}`;

export function fmtTokens(x: number): string {
  if (x < 1000) return String(x);
  if (x < 1e6) return (x / 1000).toFixed(x < 10000 ? 1 : 0) + "k";
  return (x / 1e6).toFixed(1) + "M";
}
export function fmtCost(usd: number): string {
  if (!usd) return "$0";
  return usd < 0.01 ? "<$0.01" : "$" + usd.toFixed(2);
}
export function timeAgo(ts: number): string {
  const s = Math.max(0, (Date.now() - ts) / 1000);
  if (s < 60) return t("time.justNow");
  if (s < 3600) return t("time.m", { n: Math.floor(s / 60) });
  if (s < 86400) return t("time.h", { n: Math.floor(s / 3600) });
  return t("time.d", { n: Math.floor(s / 86400) });
}
export const basename = (p: string) => p.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || p;
export const shortModel = (m?: string | null) => (m ? (m.includes("/") ? m.slice(m.indexOf("/") + 1) : m) : "");
export const providerOf = (m?: string | null) => (m && m.includes("/") ? m.slice(0, m.indexOf("/")) : "");

export function targetLabel(target: RouteTarget | null | undefined, models?: ModelInfo[], aliases?: ModelAlias[]): string {
  if (!target) return t("picker.auto");
  if (target.type === "auto") return target.tags.includes("free") ? t("picker.autoFree") : t("picker.auto");
  if (target.type === "preset") return target.slug;
  const hit = models?.find((m) => `${m.provider}/${m.id}` === target.model || m.id === target.model);
  const alias = aliases?.find((a) => a.target.type === "model" && a.target.model === target.model);
  return hit?.displayName ?? (alias ? "@" + alias.handle : shortModel(target.model));
}

export function messageText(m: Message): string {
  return m.parts.filter((p): p is Extract<ContentPart, { type: "text" }> => p.type === "text").map((p) => p.text).join("\n");
}

export function isEditable(el: EventTarget | null): boolean {
  const e = el as HTMLElement | null;
  return !!e && (e.tagName === "INPUT" || e.tagName === "TEXTAREA" || e.isContentEditable);
}

export function sessionTitle(s: SessionMeta): string {
  return s.title?.trim() || t("session.untitled");
}

export const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
export const modKey = isMac ? "⌘" : "Ctrl";

export function fileToBase64(file: File): Promise<string> {
  return new Promise((res, rej) => {
    const r = new FileReader();
    r.onload = () => res(String(r.result).split(",")[1] ?? "");
    r.onerror = () => rej(r.error);
    r.readAsDataURL(file);
  });
}

export function tryParse(s: unknown): any {
  if (typeof s !== "string") return s;
  try { return JSON.parse(s); } catch { return undefined; }
}
