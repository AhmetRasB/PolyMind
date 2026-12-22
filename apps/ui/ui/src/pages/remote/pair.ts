import type { App } from "../../remote/app.ts";
import { tr } from "../../remote/i18n.ts";
import { PAIR_CANCEL_ARM_MS } from "../../remote/page-logic.ts";
import { normalizeShortCode, parsePairingLink, type PairProgress, type ParsedLink } from "../../remote/pairing.ts";
import { h, replace } from "./dom.ts";
import { banner, relayErrorText, spinnerRow, topBar, type Nav, type Page } from "./common.ts";
import { canScan, startScan } from "./scanner.ts";

export function renderPair(app: App, nav: Nav): Page {
  const body = h("div", { class: "r-main" });
  const wrap = h("div", { style: "display:contents" }, topBar(tr("pair.title"), { back: () => (app.cancelPairing(), nav.go({ name: "computers" })) }), body);
  let stopScan: (() => void) | null = null;
  let scanning = false;
  let drawGen = 0;
  let disposed = false;
  let running = false;
  /** the pending link the page last drew (a change elsewhere redraws the page when idle) */
  let shownLink: ParsedLink | null = app.state.pendingLink;

  const run = async (input: { kind: "link"; link: ParsedLink } | { kind: "code"; code: string }) => {
    if (running) return;
    running = true;
    drawGen++; // a camera still opening is switched off when it arrives
    stopScan?.();
    stopScan = null;
    const steps = h("div", { class: "r-list" });
    const sasBox = h("div");
    const err = h("div", { "aria-live": "assertive" });
    // Cancel shows where "Pair" was: it stays off for a moment, so the second tap of a double tap cannot cancel at once.
    const cancelBtn = h("button", { class: "r-btn block", type: "button", disabled: true, "data-testid": "pair-cancel", onclick: () => (app.cancelPairing(), nav.go({ name: "computers" })) }, tr("common.cancel")) as HTMLButtonElement;
    setTimeout(() => (cancelBtn.disabled = false), PAIR_CANCEL_ARM_MS);
    replace(body, h("div", { class: "r-card" }, h("h2", null, tr("pair.working")), steps, sasBox), err, cancelBtn);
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
      // app.pair dropped a failed link (so Back and other routes can leave this page); "Try again" puts it back.
      shownLink = app.state.pendingLink;
      const retry = () => {
        running = false;
        if (input.kind === "link" && !app.state.pendingLink) app.set({ pendingLink: input.link });
        shownLink = app.state.pendingLink;
        draw();
      };
      replace(body, banner("error", relayErrorText(e)), h("button", { class: "r-btn primary block", type: "button", "data-testid": "pair-retry", onclick: retry }, tr("pair.tryAgain")));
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
    drawGen++;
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
          // One camera at a time: a second tap while the permission prompt is open must not start a second stream.
          if (scanning || stopScan) return;
          scanning = true;
          const gen = ++drawGen;
          try {
            replace(scanBox, video);
            const stop = await startScan(video, (text) => {
              stopScan = null;
              if (!fromText(text)) replace(scanBox, banner("error", tr("pair.err.PAIRING_BAD_URL")));
            });
            // Left the page or redrew it while the camera was opening: switch the camera off again at once.
            if (disposed || gen !== drawGen) stop();
            else stopScan = stop;
          } catch {
            if (!disposed && gen === drawGen) replace(scanBox, banner("error", tr("pair.scan.denied")));
          } finally {
            scanning = false;
          }
        },
      },
      tr("pair.scan"),
    );
    const paste = h("input", { class: "r-input", id: "paste", placeholder: "https://…/p#…", autocomplete: "off", autocapitalize: "off", spellcheck: false, "data-testid": "paste-input" }) as HTMLInputElement;
    const code = h("input", { class: "r-input", id: "code", placeholder: "ABCD-EFGHJK", autocomplete: "off", autocapitalize: "characters", spellcheck: false, maxlength: 14, "data-testid": "code-input" }) as HTMLInputElement;
    // Each error shows next to its own field (on a small screen a message at the bottom of the page is out of sight).
    const pasteMsg = h("div", { "aria-live": "polite" });
    const codeMsg = h("div", { "aria-live": "polite" });
    const usePaste = () => {
      if (!fromText(paste.value)) replace(pasteMsg, banner("error", tr("pair.err.PAIRING_BAD_URL")));
    };
    const useCode = () => {
      const n = normalizeShortCode(app.proto!, code.value);
      if (!n) return replace(codeMsg, banner("error", tr("pair.err.BAD_CODE")));
      replace(codeMsg);
      void run({ kind: "code", code: n });
    };
    const onEnter = (fn: () => void) => (e: Event) => {
      const k = e as KeyboardEvent;
      if (k.key === "Enter" && !k.isComposing) {
        k.preventDefault();
        fn();
      }
    };
    paste.addEventListener("keydown", onEnter(usePaste));
    code.addEventListener("keydown", onEnter(useCode));
    replace(
      body,
      h("div", { class: "r-card" }, h("h2", null, tr("pair.intro")), h("p", { class: "r-muted" }, tr("pair.introHelp")), canScan() ? scanBtn : h("div", { class: "r-banner" }, tr("pair.scan.unsupported")), scanBox),
      h(
        "div",
        { class: "r-card" },
        h("h2", null, tr("pair.paste.title")),
        h("div", { class: "r-field" }, h("label", { for: "paste" }, tr("pair.paste.label")), paste),
        h("button", { class: "r-btn block", type: "button", "data-testid": "paste-go", onclick: usePaste }, tr("pair.paste.go")),
        pasteMsg,
      ),
      h(
        "div",
        { class: "r-card" },
        h("h2", null, tr("pair.code.title")),
        h("p", { class: "r-muted" }, tr("pair.code.help")),
        h("div", { class: "r-field" }, h("label", { for: "code" }, tr("pair.code.label")), code),
        h("button", { class: "r-btn block", type: "button", "data-testid": "code-go", onclick: useCode }, tr("pair.code.go")),
        codeMsg,
      ),
    );
  };

  draw();
  shownLink = app.state.pendingLink;
  const off = app.onChange(() => {
    // A link set or dropped elsewhere (a QR opened while this page shows): redraw when idle. Other state changes must not
    // redraw, that would switch off a running camera and drop what the user typed.
    if (running || app.state.pendingLink === shownLink) return;
    shownLink = app.state.pendingLink;
    draw();
  });
  return {
    el: wrap,
    dispose: () => {
      disposed = true;
      drawGen++;
      off();
      stopScan?.();
      stopScan = null;
      // Left by the browser's back button or a route change while pairing ran: stop it, so the computer does not keep asking
      // its user to approve a phone that is gone. A finished pairing has nothing left to stop.
      if (running) app.abortPairing();
    },
  };
}
