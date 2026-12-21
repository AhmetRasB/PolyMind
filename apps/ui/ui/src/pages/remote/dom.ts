// Tiny DOM helpers (no framework, no innerHTML: every string goes through textContent, so remote data cannot inject markup).
type Child = Node | string | null | undefined | false;
type Attrs = Record<string, string | number | boolean | ((ev: Event) => void) | undefined | null>;

export function h<K extends keyof HTMLElementTagNameMap>(tag: K, attrs: Attrs | null = null, ...children: Child[]): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (attrs) {
    for (const [k, v] of Object.entries(attrs)) {
      if (v === undefined || v === null || v === false) continue;
      if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2).toLowerCase(), v as EventListener);
      else if (k === "class") el.className = String(v);
      // A style attribute is blocked by the strict CSP (style-src 'self'); the CSSOM route is allowed.
      else if (k === "style") el.style.cssText = String(v);
      else if (v === true) el.setAttribute(k, "");
      else el.setAttribute(k, String(v));
    }
  }
  append(el, children);
  return el;
}

export function append(el: Element, children: Child[]): void {
  for (const c of children) {
    if (c === null || c === undefined || c === false) continue;
    el.append(typeof c === "string" ? document.createTextNode(c) : c);
  }
}

export function clear(el: Element): void {
  el.replaceChildren();
}

export function replace(el: Element, ...children: Child[]): void {
  el.replaceChildren();
  append(el, children);
}

/** Only http(s) URLs may become links (a relay-provided verification URI must not be `javascript:`). */
export function safeHref(url: string): string | null {
  try {
    const u = new URL(url);
    return u.protocol === "https:" || (u.protocol === "http:" && (u.hostname === "127.0.0.1" || u.hostname === "localhost")) ? u.href : null;
  } catch {
    return null;
  }
}

export function relTime(ms: number | null | undefined, now = Date.now(), lang: "en" | "tr" = "en"): string {
  if (!ms) return "";
  const s = Math.max(0, Math.round((now - ms) / 1000));
  const u = lang === "tr" ? { n: "az önce", m: "dk önce", h: "sa önce", d: "gün önce" } : { n: "just now", m: "min ago", h: "h ago", d: "d ago" };
  if (s < 60) return u.n;
  if (s < 3600) return `${Math.round(s / 60)} ${u.m}`;
  if (s < 86400) return `${Math.round(s / 3600)} ${u.h}`;
  return `${Math.round(s / 86400)} ${u.d}`;
}
