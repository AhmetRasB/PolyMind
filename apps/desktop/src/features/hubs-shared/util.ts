import { useCallback, useEffect, useRef, useState } from "react";
import type React from "react";
import { onAgentEvent } from "@/lib/api";
import type { AgentEvent, RouteTarget } from "@/lib/types";

export async function openExternal(url: string) {
  try {
    const { openUrl } = await import("@tauri-apps/plugin-opener");
    await openUrl(url);
  } catch {
    window.open(url, "_blank", "noopener");
  }
}

export async function copyText(text: string) {
  try { await navigator.clipboard.writeText(text); } catch { /* ignore */ }
}

/** Load async data; returns [data, reload, setData]. */
export function useAsync<T>(fn: () => Promise<T>, initial: T): [T, () => Promise<void>, React.Dispatch<React.SetStateAction<T>>, boolean] {
  const [data, setData] = useState<T>(initial);
  const [loading, setLoading] = useState(true);
  const fnRef = useRef(fn);
  fnRef.current = fn;
  const reload = useCallback(async () => {
    try { setData(await fnRef.current()); } finally { setLoading(false); }
  }, []);
  useEffect(() => { reload(); }, [reload]);
  return [data, reload, setData, loading];
}

/** Subscribe to status events for a topic. */
export function useStatusTopic(topic: string, cb: (payload: any) => void) {
  const ref = useRef(cb);
  ref.current = cb;
  useEffect(() => {
    let un: (() => void) | undefined;
    let dead = false;
    onAgentEvent((e: AgentEvent) => {
      if (e.type === "status" && e.topic === topic) ref.current(e.payload);
    }).then((u) => { if (dead) u(); else un = u; });
    return () => { dead = true; un?.(); };
  }, [topic]);
}

export function openSession(sessionId: string) {
  window.dispatchEvent(new CustomEvent("polymind:open-session", { detail: { sessionId } }));
}
export function openSettings(tab?: string) {
  window.dispatchEvent(new CustomEvent("polymind:navigate", { detail: { view: "settings", tab } }));
}

export function fmtNum(n: number): string {
  if (n >= 1e9) return (n / 1e9).toFixed(1).replace(/\.0$/, "") + "B";
  if (n >= 1e6) return (n / 1e6).toFixed(1).replace(/\.0$/, "") + "M";
  if (n >= 1e3) return (n / 1e3).toFixed(1).replace(/\.0$/, "") + "K";
  return String(Math.round(n));
}
export function fmtCtx(n?: number | null): string {
  if (!n) return "—";
  if (n >= 1e6) return `${n / 1e6}M`.replace(/\.0M/, "M");
  return `${Math.round(n / 1000)}K`;
}
export function fmtTime(ms?: number | null): string {
  if (!ms) return "—";
  return new Date(ms).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

export function providerOf(model: string): string { return model.split("/")[0]; }
export function targetLabel(t?: RouteTarget | null): string {
  if (!t) return "—";
  if (t.type === "model") return t.model;
  if (t.type === "preset") return `preset:${t.slug}`;
  return t.tags.includes("free") ? "auto:free" : "auto";
}
export function targetToValue(t?: RouteTarget | null): string {
  if (!t) return "auto";
  if (t.type === "model") return `model:${t.model}`;
  if (t.type === "preset") return `preset:${t.slug}`;
  return t.tags.includes("free") ? "auto:free" : "auto";
}
export function valueToTarget(v: string): RouteTarget {
  if (v === "auto") return { type: "auto", tags: [] };
  if (v === "auto:free") return { type: "auto", tags: ["free"] };
  if (v.startsWith("preset:")) return { type: "preset", slug: v.slice(7) };
  return { type: "model", model: v.slice(6), fallbacks: [] };
}
