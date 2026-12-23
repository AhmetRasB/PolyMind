// Application controller for the remote (phone) build: owns relay client, key store, identity, pairing and the live
// gateway session. Pages in src/pages/remote/* are thin views over this object.
import { enrollPhone, loadPhoneIdentity, type PhoneIdentity } from "./device.ts";
import { GatewaySession, type GatewayStatus, type HelloInfo } from "./gateway-lite.ts";
import { IndexedDbKV, KeyStore, MemoryKV, type KV, type PinnedComputer } from "./key-store.ts";
import { PairError, pairPhone, parsePairingLink, takeFragmentFromLocation, type PairProgress, type ParsedLink } from "./pairing.ts";
import { b64u, fromB64u, loadProto, type ProtoModule } from "./proto.ts";
import type { CloseKind } from "./reconnect.ts";
import { RelayClient, RelayError, relayWsUrl, type RelayDevice, type StoredSession } from "./relay-client.ts";
import { RemoteSocket } from "./remote-socket.ts";
import { nameProblem } from "../lib/name-rule.ts";

export type RemoteConfig = {
  relayUrl: string;
  termsUrl: string;
  appName?: string;
};

export const DEFAULT_CONFIG: RemoteConfig = {
  relayUrl: "https://polymind-relay.agotasoft.com",
  termsUrl: "https://polymind.agotasoft.com/terms",
};

export async function loadConfig(fetchImpl: typeof fetch = fetch): Promise<RemoteConfig> {
  try {
    const r = await fetchImpl("/config.json", { cache: "no-store", credentials: "omit" });
    if (r.ok) {
      const j = (await r.json()) as Partial<RemoteConfig>;
      return { ...DEFAULT_CONFIG, ...(typeof j.relayUrl === "string" ? { relayUrl: j.relayUrl } : {}), ...(typeof j.termsUrl === "string" ? { termsUrl: j.termsUrl } : {}) };
    }
  } catch {
    /* use defaults */
  }
  return DEFAULT_CONFIG;
}

export type ActivityEntry = { at: number; kind: string; detail?: string };

/** A reconnect within this long of the last "connected" row for the same computer adds no new row. */
export const CONNECTED_LOG_QUIET_MS = 10 * 60_000;

/**
 * True when a "connected" row would only repeat the newest one: every reload or reconnect used to add a row, and the
 * log filled with "Connected · Office PC". The newest "connected" row counts while nothing else happened since.
 */
export function isRepeatConnect(activity: readonly ActivityEntry[], detail: string, nowMs: number): boolean {
  const last = activity[0];
  return !!last && last.kind === "connected" && last.detail === detail && nowMs - last.at < CONNECTED_LOG_QUIET_MS;
}

/**
 * The computers to show when the relay cannot be asked: the ones pinned on this phone, never shown as online. A list
 * the relay gave before keeps its entries, also marked offline (the relay being unreachable says nothing good about them).
 */
export function offlineComputers(previous: readonly RelayDevice[], pinned: readonly PinnedComputer[]): RelayDevice[] {
  const out = previous.map((d) => ({ ...d, online: false }));
  for (const c of pinned) {
    if (!out.some((d) => d.id === c.id)) {
      out.push({ id: c.id, name: c.name, kind: "desktop", ed25519_pub: c.ed25519Pub, x25519_pub: c.x25519Pub, created_at: Math.floor(c.pairedAt / 1000), last_seen: c.lastConnectedAt ? Math.floor(c.lastConnectedAt / 1000) : null, revoked_at: null, online: false });
    }
  }
  return out;
}

export type AppState = {
  ready: boolean;
  session: StoredSession | null;
  identity: PhoneIdentity | null;
  computers: PinnedComputer[];
  devices: RelayDevice[];
  gateway: GatewayStatus;
  gatewayDetail: { kind?: CloseKind; delayMs?: number };
  hello: HelloInfo | null;
  activeComputer: string | null;
  /** a pairing link arrived (QR); held in memory only */
  pendingLink: ParsedLink | null;
  customRelayConfirmed: boolean;
  scopeNote: string | null;
  /** enrolment failed (for example LIMIT_REACHED): the relay error code */
  identityError: string | null;
  /** the last sign-out could not reach the relay: the sign-in page says so once */
  signedOutOffline: boolean;
};

