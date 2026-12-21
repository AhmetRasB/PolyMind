// POLYMIND: in-app navigation helpers of the Code view (kept import-free: the main bundle uses them).

/** Opens an in-app link the way a click on an anchor does (the app routes it without a reload). */
export function followAppLink(href: string) {
  const a = document.createElement("a");
  a.href = href;
  a.setAttribute("data-app-route", "");
  a.style.display = "none";
  // the shell's click handler routes anchors with data-app-route inside the shell without a page reload
  (document.querySelector(".shell") ?? document.body).append(a);
  a.click();
  a.remove();
}

export function chatHrefFromHere(): string {
  const from = new URLSearchParams(window.location.search).get("from");
  return from && from.startsWith("/") && !from.startsWith("//") ? from : "/chat";
}
