// POLYMIND: tell the server when this window changes its language. The server words its own texts (new chat names,
// error texts, approval warnings) in the language named in `connect`, so after a switch it kept answering in the old
// one until the window reconnected. A server that does not advertise the method is left alone.

import type { ApplicationGateway } from "./gateway.ts";
import { isGatewayMethodAdvertised } from "../lib/gateway-methods.ts";

export const SET_LANGUAGE_METHOD = "polymind.window.setLanguage";

type LanguageSource = {
  getRequestedLocale(): string;
  subscribe(listener: () => void): () => void;
};

/** Sends the language once per connection and again after every change. Returns the function that stops it. */
export function syncWindowLanguage(
  gateway: Pick<ApplicationGateway, "snapshot" | "subscribe">,
  language: LanguageSource,
): () => void {
  let sentHello: unknown = null;
  let sentLocale: string | null = null;
  const send = () => {
    const { client, hello, phase } = gateway.snapshot;
    if (
      !client ||
      !hello ||
      phase !== "connected" ||
      isGatewayMethodAdvertised({ hello }, SET_LANGUAGE_METHOD) !== true
    ) {
      return;
    }
    const locale = language.getRequestedLocale();
    if (sentHello === hello && sentLocale === locale) {
      return;
    }
    sentHello = hello;
    sentLocale = locale;
    // A failed call is repeated on the next connection or language change; the texts stay readable meanwhile.
    client.request(SET_LANGUAGE_METHOD, { locale }).catch(() => {
      if (sentHello === hello && sentLocale === locale) {
        sentHello = null;
      }
    });
  };
  const stopGateway = gateway.subscribe(send);
  const stopLanguage = language.subscribe(send);
  send();
  return () => {
    stopGateway();
    stopLanguage();
  };
}
