//! wasm-bindgen API for the PWA (feature `wasm`, target `wasm32-unknown-unknown`).
//!
//! Thin wrappers over the native API; errors are thrown as JS `Error`s whose message starts with the
//! stable code (`NOISE_DECRYPT: ...`). Secrets (private keys, psk) are only ever exposed through the
//! explicit `privateKey()` / `psk` getters the app needs for storage; the caller owns them.

use wasm_bindgen::prelude::*;

use crate::auth::{self, AuthRole, DeviceSigningKey};
use crate::constants;
use crate::error::ProtoError;
use crate::frame::{CloseReason, Frame, FrameType, Sid};
use crate::noise::{Handshake, Pattern, Session, StaticKeypair};
use crate::pairing::{self, PairingOffer};
use crate::tunnel::{chunk_message, Reassembler};

fn js_err(e: ProtoError) -> JsError {
    JsError::new(&format!("{}: {}", e.code(), e))
}

fn arr32(b: &[u8]) -> Result<[u8; 32], JsError> {
    <[u8; 32]>::try_from(b).map_err(|_| js_err(ProtoError::BadKey))
}

fn to_js_array(items: Vec<Vec<u8>>) -> js_sys::Array {
    let a = js_sys::Array::new();
    for v in items {
        a.push(&js_sys::Uint8Array::from(&v[..]));
    }
    a
}

// ---- constants ----
#[wasm_bindgen(js_name = constants)]
pub fn constants_json() -> String {
    format!(
        "{{\"maxFrame\":{},\"headerLen\":{},\"tunnelChunk\":{},\"remoteMaxMessage\":{},\"pingIntervalMs\":{},\"pongDeadlineMs\":{},\"idleTimeoutMs\":{}}}",
        constants::MAX_FRAME,
        constants::HEADER_LEN,
        constants::TUNNEL_CHUNK,
        constants::REMOTE_MAX_MESSAGE,
        constants::PING_INTERVAL.as_millis(),
        constants::PONG_DEADLINE.as_millis(),
        constants::IDLE_TIMEOUT.as_millis()
    )
}

// ---- frames ----
#[wasm_bindgen(js_name = Frame)]
pub struct WasmFrame {
    inner: Frame,
}

#[wasm_bindgen(js_class = Frame)]
impl WasmFrame {
    #[wasm_bindgen(getter, js_name = type)]
    pub fn frame_type(&self) -> u8 {
        self.inner.ty.as_u8()
    }
    #[wasm_bindgen(getter)]
    pub fn sid(&self) -> Vec<u8> {
        self.inner.sid.0.to_vec()
    }
    #[wasm_bindgen(getter)]
    pub fn payload(&self) -> Vec<u8> {
        self.inner.payload.clone()
    }
}

/// `type`: wire byte (0x01 ...); `sid`: 16 bytes.
#[wasm_bindgen(js_name = encodeFrame)]
pub fn encode_frame(frame_type: u8, sid: &[u8], payload: &[u8]) -> Result<Vec<u8>, JsError> {
    let ty = FrameType::from_u8(frame_type).map_err(js_err)?;
    let sid = Sid(<[u8; 16]>::try_from(sid).map_err(|_| js_err(ProtoError::FrameBadPayload))?);
    Frame::new(ty, sid, payload.to_vec()).encode().map_err(js_err)
}

#[wasm_bindgen(js_name = decodeFrame)]
pub fn decode_frame(bytes: &[u8]) -> Result<WasmFrame, JsError> {
    Ok(WasmFrame { inner: Frame::decode(bytes).map_err(js_err)? })
}

#[wasm_bindgen(js_name = encodeClose)]
pub fn encode_close(sid: &[u8], reason: u8) -> Result<Vec<u8>, JsError> {
    let sid = Sid(<[u8; 16]>::try_from(sid).map_err(|_| js_err(ProtoError::FrameBadPayload))?);
    Frame::close(sid, CloseReason::from_u8(reason).map_err(js_err)?).encode().map_err(js_err)
}

