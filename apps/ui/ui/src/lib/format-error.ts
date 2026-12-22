import {
  collectErrorGraphCandidates,
  formatErrorMessage,
  readErrorCauses,
  stringifyNonErrorCause,
} from "@openclaw/normalization-core/error-coercion";
import { asNullableRecord } from "@openclaw/normalization-core/record-coerce";
import { t } from "../i18n/index.ts";
import { gatewayTransportErrorCode } from "@openclaw/gateway-client/browser";
import { chatServerErrorText } from "../polymind/chat/server-codes.ts";
import { localizeErrorValue, localizeServerError } from "../polymind/common/server-errors.ts";
import { redactToolDetail } from "./browser-redact.ts";
import {
  isProgrammingError,
  readErrorDisplayOverride,
  reportProgrammingError,
} from "./connection-error.ts";
import { isArchivedSessionLabelInUseError } from "./gateway-errors.ts";

export { UserFacingError } from "./connection-error.ts";

export function formatUiError(error: unknown, fallback = ""): string {
  if (isArchivedSessionLabelInUseError(error)) {
    return t("sessionsView.archivedSessionNameInUse");
  }
  const override = readErrorDisplayOverride(error, fallback);
  if (override !== undefined) {
    return override;
  }
  // POLYMIND: gateway transport errors are matched by their code, not by the English text (S2-133).
  if (gatewayTransportErrorCode(error)) {
    return localizeErrorValue(error);
  }
  // POLYMIND: Polymind server errors with a known detail code (attachment_*, session_not_found, unknown_model,
  // main_session_protected, ...) are worded in the UI language on every screen, not only in chat (S2-132, S2-31).
  const coded = chatServerErrorText(error);
  if (coded) {
    return coded;
  }
  let message = formatErrorMessage(error);
  for (const cause of collectErrorGraphCandidates(error, readErrorCauses)) {
    if (isProgrammingError(cause)) {
      if (typeof error === "object" && error !== null) {
        reportProgrammingError(error);
      }
      message = message.replace(` | ${cause.message}`, "");
    }
  }
  // POLYMIND: raw server texts ("unknown agent: x") become plain EN/TR text.
  return localizeServerError(redactToolDetail(message)) || fallback;
}

export function formatUiErrorDetails(error: unknown): string {
  const message = formatErrorMessage(error);
  const details = asNullableRecord(error)?.details;
  return redactToolDetail(
    details == null ? message : `${message}\n${stringifyNonErrorCause(details)}`,
  );
}

export function formatUiExternalText(value: string | null | undefined, fallback = ""): string {
  const text = value?.trim();
  return text ? redactToolDetail(text) : fallback;
}
