// POLYMIND: some browsers refuse every service worker script fetch. Seen in an embedded browser pane, where even a
// one-line worker on a plain static server fails with "An unknown error occurred when fetching the script". The
// app works without the worker (it only adds the offline cache), so that case is noted once per tab session at
// info level instead of a warning on every page load. Other registration errors still warn.

const NOTED_KEY = "polymind.sw-unavailable-noted";

export function isServiceWorkerFetchRefused(error: unknown): boolean {
  return (
    error instanceof TypeError && /unknown error occurred when fetching the script/iu.test(error.message)
  );
}

type Logger = Pick<Console, "info" | "warn">;
type Flags = Pick<Storage, "getItem" | "setItem">;

function sessionFlags(): Flags | null {
  try {
    return typeof sessionStorage === "undefined" ? null : sessionStorage;
  } catch {
    return null;
  }
}

export function reportServiceWorkerRegistrationError(
  error: unknown,
  logger: Logger = console,
  flags: Flags | null = sessionFlags(),
): void {
  if (!isServiceWorkerFetchRefused(error)) {
    logger.warn("OpenClaw service worker registration failed.", error);
    return;
  }
  try {
    if (flags?.getItem(NOTED_KEY) === "1") {
      return;
    }
    flags?.setItem(NOTED_KEY, "1");
  } catch {
    // storage blocked: note it every time, at info level
  }
  logger.info("This browser does not allow the offline cache (service worker); Polymind works without it.");
}