export type Route =
  | { name: "login" }
  | { name: "terms" }
  | { name: "computers" }
  | { name: "pair" }
  | { name: "chat"; c: string }
  | { name: "approvals"; c: string; focus?: string }
  | { name: "activity" }
  | { name: "settings" };

export function parseRoute(hash: string): Route {
  const h = hash.replace(/^#/, "");
  const [path, query = ""] = h.split("?");
  const q = new URLSearchParams(query);
  const seg = (path ?? "").split("/").filter(Boolean);
  if (seg[0] === "login") return { name: "login" };
  if (seg[0] === "terms") return { name: "terms" };
  if (seg[0] === "pair") return { name: "pair" };
  if (seg[0] === "activity") return { name: "activity" };
  if (seg[0] === "settings") return { name: "settings" };
  if (seg[0] === "c" && seg[1] && /^[0-9a-f]{32}$/.test(seg[1])) return seg[2] === "approvals" ? { name: "approvals", c: seg[1] } : { name: "chat", c: seg[1] };
  // deep link from a push: #/approval/<id>?c=<desktop id>  (docs/REMOTE_ACCESS.md section 5)
  if (seg[0] === "approval" && seg[1]) {
    const c = q.get("c") ?? "";
    if (/^[0-9a-f]{32}$/.test(c)) return { name: "approvals", c, focus: seg[1] };
  }
  return { name: "computers" };
}

export function routeHash(r: Route): string {
  switch (r.name) {
    case "chat":
      return `#/c/${r.c}`;
    case "approvals":
      return `#/c/${r.c}/approvals`;
    case "computers":
      return "#/";
    default:
      return `#/${r.name}`;
  }
}

export class App extends EventTarget {
  state: AppState = {
    ready: false,
    session: null,
    identity: null,
    computers: [],
    devices: [],
    gateway: "idle",
    gatewayDetail: {},
    hello: null,
    activeComputer: null,
    pendingLink: null,
    customRelayConfirmed: false,
    scopeNote: null,
    identityError: null,
    signedOutOffline: false,
  };
  origin: string;
  keys: KeyStore;
  client: RelayClient;
  proto: ProtoModule | null = null;
  gateway: GatewaySession | null = null;
  readonly activity: ActivityEntry[] = [];
  /** Unsent composer text per computer, kept in memory while the app runs (a trip to Approvals and back keeps it). */
  readonly drafts = new Map<string, string>();
  private gatewayListeners = new Set<(event: string, payload: unknown) => void>();
  private readyListeners = new Set<(h: HelloInfo, reconnect: boolean) => void>();
  private pairAbort: AbortController | null = null;

  constructor(
    readonly cfg: RemoteConfig,
    kv: KV = typeof indexedDB !== "undefined" ? new IndexedDbKV() : new MemoryKV(),
    origin = cfg.relayUrl,
  ) {
    super();
    this.keys = new KeyStore(kv);
    this.origin = new URL(origin).origin;
    this.client = this.makeClient(this.origin);
  }

  private makeClient(origin: string): RelayClient {
    return new RelayClient({
      baseUrl: origin,
      store: this.keys.sessionStore(origin),
      onSignedOut: () => {
        this.stopGateway();
        this.set({ session: null, identity: null, devices: [] });
      },
    });
  }

  set(patch: Partial<AppState>): void {
    Object.assign(this.state, patch);
    this.dispatchEvent(new Event("change"));
  }

  onChange(fn: () => void): () => void {
    this.addEventListener("change", fn);
    return () => this.removeEventListener("change", fn);
  }

  /** Switch to another relay (self-hosters, or a QR that names one). Tokens of the old relay are not sent there. */
  useRelay(origin: string): void {
    const o = new URL(origin).origin;
    if (o === this.origin) return;
    this.stopGateway();
    this.origin = o;
    this.client = this.makeClient(o);
    // The activity log is kept per relay: do not carry the old relay's entries over (and later save them under the new one).
    this.activity.length = 0;
    void this.keys.getSetting<ActivityEntry[]>(`activity:${o}`).then((saved) => {
      if (saved && this.origin === o && !this.activity.length) this.activity.push(...saved);
    });
    this.set({ session: null, identity: null, computers: [], devices: [] });
  }

  async log(kind: string, detail?: string): Promise<void> {
    if (kind === "connected" && isRepeatConnect(this.activity, detail ?? "", Date.now())) return;
    this.activity.unshift({ at: Date.now(), kind, ...(detail ? { detail } : {}) });
    this.activity.length = Math.min(this.activity.length, 50);
    await this.keys.setSetting(`activity:${this.origin}`, this.activity).catch(() => {});
  }

  async boot(): Promise<void> {
    this.proto = await loadProto();
    const frag = takeFragmentFromLocation();
    if (frag) {
      try {
        const link = parsePairingLink(this.proto, frag);
        this.set({ pendingLink: link });
        if (link.relayOrigin !== this.origin) {
          // The QR names another relay: do not send our tokens there unless the user confirms (see pairing page).
          this.set({ customRelayConfirmed: false });
        }
      } catch {
        this.set({ pendingLink: null });
      }
    }
    const saved = await this.keys.getSetting<ActivityEntry[]>(`activity:${this.origin}`);
    if (saved) this.activity.push(...saved);
    await this.refreshSession();
    this.set({ ready: true });
  }

  async refreshSession(): Promise<void> {
    const session = await this.client.currentSession();
    this.set({ session });
    if (session && !session.termsRequired) {
      // Only what this phone already has: enrolling happens when pairing starts (an unpaired phone takes no slot).
      const identity = await loadPhoneIdentity({ proto: this.proto ?? (await loadProto()), store: this.keys, origin: this.origin, accountId: session.accountId }).catch(() => null);
      this.set({ identity, identityError: null });
    }
    this.set({ computers: await this.keys.listComputers(this.origin) });
  }

  /** The name this phone shows on the computer. Before pairing it is kept here and used when the phone enrols. */
  async renameThisPhone(raw: string): Promise<string> {
    const name = raw.trim();
    // The shared name rule (S2-18): besides 1 to 64 characters, no control, direction-changing or invisible characters.
    const problem = nameProblem(name, 64);
    if (problem === "invalid") throw new RelayError(400, "BAD_NAME_CHARS", "hidden or direction-changing character");
    if (problem) throw new RelayError(400, "BAD_NAME", "1 to 64 characters");
    const id = this.state.identity;
    if (id) {
      await this.client.renameDevice(id.deviceId, name);
      await this.keys.setDevice(this.origin, { deviceId: id.deviceId, accountId: id.accountId, name });
      this.set({ identity: { ...id, name } });
    }
    await this.keys.setSetting(`phoneName:${this.origin}`, name);
    return name;
  }

  async ensureIdentity(): Promise<PhoneIdentity> {
    if (this.state.identity) return this.state.identity;
    const session = this.state.session ?? (await this.client.currentSession());
    if (!session) throw new RelayError(401, "UNAUTHORIZED", "not signed in");
    const identity = await enrollPhone({ proto: this.proto ?? (await loadProto()), store: this.keys, client: this.client, origin: this.origin, accountId: session.accountId });
    this.set({ identity });
    return identity;
  }

  async onSignedIn(): Promise<void> {
    this.set({ signedOutOffline: false });
    await this.log("sign_in");
    await this.refreshSession();
  }

  /**
   * Signs out on this phone. Resolves to false when the relay could not be told (offline): this phone is signed out
   * anyway, but the relay session stays valid until it expires, so the page can say so.
   */
  async signOut(): Promise<boolean> {
    this.stopGateway();
    this.drafts.clear();
    const told = await this.client.logout();
    await this.log("sign_out");
    this.set({ session: null, identity: null, devices: [], signedOutOffline: !told });
    return told;
  }

  async forgetEverything(): Promise<void> {
    this.stopGateway();
    this.activity.length = 0;
    this.drafts.clear();
    await this.keys.wipeRelay(this.origin);
    this.set({ session: null, identity: null, computers: [], devices: [] });
  }

  async refreshDevices(): Promise<RelayDevice[]> {
    let devices: RelayDevice[];
    // Taken before the request: pairing may enrol a new key meanwhile, and that one is not in this list yet.
    const me = this.state.identity?.deviceId ?? null;
    try {
      devices = await this.client.listDevices();
    } catch (e) {
      // The relay is unreachable (or broken): the pinned computers stay listed, none of them online. A refused session
      // is different: the session is gone and the sign-in page takes over.
      if (!(e instanceof RelayError) || e.status === 0 || e.status >= 500) {
        this.set({ devices: offlineComputers(this.state.devices, this.state.computers) });
      }
      throw e;
    }
    this.set({ devices });
    // The relay lists only devices that are not revoked. This phone missing from the list means its key was revoked
    // (removed on a computer or in account settings): no computer can be reached with it any more.
    if (me && this.state.identity?.deviceId === me && !devices.some((d) => d.id === me)) {
      if (await this.keys.markAllComputersRemoved(this.origin, Date.now())) {
        void this.log("removed");
        this.set({ computers: await this.keys.listComputers(this.origin) });
      }
    }
    return devices;
  }

  // ---- pairing
  /** Leaves the pairing screen: stops a running pairing and drops a pending link, otherwise the route guard sends the user back to it. */
  cancelPairing(): void {
    this.abortPairing();
    if (this.state.pendingLink) this.set({ pendingLink: null });
  }

  /** Stops a running pairing but keeps a pending link (the pairing page went away, for example after a sign-out). */
  abortPairing(): void {
    this.pairAbort?.abort();
    this.pairAbort = null;
  }

  async pair(input: { kind: "link"; link: ParsedLink } | { kind: "code"; code: string }, onProgress: (p: PairProgress) => void): Promise<PinnedComputer> {
    try {
      return await this.pairInner(input, onProgress);
    } catch (e) {
      // A failed link is spent (declined, cancelled, used or expired). Keeping it would make the route guard send every
      // other page back to the pairing page, so the browser's Back button could not leave it. The page keeps its own copy
      // for "Try again".
      if (input.kind === "link" && this.state.pendingLink === input.link) this.set({ pendingLink: null });
      throw e;
    }
  }

  private async pairInner(input: { kind: "link"; link: ParsedLink } | { kind: "code"; code: string }, onProgress: (p: PairProgress) => void): Promise<PinnedComputer> {
    // Enrol (or confirm the enrolment) now: idempotent for this key, and it restarts the relay's "waiting to pair"
    // timer. A phone the relay dropped because it never paired gets a new device id here.
    // The abort handle exists before the first await, so a cancel during enrolment also stops the pairing.
    this.pairAbort?.abort();
    const abort = new AbortController();
    this.pairAbort = abort;
    this.set({ identity: null });
    const identity = await this.ensureIdentity();
    if (abort.signal.aborted) throw new PairError("PAIR_ABORTED", "local");
    const c = await pairPhone({ proto: this.proto!, client: this.client, identity, origin: this.origin, input, onProgress, signal: abort.signal });
    if (this.pairAbort === abort) this.pairAbort = null;
    await this.keys.pinComputer(this.origin, c);
    await this.log("paired", c.name);
    this.set({ computers: await this.keys.listComputers(this.origin), pendingLink: null });
    return c;
  }

  async forgetComputer(id: string): Promise<void> {
    if (this.state.activeComputer === id) this.stopGateway();
    await this.keys.forgetComputer(this.origin, id);
    this.set({ computers: await this.keys.listComputers(this.origin) });
  }

  /**
   * The computer closed the session as "revoked": it removed this phone. Computers then shows it as removed, with
   * "Pair again" instead of Online and Chat, until the phone pairs with it again or a connection to it works.
   */
  async noteComputerRemoved(id: string): Promise<void> {
    if (!(await this.keys.markComputerRemoved(this.origin, id, Date.now()))) return;
    this.set({ computers: await this.keys.listComputers(this.origin) });
  }

  // ---- live gateway session to one computer
  onGatewayEvent(fn: (event: string, payload: unknown) => void): () => void {
    this.gatewayListeners.add(fn);
    return () => this.gatewayListeners.delete(fn);
  }
  /** Called after every hello-ok. `reconnect` is true when this is not the first connection of this session object. */
  onGatewayReady(fn: (h: HelloInfo, reconnect: boolean) => void): () => void {
    this.readyListeners.add(fn);
    if (this.state.hello) fn(this.state.hello, false);
    return () => this.readyListeners.delete(fn);
  }

  async openComputer(id: string): Promise<GatewaySession> {
    // A session that ended fatally (terms, a refused connect) is not reused: opening the computer again starts a fresh one.
    if (this.gateway && this.state.activeComputer === id && this.gateway.status !== "fatal") return this.gateway;
    this.stopGateway();
    const comp = this.state.computers.find((c) => c.id === id);
    if (!comp) throw new RelayError(404, "NOT_PAIRED", "this computer is not paired on this phone");
    const identity = await this.ensureIdentity();
    const proto = this.proto ?? (await loadProto());
    // Two pages may open the same computer while the awaits above ran: keep one session, never leak a second one.
    if (this.gateway && this.state.activeComputer === id && this.gateway.status !== "fatal") return this.gateway;
    this.stopGateway();
    const g = new GatewaySession({
      makeSocket: () =>
        new RemoteSocket({
          proto,
          target: {
            relayWsUrl: relayWsUrl(this.origin, "phone"),
            deviceId: identity.deviceId,
            ed25519Seed: identity.keys.ed25519Seed,
            x25519Private: identity.keys.x25519Private,
            desktopId: comp.id,
            desktopX25519Pub: fromB64u(comp.x25519Pub),
          },
        }),
      onStatus: (status, detail) => {
        this.set({ gateway: status, gatewayDetail: detail });
        if (status === "fatal") {
          void this.log("connection_refused", detail.kind);
          if (detail.kind === "revoked" && this.gateway === g) void this.noteComputerRemoved(id);
        }
      },
      onEvent: (e, p) => this.gatewayListeners.forEach((fn) => fn(e, p)),
      onReady: (h, reconnect) => {
        this.set({ hello: h });
        void this.keys.touchComputer(this.origin, id, Date.now()).then(async () => {
          if (this.state.computers.some((c) => c.id === id && c.removedAt)) this.set({ computers: await this.keys.listComputers(this.origin) });
        });
        if (!reconnect) void this.log("connected", comp.name);
        this.readyListeners.forEach((fn) => fn(h, reconnect));
      },
    });
    this.gateway = g;
    this.set({ activeComputer: id, gateway: "connecting", hello: null });
    g.start();
    return g;
  }

  stopGateway(): void {
    this.gateway?.stop();
    this.gateway = null;
    this.set({ activeComputer: null, gateway: "idle", hello: null });
  }

  /** Restart after a fatal state the user fixed (re-paired, signed in again). */
  restartGateway(): void {
    const id = this.state.activeComputer;
    this.stopGateway();
    if (id) void this.openComputer(id);
  }

  computerName(id: string): string {
    return this.state.computers.find((c) => c.id === id)?.name ?? this.state.devices.find((d) => d.id === id)?.name ?? id.slice(0, 6);
  }

  pinnedKeyHex(): string | null {
    const i = this.state.identity;
    return i ? b64u(i.x25519Pub).slice(0, 8) : null;
  }
}
