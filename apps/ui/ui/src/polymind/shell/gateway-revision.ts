// POLYMIND: shell
// `app.gateway.snapshot` is a plain value, not a Solid signal. A page opened by deep link or reload renders before the
// gateway's `hello` arrives, read "method not advertised" once, and never re-rendered. This revision signal is bumped on
// every gateway snapshot change; stores read it inside `advertised()` so the page re-evaluates when `hello` lands.
import { createSignal } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";

const [revision, setRevision] = createSignal(0);
let bound: ApplicationContext | undefined;
let stop: (() => void) | undefined;

export function trackGateway(app: ApplicationContext): void {
  if (bound === app) {
    return;
  }
  stop?.();
  bound = app;
  stop = app.gateway.subscribe(() => setRevision((v) => v + 1));
}

export function gatewayRevision(): number {
  return revision();
}
