/* tslint:disable */
/* eslint-disable */

export class DeviceSigningKey {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    static fromSeed(seed: Uint8Array | number[]): DeviceSigningKey;
    static generate(): DeviceSigningKey;
    publicKey(): Uint8Array;
    /**
     * Secret.
     */
    seed(): Uint8Array;
    /**
     * `role`: "desktop" | "phone".
     */
    signHello(role: string, nonce: Uint8Array | number[]): Uint8Array;
}

export class Frame {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    readonly payload: Uint8Array;
    readonly sid: Uint8Array;
    readonly type: number;
}

export class Handshake {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    /**
     * 6-digit string (zero padded), available when the handshake is finished.
     */
    comparisonNumber(): string;
    handshakeHash(): Uint8Array | undefined;
    /**
     * `pattern`: "XXpsk3" | "IK" | "XX". `remote` = pinned desktop key (required for IK, strongly
     * recommended for XXpsk3: it is checked after message 2). `psk` required for XXpsk3 only.
     */
    static initiator(pattern: string, local: Keypair, remote?: Uint8Array | number[] | null, psk?: Uint8Array | number[] | null): Handshake;
    /**
     * Consumes the handshake.
     */
    intoSession(): Session;
    isFinished(): boolean;
    isMyTurn(): boolean;
    readMessage(msg: Uint8Array | number[]): Uint8Array;
    remoteStatic(): Uint8Array | undefined;
    static responder(pattern: string, local: Keypair, psk?: Uint8Array | number[] | null): Handshake;
    writeMessage(payload: Uint8Array | number[]): Uint8Array;
}

export class Keypair {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    static fromPrivate(_private: Uint8Array | number[]): Keypair;
    static generate(): Keypair;
    /**
     * Secret: store it protected, never log it.
     */
    privateKey(): Uint8Array;
    publicKey(): Uint8Array;
}

export class PairingOffer {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    /**
     * Strict parse of `location.hash` (leading `#` optional).
     */
    static parseFragment(fragment: string): PairingOffer;
    /**
     * Strict parse of the full QR URL (`location.href`).
     */
    static parseUrl(url: string): PairingOffer;
    pskHash(): Uint8Array;
    readonly appHost: string;
    readonly desktopStaticPub: Uint8Array;
    readonly pairId: Uint8Array;
    /**
     * Secret.
     */
    readonly psk: Uint8Array;
    readonly relay: string;
}

export class Reassembler {
    free(): void;
    [Symbol.dispose](): void;
    constructor(limit?: number | null);
    /**
     * Returns the message when complete, `undefined` otherwise. Throws on any violation.
     */
    push(record: Uint8Array | number[]): Uint8Array | undefined;
}

export class Session {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    handshakeHash(): Uint8Array;
    isDead(): boolean;
    kill(): void;
    /**
     * Decrypt one DATA payload; returns the whole message when complete, else `undefined`.
     */
    open(ciphertext: Uint8Array | number[]): Uint8Array | undefined;
    remoteStatic(): Uint8Array | undefined;
    /**
     * Chunk + encrypt: `Array<Uint8Array>`, each the payload of one DATA frame, in order.
     */
    seal(message: Uint8Array | number[]): Array<any>;
}

/**
 * Returns an `Array<Uint8Array>` of tunnel records.
 */
export function chunkMessage(msg: Uint8Array | number[]): Array<any>;

export function comparisonNumber(handshake_hash: Uint8Array | number[]): string;

export function constants(): string;

export function decodeFrame(bytes: Uint8Array | number[]): Frame;

export function encodeClose(sid: Uint8Array | number[], reason: number): Uint8Array;

/**
 * `type`: wire byte (0x01 ...); `sid`: 16 bytes.
 */
export function encodeFrame(frame_type: number, sid: Uint8Array | number[], payload: Uint8Array | number[]): Uint8Array;

export function normalizeShortCode(input: string): string | undefined;

export function randomSid(): Uint8Array;

