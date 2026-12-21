// POLYMIND: central brand module (not an upstream file). All Polymind-specific names, URLs and
// text/link rewriting live here so upstream copies stay mergeable.

export const POLYMIND_BRAND_NAME = "Polymind";
/** The single place to change the project repository URL. */
export const POLYMIND_REPO_URL = "https://github.com/polymind-ai/polymind";
export const POLYMIND_DOCS_URL = `${POLYMIND_REPO_URL}/tree/main/docs`;
export const POLYMIND_ISSUES_URL = `${POLYMIND_REPO_URL}/issues`;
export const POLYMIND_FEATURE_REQUEST_URL = `${POLYMIND_REPO_URL}/issues/new?title=%5BFeature%5D%3A%20`;
export const POLYMIND_DISCUSSIONS_URL = `${POLYMIND_REPO_URL}/discussions`;
export const POLYMIND_RELEASES_URL = `${POLYMIND_REPO_URL}/releases`;

/** Upstream attribution shown in About (MIT requires keeping the notice). */
export const UPSTREAM_ATTRIBUTION = {
  name: "OpenClaw",
  url: "https://github.com/openclaw/openclaw",
  license: "MIT",
} as const;

// Turkish case suffixes after an apostrophe: "OpenClaw'ın" -> "Polymind'in" (front-vowel harmony).
const TURKISH_SUFFIX_HARMONY: Record<string, string> = {
  ın: "in",
  un: "in",
  u: "i",
  ı: "i",
  a: "e",
  da: "de",
  dan: "den",
};
const PRODUCT_NAME_PATTERN =
  /\bOpenClaw(?! Foundation)(?:(['’])(ın|un|dan|da|u|ı|a)(?!\p{L}))?(?![A-Za-z0-9])/gu;

/**
 * Rebrand user-visible text. Applied centrally to every translated string (all locales); code
 * identifiers, storage keys and protocol fields never go through this.
 */
export function rebrandText(text: string): string {
  if (!text.includes("OpenClaw")) {
    return text;
  }
  return text.replace(PRODUCT_NAME_PATTERN, (_match, quote?: string, suffix?: string) =>
    quote && suffix
      ? `${POLYMIND_BRAND_NAME}${quote}${TURKISH_SUFFIX_HARMONY[suffix] ?? suffix}`
      : POLYMIND_BRAND_NAME,
  );
}

/** Map upstream OpenClaw product/docs/community URLs to their Polymind equivalents. */
export function rewriteProductUrl(href: string): string {
  let url: URL | null;
  try {
    url = new URL(href);
  } catch {
    return href;
  }
  if (url.protocol !== "https:") {
    return href;
  }
  const host = url.hostname;
  if (host === "docs.openclaw.ai") {
    return POLYMIND_DOCS_URL;
  }
  if (host === "community.openclaw.ai") {
    return POLYMIND_DISCUSSIONS_URL;
  }
  if (host === "openclaw.ai" || host === "www.openclaw.ai") {
    return POLYMIND_REPO_URL;
  }
  if (host === "github.com" && /^\/openclaw\/openclaw(?:\/|$)/.test(url.pathname)) {
    return url.pathname.includes("/issues")
      ? POLYMIND_ISSUES_URL
      : url.pathname.includes("/releases")
        ? POLYMIND_RELEASES_URL
        : POLYMIND_REPO_URL;
  }
  return href;
}

let linkRewriterInstalled = false;

/**
 * Rewrites upstream product links on anchors right before the user sees/uses them (hover, focus,
 * click, context menu), so no per-call-site edits are needed in upstream components.
 */
export function installPolymindLinkRewriter(target: Document = document): void {
  if (linkRewriterInstalled) {
    return;
  }
  linkRewriterInstalled = true;
  const rewrite = (event: Event) => {
    const anchor =
      event.target instanceof Element ? event.target.closest<HTMLAnchorElement>("a[href]") : null;
    const href = anchor?.getAttribute("href");
    if (!anchor || !href || !href.startsWith("https://")) {
      return;
    }
    const next = rewriteProductUrl(href);
    if (next !== href) {
      anchor.setAttribute("href", next);
    }
  };
  for (const type of ["pointerover", "focusin", "pointerdown", "click", "auxclick", "contextmenu"]) {
    target.addEventListener(type, rewrite, { capture: true, passive: true });
  }
}
