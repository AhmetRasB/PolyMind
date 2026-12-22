// POLYMIND: "Meeting detected: <app>. Record?" toast, shown on every page. The server watches for call apps (and,
// when the user allowed it, Google Meet tabs) and pushes a `polymind.meetings.event` with kind "detected".
import type { ApplicationContext } from "../../app/context-types.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { showToast } from "../../lib/toast.ts";
import { pmr } from "./record-i18n.ts";
import { detectionToast, type Detected } from "./record-logic.ts";
import { serverError, serverText } from "./server-i18n.ts";

const EVENT = "polymind.meetings.event";

export function installMeetingDetect(app: ApplicationContext): void {
  const shown = new Set<string>();
  // The client the watcher was started on: a reconnect (new client, e.g. after the server restarted) starts it again.
  let startedOn: unknown = null;

  function toast(d: Detected) {
    shown.add(d.id);
    showToast({
      message: pmr("detect.toast", { app: d.app }),
      description: serverText(d.reason),
      severity: "info",
      dedupeKey: `meeting-detected:${d.id}`,
      durationMs: 30_000,
      actionLabel: pmr("detect.start"),
      actionPrimary: true,
      onAction: () => void start(d),
      onDismiss: (reason) => {
        if (reason === "dismiss") {
          void app.gateway.snapshot.client?.request("polymind.meetings.record.dismissDetected", { id: d.id }).catch(() => undefined);
        }
      },
    });
  }

  async function start(d: Detected) {
    const client = app.gateway.snapshot.client;
    if (!client) {
      return;
    }
    try {
      const r = await client.request<{ meetingId: string }>("polymind.meetings.record.start", {
        title: `${d.app} ${new Date().toLocaleString(getLocale() === "tr" ? "tr-TR" : undefined, { dateStyle: "medium", timeStyle: "short" })}`,
        summaryLanguage: getLocale() === "tr" ? "tr" : "en",
      });
      showToast({ message: pmr("detect.started"), severity: "success" });
      app.navigate("meetings", { search: `?id=${encodeURIComponent(r.meetingId)}` });
    } catch (e) {
      const code = (e as { code?: string; gatewayCode?: string })?.code ?? (e as { gatewayCode?: string })?.gatewayCode;
      // The one-time recording notice is confirmed on the Meetings page: take the user there.
      if (code === "CONSENT_REQUIRED") {
        app.navigate("meetings", { search: "" });
      }
      showToast({ message: pmr("toast.failed", { message: serverError(e) }), severity: "error" });
    }
  }

  function advertises(methods: unknown): boolean {
    return Array.isArray(methods) && methods.includes("polymind.meetings.record.detect");
  }

  app.gateway.subscribe((snapshot) => {
    if (snapshot.phase !== "connected") {
      startedOn = null;
      return;
    }
    if (snapshot.phase !== "connected" || !snapshot.client || startedOn === snapshot.client || !advertises(snapshot.hello?.features?.methods)) {
      return;
    }
    startedOn = snapshot.client;
    // Starts the server-side watcher and shows a call that is already running when the app opens.
    void snapshot.client
      .request<{ detected?: Detected[] }>("polymind.meetings.record.detect", {})
      .then((r) => {
        const next = detectionToast(r.detected, shown);
        if (next) {
          toast(next);
        }
      })
      .catch(() => undefined);
  });

  app.gateway.subscribeEvents((frame) => {
    if (frame.event !== EVENT) {
      return;
    }
    const p = (frame.payload ?? {}) as { kind?: string; new?: Detected[] };
    if (p.kind !== "detected") {
      return;
    }
    for (const d of p.new ?? []) {
      if (!shown.has(d.id)) {
        toast(d);
      }
    }
  });
}
