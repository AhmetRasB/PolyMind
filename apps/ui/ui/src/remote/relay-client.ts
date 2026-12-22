// HTTP client for the relay API (docs/REMOTE_CONTRACTS.md section 2). No cookies, bearer tokens only,
// tokens never in URLs, nothing here logs a token, a code or an address.

export type RelaySession = {
  account_id: string;
  token_type: string;
  access_token: string;
  access_expires_in: number;
  refresh_token: string;
  refresh_expires_in: number;
  terms_required: boolean;
  terms_version: string;
};

export type StoredSession = {
  accountId: string;
  accessToken: string;
  accessExpiresAt: number; // ms
  refreshToken: string;
  refreshExpiresAt: number; // ms
  termsRequired: boolean;
  termsVersion: string;
};

export type RelayDevice = {
  id: string;
  name: string;
  kind: "desktop" | "phone";
  ed25519_pub: string;
  x25519_pub: string;
  created_at: number;
  last_seen: number | null;
  revoked_at: number | null;
  online: boolean;
};

export type OfferLookup = {
  pair_id: string;
  expires_at: number;
  desktop_device_id: string;
  desktop_name: string;
  desktop_ed25519_pub: string;
  desktop_x25519_pub: string;
};

export type AccountEvent = { kind: string; detail?: string | null; ip?: string | null; at: number };

export class RelayError extends Error {
  readonly status: number;
  readonly code: string;
  readonly details: Record<string, unknown>;
  readonly retryAfter: number | undefined;
  constructor(status: number, code: string, message: string, details: Record<string, unknown> = {}, retryAfter?: number) {
    super(message);
    this.name = "RelayError";
    this.status = status;
    this.code = code;
    this.details = details;
    this.retryAfter = retryAfter;
  }
  /** The relay could not be reached. Local refusals (ABORTED, INSECURE_RELAY) also carry status 0 but are not network errors. */
  get isNetwork(): boolean {
    return this.status === 0 && this.code === "NETWORK";
  }
}

export interface SessionStore {
  load(): Promise<StoredSession | null>;
  save(session: StoredSession): Promise<void>;
  clear(): Promise<void>;
}

export class MemorySessionStore implements SessionStore {
  value: StoredSession | null = null;
  async load() {
    return this.value;
  }
  async save(s: StoredSession) {
    this.value = s;
  }
  async clear() {
    this.value = null;
  }
}

export type RelayClientOptions = {
  baseUrl: string; // https://relay.example (http only for localhost / 127.0.0.1)
  store: SessionStore;
  fetchImpl?: typeof fetch;
  now?: () => number;
  onSignedOut?: (reason: "revoked" | "expired" | "logout") => void;
};

const REFRESH_SKEW_MS = 30_000;

export function isLocalHost(host: string): boolean {
  const h = host.replace(/:\d+$/, "").toLowerCase();
  return h === "localhost" || h === "127.0.0.1" || h === "[::1]";
}

/** `relay` host from the QR (`host[:port]`) to an origin. http is accepted for loopback only. */
export function relayOriginForHost(host: string): string {
  return `${isLocalHost(host) ? "http" : "https"}://${host}`;
}

export function relayWsUrl(origin: string, role: "phone" | "desktop"): string {
  const u = new URL(origin);
  u.protocol = u.protocol === "https:" ? "wss:" : "ws:";
  u.pathname = "/v1/ws";
  u.search = `?role=${role}`;
  u.hash = "";
  return u.href;
}

export class RelayClient {
  readonly baseUrl: string;
  private readonly store: SessionStore;
  private readonly fetchImpl: typeof fetch;
  private readonly now: () => number;
  private readonly onSignedOut: RelayClientOptions["onSignedOut"];
  private session: StoredSession | null = null;
  private loaded = false;
  private refreshing: Promise<StoredSession> | null = null;

  constructor(opts: RelayClientOptions) {
    const u = new URL(opts.baseUrl);
    if (u.protocol !== "https:" && !isLocalHost(u.host)) {
      throw new RelayError(0, "INSECURE_RELAY", "relay must use https");
    }
    this.baseUrl = u.origin;
    this.store = opts.store;
    this.fetchImpl = opts.fetchImpl ?? ((...a) => fetch(...a));
    this.now = opts.now ?? Date.now;
    this.onSignedOut = opts.onSignedOut;
  }

