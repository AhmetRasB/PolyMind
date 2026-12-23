// POLYMIND: typed reader for hello's attachment policy (S2-170). The Polymind server sends maxCount (files per
// message) and maxBytes (crates/pm-ui-server conn.rs); the schema in gateway-protocol frames.ts matches that.

import type { GatewayHelloOk } from "../api/gateway.ts";

export type HelloAttachmentPolicy = Pick<NonNullable<GatewayHelloOk["policy"]>, "attachments">;

/** The server's per-message file limit from hello, or null when it names none. */
export function helloAttachmentMaxCount(policy: HelloAttachmentPolicy | null | undefined): number | null {
  const n = policy?.attachments?.maxCount;
  return typeof n === "number" && Number.isInteger(n) && n > 0 ? n : null;
}