export function verifyHello(_public: Uint8Array | number[], role: string, nonce: Uint8Array | number[], signature: Uint8Array | number[]): void;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_devicesigningkey_free: (a: number, b: number) => void;
    readonly __wbg_frame_free: (a: number, b: number) => void;
    readonly __wbg_handshake_free: (a: number, b: number) => void;
    readonly __wbg_keypair_free: (a: number, b: number) => void;
    readonly __wbg_pairingoffer_free: (a: number, b: number) => void;
    readonly __wbg_reassembler_free: (a: number, b: number) => void;
    readonly __wbg_session_free: (a: number, b: number) => void;
    readonly chunkMessage: (a: number, b: number) => any;
    readonly comparisonNumber: (a: number, b: number) => [number, number, number, number];
    readonly constants: () => [number, number];
    readonly decodeFrame: (a: number, b: number) => [number, number, number];
    readonly devicesigningkey_fromSeed: (a: number, b: number) => [number, number, number];
    readonly devicesigningkey_generate: () => [number, number, number];
    readonly devicesigningkey_publicKey: (a: number) => [number, number];
    readonly devicesigningkey_seed: (a: number) => [number, number];
    readonly devicesigningkey_signHello: (a: number, b: number, c: number, d: number, e: number) => [number, number, number, number];
    readonly encodeClose: (a: number, b: number, c: number) => [number, number, number, number];
    readonly encodeFrame: (a: number, b: number, c: number, d: number, e: number) => [number, number, number, number];
    readonly frame_payload: (a: number) => [number, number];
    readonly frame_sid: (a: number) => [number, number];
    readonly frame_type: (a: number) => number;
    readonly handshake_comparisonNumber: (a: number) => [number, number, number, number];
    readonly handshake_handshakeHash: (a: number) => [number, number];
    readonly handshake_initiator: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number, number];
    readonly handshake_intoSession: (a: number) => [number, number, number];
    readonly handshake_isFinished: (a: number) => number;
    readonly handshake_isMyTurn: (a: number) => number;
    readonly handshake_readMessage: (a: number, b: number, c: number) => [number, number, number, number];
    readonly handshake_remoteStatic: (a: number) => [number, number];
    readonly handshake_responder: (a: number, b: number, c: number, d: number, e: number) => [number, number, number];
    readonly handshake_writeMessage: (a: number, b: number, c: number) => [number, number, number, number];
    readonly keypair_fromPrivate: (a: number, b: number) => [number, number, number];
    readonly keypair_generate: () => [number, number, number];
    readonly keypair_privateKey: (a: number) => [number, number];
    readonly keypair_publicKey: (a: number) => [number, number];
    readonly normalizeShortCode: (a: number, b: number) => [number, number];
    readonly pairingoffer_appHost: (a: number) => [number, number];
    readonly pairingoffer_desktopStaticPub: (a: number) => [number, number];
    readonly pairingoffer_pairId: (a: number) => [number, number];
    readonly pairingoffer_parseFragment: (a: number, b: number) => [number, number, number];
    readonly pairingoffer_parseUrl: (a: number, b: number) => [number, number, number];
    readonly pairingoffer_psk: (a: number) => [number, number];
    readonly pairingoffer_pskHash: (a: number) => [number, number];
    readonly pairingoffer_relay: (a: number) => [number, number];
    readonly randomSid: () => [number, number, number, number];
    readonly reassembler_new: (a: number) => number;
    readonly reassembler_push: (a: number, b: number, c: number) => [number, number, number, number];
    readonly session_handshakeHash: (a: number) => [number, number];
    readonly session_isDead: (a: number) => number;
    readonly session_kill: (a: number) => void;
    readonly session_open: (a: number, b: number, c: number) => [number, number, number, number];
    readonly session_remoteStatic: (a: number) => [number, number];
    readonly session_seal: (a: number, b: number, c: number) => [number, number, number];
    readonly verifyHello: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number) => [number, number];
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __externref_table_dealloc: (a: number) => void;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
