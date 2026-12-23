// POLYMIND: the Requests card line. Stopped requests (the user pressed Stop) are counted by the server apart from
// errors (feat_usage.rs message_counts `stopped`, S2-103); they are not shown as succeeded.

import { t } from "../../lib/reactive/i18n.ts";

type MessageCounts = { assistant: number; errors: number; stopped?: number };

export function usageRequestCountsText(messages: MessageCounts): string {
  const stopped = typeof messages.stopped === "number" && messages.stopped > 0 ? messages.stopped : 0;
  if (stopped === 0) {
    return t("usage.overview.requestCounts", {
      ok: messages.assistant.toLocaleString(),
      failed: messages.errors.toLocaleString(),
    });
  }
  return t("usage.overview.requestCountsStopped", {
    ok: Math.max(0, messages.assistant - stopped).toLocaleString(),
    stopped: stopped.toLocaleString(),
    failed: messages.errors.toLocaleString(),
  });
}
