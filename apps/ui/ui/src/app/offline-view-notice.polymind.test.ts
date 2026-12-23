// S2-102: a page that cannot load while the server is down says why, and the notice goes away after.
import { describe, expect, it } from "vitest";
import type { ToastOptions } from "../lib/toast.ts";
import { OFFLINE_VIEW_NOTICE_KEY, showOfflineViewNotice } from "./offline-view-notice.ts";

describe("showOfflineViewNotice", () => {
  it("shows one lasting warning and closes it when the wait ends", () => {
    const shown: ToastOptions[] = [];
    const end = showOfflineViewNotice((options) => shown.push(options));
    expect(shown).toHaveLength(1);
    const [notice] = shown;
    expect(notice?.severity).toBe("warning");
    expect(notice?.dedupeKey).toBe(OFFLINE_VIEW_NOTICE_KEY);
    expect(notice?.durationMs).toBeNull();
    expect(notice?.message).toBe("Waiting for the app to be reachable to finish loading.");
    expect(notice?.signal?.aborted).toBe(false);
    end();
    expect(notice?.signal?.aborted).toBe(true);
  });
});