#[wasm_bindgen(js_name = randomSid)]
pub fn random_sid() -> Result<Vec<u8>, JsError> {
    Ok(Sid::random().map_err(js_err)?.0.to_vec())
}

// ---- tunnel ----
/// Returns an `Array<Uint8Array>` of tunnel records.
#[wasm_bindgen(js_name = chunkMessage)]
pub fn chunk_message_js(msg: &[u8]) -> js_sys::Array {
    to_js_array(chunk_message(msg))
}

#[wasm_bindgen(js_name = Reassembler)]
pub struct WasmReassembler(Reassembler);

#[wasm_bindgen(js_class = Reassembler)]
impl WasmReassembler {
    #[wasm_bindgen(constructor)]
    pub fn new(limit: Option<usize>) -> WasmReassembler {
        WasmReassembler(Reassembler::new(limit.unwrap_or(constants::REMOTE_MAX_MESSAGE)))
    }
    /// Returns the message when complete, `undefined` otherwise. Throws on any violation.
    pub fn push(&mut self, record: &[u8]) -> Result<Option<Vec<u8>>, JsError> {
        self.0.push(record).map_err(js_err)
    }
}

// ---- keys ----
#[wasm_bindgen(js_name = Keypair)]
pub struct WasmKeypair(StaticKeypair);

#[wasm_bindgen(js_class = Keypair)]
impl WasmKeypair {
    pub fn generate() -> Result<WasmKeypair, JsError> {
        Ok(Self(StaticKeypair::generate().map_err(js_err)?))
    }
    #[wasm_bindgen(js_name = fromPrivate)]
    pub fn from_private(private: &[u8]) -> Result<WasmKeypair, JsError> {
        Ok(Self(StaticKeypair::from_private(&arr32(private)?).map_err(js_err)?))
    }
    #[wasm_bindgen(js_name = publicKey)]
    pub fn public_key(&self) -> Vec<u8> {
        self.0.public_bytes().to_vec()
    }
    /// Secret: store it protected, never log it.
    #[wasm_bindgen(js_name = privateKey)]
    pub fn private_key(&self) -> Vec<u8> {
        self.0.private_bytes().to_vec()
    }
}

// ---- handshake / session ----
#[wasm_bindgen(js_name = Handshake)]
pub struct WasmHandshake(Handshake);

fn pattern_of(name: &str) -> Result<Pattern, JsError> {
    match name {
        "XXpsk3" => Ok(Pattern::XXpsk3),
        "IK" => Ok(Pattern::IK),
        "XX" => Ok(Pattern::XX),
        _ => Err(js_err(ProtoError::BadKey)),
    }
}