  // ---- raw transport
  private async call<T>(method: string, path: string, body?: unknown, bearer?: string): Promise<T> {
    const headers: Record<string, string> = { Accept: "application/json" };
    if (body !== undefined) headers["Content-Type"] = "application/json";
    if (bearer) headers.Authorization = `Bearer ${bearer}`;
    let res: Response;
    try {
      res = await this.fetchImpl(`${this.baseUrl}${path}`, {
        method,
        headers,
        body: body === undefined ? undefined : JSON.stringify(body),
        credentials: "omit",
        cache: "no-store",
        referrerPolicy: "no-referrer",
      });
    } catch {
      throw new RelayError(0, "NETWORK", "relay unreachable");
    }
    let json: unknown = null;
    try {
      json = await res.json();
    } catch {
      /* empty or non-JSON body */
    }
    if (!res.ok) {
      const e = (json as { error?: { code?: string; message?: string; details?: Record<string, unknown> } } | null)?.error;
      const ra = Number(res.headers.get("Retry-After"));
      throw new RelayError(res.status, e?.code ?? "HTTP_" + res.status, e?.message ?? res.statusText, e?.details ?? {}, Number.isFinite(ra) && ra > 0 ? ra : undefined);
    }
    return json as T;
  }

  // ---- session handling
  private fromWire(s: RelaySession): StoredSession {
    const t = this.now();
    return {
      accountId: s.account_id,
      accessToken: s.access_token,
      accessExpiresAt: t + s.access_expires_in * 1000,
      refreshToken: s.refresh_token,
      refreshExpiresAt: t + s.refresh_expires_in * 1000,
      termsRequired: s.terms_required,
      termsVersion: s.terms_version,
    };
  }

  async currentSession(): Promise<StoredSession | null> {
    if (!this.loaded) {
      this.session = await this.store.load();
      this.loaded = true;
    }
    return this.session;
  }

  async adopt(wire: RelaySession): Promise<StoredSession> {
    this.session = this.fromWire(wire);
    this.loaded = true;
    await this.store.save(this.session);
    return this.session;
  }

  private async drop(reason: "revoked" | "expired" | "logout"): Promise<void> {
    this.session = null;
    this.loaded = true;
    await this.store.clear();
    this.onSignedOut?.(reason);
  }

  async refresh(): Promise<StoredSession> {
    if (this.refreshing) return this.refreshing;
    this.refreshing = (async () => {
      const cur = await this.currentSession();
      if (!cur) throw new RelayError(401, "UNAUTHORIZED", "not signed in");
      try {
        const r = await this.call<{ session: RelaySession }>("POST", "/v1/auth/refresh", { refresh_token: cur.refreshToken });
        return await this.adopt(r.session);
      } catch (e) {
        if (e instanceof RelayError) {
          if (e.code === "SESSION_REVOKED" || e.code === "UNAUTHORIZED") await this.drop("revoked");
          else if (e.code === "TOKEN_EXPIRED") await this.drop("expired");
        }
        throw e;
      }
    })().finally(() => {
      this.refreshing = null;
    });
    return this.refreshing;
  }

  /** A valid access token, refreshing when it is about to expire. */
  async accessToken(): Promise<string> {
    let s = await this.currentSession();
    if (!s) throw new RelayError(401, "UNAUTHORIZED", "not signed in");
    if (s.accessExpiresAt - this.now() < REFRESH_SKEW_MS) s = await this.refresh();
    return s.accessToken;
  }

  private async authed<T>(method: string, path: string, body?: unknown): Promise<T> {
    const token = await this.accessToken();
    try {
      return await this.call<T>(method, path, body, token);
    } catch (e) {
      // An expired token, or one the relay no longer knows (its database was reset, the session ended elsewhere): refresh
      // once. When the refresh is refused too, `refresh` drops the session and `onSignedOut` sends the user to sign in,
      // instead of leaving a "you are signed out" banner with no way on.
      if (e instanceof RelayError && (e.code === "TOKEN_EXPIRED" || e.code === "UNAUTHORIZED")) {
        const s = await this.refresh();
        return this.call<T>(method, path, body, s.accessToken);
      }
      if (e instanceof RelayError && e.code === "SESSION_REVOKED") await this.drop("revoked");
      throw e;
    }
  }

