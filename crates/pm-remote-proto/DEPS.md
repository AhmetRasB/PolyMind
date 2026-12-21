# Dependencies and licenses (pm-remote-proto)

Everything is MIT-compatible (MIT, Apache-2.0, BSD-3-Clause, or dual). Checked with `cargo metadata`
on 2026-12-21 for the normal-dependency closure including feature `wasm`.

| Crate | License | Why |
|-------|---------|-----|
| snow 0.10 (no default features) | Apache-2.0 OR MIT | Noise protocol state machines |
| chacha20poly1305, blake2, curve25519-dalek (via snow) | Apache-2.0/MIT, MIT/Apache-2.0, BSD-3-Clause | the three Noise primitives |
| ed25519-dalek 2 | BSD-3-Clause | device signature over the relay HELLO nonce (audited dalek library; `verify_strict`) |
| subtle (via dalek) | BSD-3-Clause | constant-time ops |
| getrandom 0.2 | MIT OR Apache-2.0 | OS randomness; `js` feature on wasm (`crypto.getRandomValues`) |
| zeroize | Apache-2.0 OR MIT | wipe key material on drop |
| blake2 0.10 | MIT OR Apache-2.0 | psk hash and comparison number |
| base64 0.22 | MIT OR Apache-2.0 | strict unpadded base64url |
| serde, thiserror | MIT OR Apache-2.0 | scope JSON, errors |
| wasm-bindgen, js-sys (optional, feature `wasm`) | MIT OR Apache-2.0 | PWA bindings |
| serde_json (dev only) | MIT OR Apache-2.0 | test vectors |

`snow` is used with `default-features = false` and an explicit primitive list (ChaChaPoly, BLAKE2s,
Curve25519). Reason: snow's default RNG backend (`getrandom` 0.3) needs `RUSTFLAGS=--cfg getrandom_backend="wasm_js"`
on wasm. We supply the RNG through a tiny `CryptoResolver` (src/noise.rs) backed by getrandom 0.2, so a plain
`cargo build --target wasm32-unknown-unknown` works with no flags. The `std` feature of snow is also off
(it would pull getrandom 0.3 back in); snow runs with `alloc` only.
