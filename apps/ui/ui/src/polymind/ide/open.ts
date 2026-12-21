// POLYMIND: entry points into the Code view from other pages (Files panel, chat file links).
import { pathForRoute } from "../../app-route-paths.ts";
import { resolveControlUiPaths } from "../../app/browser.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { followAppLink } from "./link.ts";

/** Does the connected server have the Code view? Used to gate the entry points. */
export function ideAdvertised(snapshot: Parameters<typeof isGatewayMethodAdvertised>[0]): boolean {
  return isGatewayMethodAdvertised(snapshot, "polymind.ide.file.read") === true;
}

function basePath(): string {
  return resolveControlUiPaths(window.location.pathname)[0];
}

/** Opens the Code view for a chat's project folder, optionally at a file and line. The current page is remembered ("from") so the Code view can lead back. */
export function openCodeView(target: { sessionKey: string; file?: string | null; line?: number | null }) {
  const url = new URL(pathForRoute("code", basePath()), window.location.origin);
  url.searchParams.set("session", target.sessionKey);
  if (target.file) {
    url.searchParams.set("file", target.file);
  }
  if (target.line) {
    url.searchParams.set("line", String(target.line));
  }
  const here = window.location.pathname + window.location.search;
  if (!window.location.pathname.endsWith("/code")) {
    url.searchParams.set("from", here);
  }
  followAppLink(url.pathname + url.search);
}

/** Opens the Code view for a registered project (Projects page). */
export function openCodeViewForProject(projectId: string) {
  const url = new URL(pathForRoute("code", basePath()), window.location.origin);
  url.searchParams.set("project", projectId);
  followAppLink(url.pathname + url.search);
}
