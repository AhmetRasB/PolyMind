import type { App } from "../../remote/app.ts";
import { tr } from "../../remote/i18n.ts";
import { normalizeShortCode, parsePairingLink, type PairProgress, type ParsedLink } from "../../remote/pairing.ts";
import { h, replace } from "./dom.ts";
import { banner, relayErrorText, spinnerRow, topBar, type Nav, type Page } from "./common.ts";
import { canScan, startScan } from "./scanner.ts";

export function renderPair(app: App, nav: Nav): Page {
  const body = h("div", { class: "r-main" });
  const wrap = h("div", { style: "display:contents" }, topBar(tr("pair.title"), { back: () => (app.cancelPairing(), nav.go({ name: "computers" })) }), body);
  let stopScan: (() => void) | null = null;
  let running = false;

  const run = async (input: { kind: "link"; link: ParsedLink } | { kind: "code"; code: string }) => {
    if (running) return;
    running = true;
    stopScan?.();
    stopScan = null;
    const steps = h("div", { class: "r-list" });
    const sasBox = h("div");
    const err = h("div", { "aria-live": "assertive" });
    replace(body, h("div", { class: "r-card" }, h("h2", null, tr("pair.working")), steps, sasBox), err, h("button", { class: "r-btn block", type: "button", onclick: () => (app.cancelPairing(), nav.go({ name: "computers" })) }, tr("common.cancel")));
    const onProgress = (p: PairProgress) => {
      const name = p.computerName ?? "";
      if (p.step === "lookup") replace(steps, spinnerRow(tr("pair.step.lookup")));
      else if (p.step === "connecting") replace(steps, spinnerRow(tr("pair.step.connecting", { name })));
      else if (p.step === "handshake") replace(steps, spinnerRow(tr("pair.step.handshake")));
      else if (p.step === "confirm") {
        replace(steps, spinnerRow(tr("pair.step.confirm", { name })));
        replace(
          sasBox,
          p.sas ? h("div", { class: "r-sas", "data-testid": "sas" }, p.sas) : null,
          h("p", { class: "r-muted" }, p.sas ? tr("pair.sasHelp") : tr("pair.approveHelp")),
        );
      } else if (p.step === "approved") replace(steps, spinnerRow(tr("pair.step.done")));
    };
    try {
      const c = await app.pair(input, onProgress);
      replace(
        body,
        banner("ok", tr("pair.success", { name: c.name })),
        h("a", { class: "r-btn primary block", href: `#/c/${c.id}`, "data-testid": "pair-open" }, tr("pair.open")),
        h("a", { class: "r-btn block", href: "#/" }, tr("pair.backToList")),
      );
    } catch (e) {
      replace(body, banner("error", relayErrorText(e)), h("button", { class: "r-btn primary block", type: "button", onclick: () => ((running = false), draw()) }, tr("pair.tryAgain")));
    }
  };

  const fromText = (text: string): boolean => {
    try {
      const link = parsePairingLink(app.proto!, text);
      app.set({ pendingLink: link });
      draw();
      return true;
    } catch {
      return false;
    }
  };

  const draw = () => {
    const link = app.state.pendingLink;
    stopScan?.();
    stopScan = null;
    if (link) {
      const foreign = link.relayOrigin !== app.origin;
      replace(
        body,
        h(
          "div",
          { class: "r-card" },
          h("h2", null, tr("pair.link.title")),
          h("p", { class: "r-muted" }, tr("pair.link.relay", { host: link.relayHost })),
          foreign ? banner("warn", tr("pair.link.foreignRelay", { host: link.relayHost, own: new URL(app.origin).host })) : null,
          foreign
            ? h("button", { class: "r-btn danger block", type: "button", "data-testid": "use-relay", onclick: () => (app.useRelay(link.relayOrigin), nav.replace({ name: "login" })) }, tr("pair.link.useRelay"))
            : h("button", { class: "r-btn primary block", type: "button", "data-testid": "pair-go", onclick: () => void run({ kind: "link", link }) }, tr("pair.link.go")),
          h("button", { class: "r-btn block", type: "button", onclick: () => (app.set({ pendingLink: null }), draw()) }, tr("common.cancel")),
        ),
      );
      return;
    }
    const video = h("video", { class: "r-video", playsinline: true, muted: true }) as HTMLVideoElement;
    const scanBox = h("div", { class: "r-list" });
    const scanBtn = h(
      "button",
      {
        class: "r-btn primary block",
        type: "button",
        "data-testid": "scan-btn",
        onclick: async () => {
          try {
            replace(scanBox, video);
            stopScan = await startScan(video, (text) => {
              stopScan = null;
              if (!fromText(text)) replace(scanBox, banner("error", tr("pair.err.PAIRING_BAD_URL")));
            });
          } catch {
            replace(scanBox, banner("error", tr("pair.scan.denied")));
          }
        },
      },
      tr("pair.scan"),
    );
    const paste = h("input", { class: "r-input", id: "paste", placeholder: "https://…/p#…", autocomplete: "off", autocapitalize: "off", spellcheck: false, "data-testid": "paste-input" }) as HTMLInputElement;
    const code = h("input", { class: "r-input", id: "code", placeholder: "ABCD-EFGHJK", autocomplete: "off", autocapitalize: "characters", spellcheck: false, maxlength: 14, "data-testid": "code-input" }) as HTMLInputElement;
    const msg = h("div", { "aria-live": "polite" });
    replace(
      body,
      h("div", { class: "r-card" }, h("h2", null, tr("pair.intro")), h("p", { class: "r-muted" }, tr("pair.introHelp")), canScan() ? scanBtn : h("div", { class: "r-banner" }, tr("pair.scan.unsupported")), scanBox),
      h(
        "div",
        { class: "r-card" },
        h("h2", null, tr("pair.paste.title")),
        h("div", { class: "r-field" }, h("label", { for: "paste" }, tr("pair.paste.label")), paste),
        h(
          "button",
          {
            class: "r-btn block",
            type: "button",
            "data-testid": "paste-go",
            onclick: () => {
              if (!fromText(paste.value)) replace(msg, banner("error", tr("pair.err.PAIRING_BAD_URL")));
            },
          },
          tr("pair.paste.go"),
        ),
      ),
      h(
        "div",
        { class: "r-card" },
        h("h2", null, tr("pair.code.title")),
        h("p", { class: "r-muted" }, tr("pair.code.help")),
        h("div", { class: "r-field" }, h("label", { for: "code" }, tr("pair.code.label")), code),
        h(
          "button",
          {
            class: "r-btn block",
            type: "button",
            "data-testid": "code-go",
            onclick: () => {
              const n = normalizeShortCode(app.proto!, code.value);
              if (!n) return replace(msg, banner("error", tr("pair.err.BAD_CODE")));
              void run({ kind: "code", code: n });
            },
          },
          tr("pair.code.go"),
        ),
      ),
      msg,
    );
  };

  draw();
  const off = app.onChange(() => {
    // the pending link may be set by a scan or paste: redraw only when idle
    if (!running && !body.querySelector("input:focus")) draw();
  });
  return {
    el: wrap,
    dispose: () => {
      off();
      stopScan?.();
    },
  };
}
