import type { App, Route } from "../../remote/app.ts";
import { RelayError } from "../../remote/relay-client.ts";
import { PairError } from "../../remote/pairing.ts";
import { tr } from "../../remote/i18n.ts";
import { h } from "./dom.ts";

export type Nav = { go(r: Route): void; replace(r: Route): void };
export type Page = { el: HTMLElement; dispose(): void };
export type PageFactory = (app: App, nav: Nav, route: Route) => Page;

export function banner(kind: "error" | "warn" | "ok" | "info", text: string): HTMLElement {
  return h("div", { class: `r-banner ${kind === "info" ? "" : kind}`.trim(), role: kind === "error" ? "alert" : "status" }, text);
}

export function relayErrorText(e: unknown): string {
  if (e instanceof RelayError) {
    if (e.isNetwork) return tr("err.NETWORK");
    const key = `err.${e.code}`;
    const base = tr(key, {}, null) ?? tr("err.generic");
    if (e.code === "RATE_LIMITED" && e.retryAfter) return `${base} (${e.retryAfter} s)`;
    if (e.code === "CODE_INVALID" && typeof e.details.attempts_left === "number") return tr("err.CODE_INVALID.left", { n: e.details.attempts_left });
    return base;
  }
  if (e instanceof PairError) return tr(`pair.err.${e.code}`, {}, null) ?? (e.kind ? tr(`pair.kind.${e.kind}`, {}, null) : null) ?? tr("pair.err.generic");
  const msg = e instanceof Error ? e.message : "";
  if (/PAIRING_BAD_URL/.test(msg)) return tr("pair.err.PAIRING_BAD_URL");
  return tr("err.generic");
}

export function topBar(title: string, opts: { back?: () => void; right?: Array<Node | null> } = {}): HTMLElement {
  return h(
    "header",
    { class: "r-top" },
    opts.back ? h("button", { class: "r-btn ghost", type: "button", "aria-label": tr("nav.back"), onclick: opts.back }, "‹") : null,
    h("h1", null, title),
    ...(opts.right ?? []),
  );
}

export function spinnerRow(text: string): HTMLElement {
  return h("div", { class: "r-row", role: "status" }, h("span", { class: "r-spin", "aria-hidden": "true" }), h("span", { class: "grow" }, text));
}

export function describeClose(kind: string | undefined): string {
  return tr(`close.${kind ?? "network"}`, {}, null) ?? tr("close.network");
}