#[wasm_bindgen(js_class = Handshake)]
impl WasmHandshake {
    /// `pattern`: "XXpsk3" | "IK" | "XX". `remote` = pinned desktop key (required for IK, strongly
    /// recommended for XXpsk3: it is checked after message 2). `psk` required for XXpsk3 only.
    pub fn initiator(pattern: &str, local: &WasmKeypair, remote: Option<Vec<u8>>, psk: Option<Vec<u8>>) -> Result<WasmHandshake, JsError> {
        let remote = remote.map(|r| arr32(&r)).transpose()?;
        let psk = psk.map(|p| arr32(&p)).transpose()?;
        Ok(Self(Handshake::initiator(pattern_of(pattern)?, &local.0, remote.as_ref(), psk.as_ref()).map_err(js_err)?))
    }
    pub fn responder(pattern: &str, local: &WasmKeypair, psk: Option<Vec<u8>>) -> Result<WasmHandshake, JsError> {
        let psk = psk.map(|p| arr32(&p)).transpose()?;
        Ok(Self(Handshake::responder(pattern_of(pattern)?, &local.0, psk.as_ref()).map_err(js_err)?))
    }
    #[wasm_bindgen(js_name = writeMessage)]
    pub fn write_message(&mut self, payload: &[u8]) -> Result<Vec<u8>, JsError> {
        self.0.write_message(payload).map_err(js_err)
    }
    #[wasm_bindgen(js_name = readMessage)]
    pub fn read_message(&mut self, msg: &[u8]) -> Result<Vec<u8>, JsError> {
        self.0.read_message(msg).map_err(js_err)
    }
    #[wasm_bindgen(js_name = isMyTurn)]
    pub fn is_my_turn(&self) -> bool {
        self.0.is_my_turn()
    }
    #[wasm_bindgen(js_name = isFinished)]
    pub fn is_finished(&self) -> bool {
        self.0.is_finished()
    }
    #[wasm_bindgen(js_name = remoteStatic)]
    pub fn remote_static(&self) -> Option<Vec<u8>> {
        self.0.remote_static().map(|k| k.to_vec())
    }
    #[wasm_bindgen(js_name = handshakeHash)]
    pub fn handshake_hash(&self) -> Option<Vec<u8>> {
        self.0.handshake_hash().map(|h| h.to_vec())
    }
    /// 6-digit string (zero padded), available when the handshake is finished.
    #[wasm_bindgen(js_name = comparisonNumber)]
    pub fn comparison_number(&self) -> Result<String, JsError> {
        Ok(pairing::format_comparison_number(self.0.comparison_number().map_err(js_err)?))
    }
    /// Consumes the handshake.
    #[wasm_bindgen(js_name = intoSession)]
    pub fn into_session(self) -> Result<WasmSession, JsError> {
        Ok(WasmSession(self.0.into_session().map_err(js_err)?))
    }
}

#[wasm_bindgen(js_name = Session)]
pub struct WasmSession(Session);

#[wasm_bindgen(js_class = Session)]
impl WasmSession {
    /// Chunk + encrypt: `Array<Uint8Array>`, each the payload of one DATA frame, in order.
    pub fn seal(&mut self, message: &[u8]) -> Result<js_sys::Array, JsError> {
        Ok(to_js_array(self.0.seal(message).map_err(js_err)?))
    }
    /// Decrypt one DATA payload; returns the whole message when complete, else `undefined`.
    pub fn open(&mut self, ciphertext: &[u8]) -> Result<Option<Vec<u8>>, JsError> {
        self.0.open(ciphertext).map_err(js_err)
    }
    #[wasm_bindgen(js_name = isDead)]
    pub fn is_dead(&self) -> bool {
        self.0.is_dead()
    }
    #[wasm_bindgen(js_name = handshakeHash)]
    pub fn handshake_hash(&self) -> Vec<u8> {
        self.0.handshake_hash().to_vec()
    }
    #[wasm_bindgen(js_name = remoteStatic)]
    pub fn remote_static(&self) -> Option<Vec<u8>> {
        self.0.remote_static().map(|k| k.to_vec())
    }
    pub fn kill(&mut self) {
        self.0.kill();
    }
}

// ---- pairing ----
#[wasm_bindgen(js_name = PairingOffer)]
pub struct WasmPairingOffer {
    app_host: String,
    inner: PairingOffer,
}

#[wasm_bindgen(js_class = PairingOffer)]
impl WasmPairingOffer {
    /// Strict parse of the full QR URL (`location.href`).
    #[wasm_bindgen(js_name = parseUrl)]
    pub fn parse_url(url: &str) -> Result<WasmPairingOffer, JsError> {
        let (app_host, inner) = PairingOffer::parse_url(url).map_err(js_err)?;
        Ok(Self { app_host, inner })
    }
    /// Strict parse of `location.hash` (leading `#` optional).
    #[wasm_bindgen(js_name = parseFragment)]
    pub fn parse_fragment(fragment: &str) -> Result<WasmPairingOffer, JsError> {
        Ok(Self { app_host: String::new(), inner: PairingOffer::parse_fragment(fragment).map_err(js_err)? })
    }
    #[wasm_bindgen(getter, js_name = appHost)]
    pub fn app_host(&self) -> String {
        self.app_host.clone()
    }
    #[wasm_bindgen(getter)]
    pub fn relay(&self) -> String {
        self.inner.relay.clone()
    }
    #[wasm_bindgen(getter, js_name = pairId)]
    pub fn pair_id(&self) -> Vec<u8> {
        self.inner.pair_id.to_vec()
    }
    #[wasm_bindgen(getter, js_name = desktopStaticPub)]
    pub fn desktop_static_pub(&self) -> Vec<u8> {
        self.inner.desktop_static_pub.to_vec()
    }
    /// Secret.
    #[wasm_bindgen(getter)]
    pub fn psk(&self) -> Vec<u8> {
        self.inner.psk.to_vec()
    }
    #[wasm_bindgen(js_name = pskHash)]
    pub fn psk_hash(&self) -> Vec<u8> {
        self.inner.psk_hash().to_vec()
    }
}