  // ---- sign-in
  health() {
    return this.call<{ status: string; version: string }>("GET", "/healthz");
  }
  termsInfo() {
    return this.call<{ current_version: string }>("GET", "/v1/auth/terms");
  }
  githubStart(termsVersion?: string) {
    return this.call<{ request_id: string; user_code: string; verification_uri: string; expires_in: number; interval: number }>(
      "POST",
      "/v1/auth/github/start",
      termsVersion ? { terms_version: termsVersion } : {},
    );
  }
  emailStart(email: string, termsVersion?: string) {
    return this.call<{ request_id: string; expires_in: number; interval: number; message: string }>("POST", "/v1/auth/email/start", {
      email,
      ...(termsVersion ? { terms_version: termsVersion } : {}),
    });
  }
  emailVerify(requestId: string, code: string) {
    return this.call<{ status: string }>("POST", "/v1/auth/email/verify", { request_id: requestId, code });
  }
  /** One poll; on `approved` the session is stored. */
  async poll(kind: "github" | "email", requestId: string): Promise<{ status: "pending" | "slow_down"; interval: number } | { status: "approved"; session: StoredSession }> {
    const r = await this.call<{ status: string; interval?: number; session?: RelaySession }>("POST", `/v1/auth/${kind}/poll`, { request_id: requestId });
    if (r.status === "approved" && r.session) return { status: "approved", session: await this.adopt(r.session) };
    return { status: r.status === "slow_down" ? "slow_down" : "pending", interval: r.interval ?? 5 };
  }

  /** Ends the session here in any case; resolves to false when the relay could not be told (it then expires there). */
  async logout(): Promise<boolean> {
    let told = true;
    try {
      await this.authed("POST", "/v1/auth/logout");
    } catch (e) {
      // A session the relay no longer knows is as good as logged out there.
      told = e instanceof RelayError && (e.status === 401 || e.status === 404);
    }
    await this.drop("logout");
    return told;
  }

  async acceptTerms(version: string) {
    const r = await this.authed<{ accepted_version: string; accepted_at: number; terms_required: boolean }>("POST", "/v1/auth/terms", { version });
    const s = await this.currentSession();
    if (s) {
      s.termsRequired = r.terms_required;
      await this.store.save(s);
    }
    return r;
  }
  termsStatus() {
    return this.authed<{ current_version: string; accepted_version?: string; accepted_at?: number; terms_required?: boolean }>("GET", "/v1/auth/terms");
  }

  // ---- devices and offers
  async listDevices(includeRevoked = false): Promise<RelayDevice[]> {
    const r = await this.authed<{ devices: RelayDevice[] }>("GET", `/v1/devices${includeRevoked ? "?include_revoked=true" : ""}`);
    return r.devices;
  }
  enrollDevice(input: { kind: "phone"; name: string; ed25519_pub: string; x25519_pub: string }) {
    return this.authed<{ device: RelayDevice; created: boolean }>("POST", "/v1/devices", input);
  }
  renameDevice(id: string, name: string) {
    return this.authed<{ ok: boolean }>("PATCH", `/v1/devices/${id}`, { name });
  }
  revokeDevice(id: string) {
    return this.authed<{ revoked: boolean; id: string }>("DELETE", `/v1/devices/${id}`);
  }
  lookupOffer(input: { pair_id: string } | { short_code: string }) {
    return this.authed<OfferLookup>("POST", "/v1/offers/lookup", input);
  }

  // ---- account
  account() {
    return this.authed<{ id: string; email: string | null; github_linked: boolean; terms_required: boolean; current_terms_version: string; terms_version: string | null }>("GET", "/v1/account");
  }
  accountEvents() {
    return this.authed<{ events: AccountEvent[] }>("GET", "/v1/account/events");
  }
  deleteAccount() {
    return this.authed<{ deleted: boolean }>("DELETE", "/v1/account");
  }
}

/**
 * Poll until approved (or an error is thrown). Honors `interval` and `slow_down`; `sleep` is injectable for tests.
 */
export async function pollUntilApproved(
  client: RelayClient,
  kind: "github" | "email",
  requestId: string,
  opts: { interval: number; signal?: AbortSignal; sleep?: (ms: number) => Promise<void>; onTick?: () => void },
): Promise<StoredSession> {
  const sleep = opts.sleep ?? ((ms) => new Promise<void>((r) => setTimeout(r, ms)));
  let interval = Math.max(1, opts.interval);
  for (;;) {
    if (opts.signal?.aborted) throw new RelayError(0, "ABORTED", "aborted");
    await sleep(interval * 1000);
    if (opts.signal?.aborted) throw new RelayError(0, "ABORTED", "aborted");
    opts.onTick?.();
    let r;
    try {
      r = await client.poll(kind, requestId);
    } catch (e) {
      // A network blip must not end a sign-in that GitHub or the mail code could still complete.
      if (e instanceof RelayError && e.isNetwork) continue;
      throw e;
    }
    if (r.status === "approved") return r.session;
    interval = Math.max(1, r.interval);
  }
}