#[wasm_bindgen(js_name = comparisonNumber)]
pub fn comparison_number(handshake_hash: &[u8]) -> Result<String, JsError> {
    Ok(pairing::format_comparison_number(pairing::comparison_number(&arr32(handshake_hash)?)))
}

#[wasm_bindgen(js_name = normalizeShortCode)]
pub fn normalize_short_code(input: &str) -> Option<String> {
    pairing::normalize_short_code(input)
}

// ---- device auth ----
#[wasm_bindgen(js_name = DeviceSigningKey)]
pub struct WasmSigningKey(DeviceSigningKey);

#[wasm_bindgen(js_class = DeviceSigningKey)]
impl WasmSigningKey {
    pub fn generate() -> Result<WasmSigningKey, JsError> {
        Ok(Self(DeviceSigningKey::generate().map_err(js_err)?))
    }
    #[wasm_bindgen(js_name = fromSeed)]
    pub fn from_seed(seed: &[u8]) -> Result<WasmSigningKey, JsError> {
        Ok(Self(DeviceSigningKey::from_seed(&arr32(seed)?)))
    }
    /// Secret.
    #[wasm_bindgen(js_name = seed)]
    pub fn seed(&self) -> Vec<u8> {
        self.0.seed_bytes().to_vec()
    }
    #[wasm_bindgen(js_name = publicKey)]
    pub fn public_key(&self) -> Vec<u8> {
        self.0.public_bytes().to_vec()
    }
    /// `role`: "desktop" | "phone".
    #[wasm_bindgen(js_name = signHello)]
    pub fn sign_hello(&self, role: &str, nonce: &[u8]) -> Result<Vec<u8>, JsError> {
        let role = AuthRole::parse(role).map_err(js_err)?;
        Ok(self.0.sign_hello(role, nonce).map_err(js_err)?.to_vec())
    }
}

#[wasm_bindgen(js_name = verifyHello)]
pub fn verify_hello(public: &[u8], role: &str, nonce: &[u8], signature: &[u8]) -> Result<(), JsError> {
    let role = AuthRole::parse(role).map_err(js_err)?;
    auth::verify_hello(&arr32(public)?, role, nonce, signature).map_err(js_err)
}

/// Test vectors only (debug builds with feature `test-vectors`): handshake with a fixed ephemeral key.
#[cfg(feature = "test-vectors")]
#[wasm_bindgen(js_name = testVectorHandshake)]
pub fn test_vector_handshake(
    role: &str,
    pattern: &str,
    local: &WasmKeypair,
    remote: Option<Vec<u8>>,
    psk: Option<Vec<u8>>,
    ephemeral_private: &[u8],
) -> Result<WasmHandshake, JsError> {
    use crate::noise::Role;
    let remote = remote.map(|r| arr32(&r)).transpose()?;
    let psk = psk.map(|p| arr32(&p)).transpose()?;
    let role = match role {
        "initiator" => Role::Initiator,
        "responder" => Role::Responder,
        _ => return Err(js_err(ProtoError::BadKey)),
    };
    Ok(WasmHandshake(
        Handshake::with_fixed_ephemeral(role, pattern_of(pattern)?, &local.0, remote.as_ref(), psk.as_ref(), &arr32(ephemeral_private)?)
            .map_err(js_err)?,
    ))
}
