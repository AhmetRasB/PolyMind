//! models.auth* / models.probe: provider + API key management on top of the router's BYOK pools.

use std::sync::Arc;
use std::time::Instant;

use pm_router::{KeySlot, KeySlotError};
use pm_types::*;
use serde_json::{json, Value};

use crate::ctx::UiCtx;
use crate::wire::*;

fn provider_status(st: &ProviderStatus) -> &'static str {
    match st.config.auth {
        AuthMethod::ApiKey => {
            if st.keys.is_empty() {
                "missing"
            } else {
                "ok"
            }
        }
        AuthMethod::None => "static",
        AuthMethod::CliLogin => {
            if st.health == ProviderHealth::NotInstalled {
                "missing"
            } else {
                "static"
            }
        }
    }
}

fn profile_value(k: &KeyInfo) -> Value {
    // The key read from the provider's environment variable comes back on every start: it cannot be signed out here.
    let from_env = k.label == ENV_LABEL;
    let mut v = json!({
        "profileId": k.label,
        "type": "api_key",
        "status": "ok",
        "displayName": format!("{} ({})", k.label, k.masked),
        "source": if from_env { "env" } else { "saved" },
        "logoutSupported": !from_env,
        "enabled": k.enabled,
        "priority": k.priority,
    });
    if let Some(c) = k.cooldown_until {
        v["cooldownUntil"] = json!(c);
    }
    if let Some(e) = &k.last_error {
        v["lastError"] = json!(e);
    }
    v
}

pub(crate) async fn auth_status(ctx: &Arc<UiCtx>) -> RpcResult {
    let providers = ctx.deps.router.list_providers().await;
    let mut out = Vec::new();
    let mut caps = Vec::new();
    for st in &providers {
        let c = &st.config;
        let mut v = json!({
            "provider": c.id,
            "displayName": c.display_name,
            "status": provider_status(st),
            "profiles": st.keys.iter().map(profile_value).collect::<Vec<_>>(),
            "enabled": st.enabled,
            "tier": serde_json::to_value(c.tier).unwrap_or(Value::Null),
            "modelCount": st.model_count,
        });
        if let Some(env) = &c.api_key_env {
            if st.keys.iter().any(|k| k.label == "env") {
                v["apiKey"] = json!({ "source": "env", "envVar": env });
            }
        }
        if let Some(e) = &st.last_error {
            v["lastError"] = json!(e);
        }
        out.push(v);
        caps.push(json!({
            "provider": c.id,
            "apiKeySupported": c.auth == AuthMethod::ApiKey,
            "quickApiKeySetup": c.auth == AuthMethod::ApiKey,
            "featured": c.tier == ProviderTier::Free,
            "signupUrl": c.signup_url,
            "docsUrl": c.docs_url,
            "description": c.description,
            "loginOptions": [],
        }));
    }
    Ok(json!({ "ts": now(), "providers": out, "providerCapabilities": caps }))
}

fn provider_param(p: &Value) -> Result<&str, RpcError> {
    p_str(p, "provider").ok_or_else(|| RpcError::invalid("provider required"))
}

/// The label of the key the router reads from the provider's environment variable.
pub(crate) const ENV_LABEL: &str = "env";

/// Most characters (not bytes) in the label of a saved key.
const KEY_LABEL_MAX: usize = 40;

/// A saved key's label (shared with `polymind.keys.add`), by the shared name rule. The caller trims it first; "env" in
/// any case is reserved. The label is only a lookup name (keychain item, router state, key-value store: all of them
/// take any Unicode text); it is never a file name or a part of a request.
pub(crate) fn valid_label(l: &str) -> bool {
    !l.eq_ignore_ascii_case(ENV_LABEL) && pm_remote_proto::names::valid_name(l, KEY_LABEL_MAX).as_deref() == Some(l)
}

/// How the precomposed Latin letters (Turkish and Vietnamese ones included) are put together: a combining mark, its
/// class (marks of a lower class come first), and pairs of a letter with that mark and the letter without it. From the
/// canonical decompositions of Unicode, U+00C0-U+024F and U+1E00-U+1EFF.
#[rustfmt::skip]
const COMPOSED: &[(char, u8, &str)] = &[
    ('\u{300}', 230, "ÀAÈEÌIÒOÙUàaèeìiòoùuǛÜǜüǸNǹnḔĒḕēṐŌṑōẀWẁwẦÂầâẰĂằăỀÊềêỒÔồôỜƠờơỪƯừưỲYỳy"),
    ('\u{301}', 230, "ÁAÉEÍIÓOÚUÝYáaéeíióoúuýyĆCćcĹLĺlŃNńnŔRŕrŚSśsŹZźzǗÜǘüǴGǵgǺÅǻåǼÆǽæǾØǿøḈÇḉçḖĒḗēḮÏḯïḰKḱkḾMḿmṌÕṍõṒŌṓōṔPṕpṸŨṹũẂWẃwẤÂấâẮĂắăẾÊếêỐÔốôỚƠớơỨƯứư"),
    ('\u{302}', 230, "ÂAÊEÎIÔOÛUâaêeîiôoûuĈCĉcĜGĝgĤHĥhĴJĵjŜSŝsŴWŵwŶYŷyẐZẑzẬẠậạỆẸệẹỘỌộọ"),
    ('\u{303}', 230, "ÃAÑNÕOãañnõoĨIĩiŨUũuṼVṽvẪÂẫâẴĂẵăẼEẽeỄÊễêỖÔỗôỠƠỡơỮƯữưỸYỹy"),
    ('\u{304}', 230, "ĀAāaĒEēeĪIīiŌOōoŪUūuǕÜǖüǞÄǟäǠȦǡȧǢÆǣæǬǪǭǫȪÖȫöȬÕȭõȰȮȱȯȲYȳyḠGḡgḸḶḹḷṜṚṝṛ"),
    ('\u{306}', 230, "ĂAăaĔEĕeĞGğgĬIĭiŎOŏoŬUŭuḜȨḝȩẶẠặạ"),
    ('\u{307}', 230, "ĊCċcĖEėeĠGġgİIŻZżzȦAȧaȮOȯoḂBḃbḊDḋdḞFḟfḢHḣhṀMṁmṄNṅnṖPṗpṘRṙrṠSṡsṤŚṥśṦŠṧšṨṢṩṣṪTṫtẆWẇwẊXẋxẎYẏyẛſ"),
    ('\u{308}', 230, "ÄAËEÏIÖOÜUäaëeïiöoüuÿyŸYḦHḧhṎÕṏõṺŪṻūẄWẅwẌXẍxẗt"),
    ('\u{309}', 230, "ẢAảaẨÂẩâẲĂẳăẺEẻeỂÊểêỈIỉiỎOỏoỔÔổôỞƠởơỦUủuỬƯửưỶYỷy"),
    ('\u{30A}', 230, "ÅAåaŮUůuẘwẙy"),
    ('\u{30B}', 230, "ŐOőoŰUűu"),
    ('\u{30C}', 230, "ČCčcĎDďdĚEěeĽLľlŇNňnŘRřrŠSšsŤTťtŽZžzǍAǎaǏIǐiǑOǒoǓUǔuǙÜǚüǦGǧgǨKǩkǮƷǯʒǰjȞHȟh"),
    ('\u{30F}', 230, "ȀAȁaȄEȅeȈIȉiȌOȍoȐRȑrȔUȕu"),
    ('\u{311}', 230, "ȂAȃaȆEȇeȊIȋiȎOȏoȒRȓrȖUȗu"),
    ('\u{31B}', 216, "ƠOơoƯUưu"),
    ('\u{323}', 220, "ḄBḅbḌDḍdḤHḥhḲKḳkḶLḷlṂMṃmṆNṇnṚRṛrṢSṣsṬTṭtṾVṿvẈWẉwẒZẓzẠAạaẸEẹeỊIịiỌOọoỢƠợơỤUụuỰƯựưỴYỵy"),
    ('\u{324}', 220, "ṲUṳu"),
    ('\u{325}', 220, "ḀAḁa"),
    ('\u{326}', 220, "ȘSșsȚTțt"),
    ('\u{327}', 202, "ÇCçcĢGģgĶKķkĻLļlŅNņnŖRŗrŞSşsŢTţtȨEȩeḐDḑdḨHḩh"),
    ('\u{328}', 202, "ĄAąaĘEęeĮIįiŲUųuǪOǫo"),
    ('\u{32D}', 220, "ḒDḓdḘEḙeḼLḽlṊNṋnṰTṱtṶUṷu"),
    ('\u{32E}', 220, "ḪHḫh"),
    ('\u{330}', 220, "ḚEḛeḬIḭiṴUṵu"),
    ('\u{331}', 220, "ḆBḇbḎDḏdḴKḵkḺLḻlṈNṉnṞRṟrṮTṯtẔZẕzẖh"),
];

/// Takes a precomposed letter apart: the plain letter, then its marks.
fn take_apart(c: char, out: &mut Vec<char>) {
    let found = COMPOSED.iter().find_map(|(mark, _, pairs)| {
        let mut pairs = pairs.chars();
        while let (Some(whole), Some(base)) = (pairs.next(), pairs.next()) {
            if whole == c {
                return Some((base, *mark));
            }
        }
        None
    });
    match found {
        Some((base, mark)) => {
            take_apart(base, out);
            out.push(mark);
        }
        None => out.push(c),
    }
}

/// The form two key labels are compared in: "ş" typed as one character or as "s" and a cedilla is the same letter. Only
/// for comparing, never saved. Covers the letters of [`COMPOSED`]; other scripts compare as they were typed. Spaces of
/// any kind and number are one space.
fn label_form(label: &str) -> Vec<char> {
    let class = |c: &char| COMPOSED.iter().find(|(mark, ..)| mark == c).map(|(_, class, _)| *class);
    let mut out = Vec::new();
    label.split_whitespace().collect::<Vec<_>>().join(" ").chars().for_each(|c| take_apart(c, &mut out));
    for marks in out.chunk_by_mut(|a, b| class(a).is_some() && class(b).is_some()) {
        marks.sort_by_key(|c| class(c));
    }
    // "i" with a dot above looks like "i": many programs write a lower-cased "İ" that way
    let mut i = 1;
    while i < out.len() {
        if out[i] == '\u{307}' && matches!(out[i - 1], 'i' | 'j') && out.get(i + 1).is_none_or(|c| class(c).is_none()) {
            out.remove(i);
        } else {
            i += 1;
        }
    }
    out
}

/// The label of the saved key that `label` names: the same text, or else one that looks the same (see [`label_form`]).
pub(crate) fn saved_label<'a>(keys: &'a [KeyInfo], label: &str) -> Option<&'a str> {
    let labels = || keys.iter().map(|k| k.label.as_str());
    labels().find(|l| *l == label).or_else(|| {
        let form = label_form(label);
        labels().find(|l| label_form(l) == form)
    })
}

/// The labels in `order` as they are saved. One that names no saved key stays as it is, for [`check_order`] to refuse.
pub(crate) fn saved_order(order: Vec<String>, keys: &[KeyInfo]) -> Vec<String> {
    order.into_iter().map(|l| saved_label(keys, &l).map(str::to_string).unwrap_or(l)).collect()
}

/// Held from "is there a key that looks like this one?" to the save, so two windows cannot both add one name in two
/// spellings (the router itself only knows labels that are equal).
fn key_labels_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(Default::default)
}

fn label_error(ctx: &UiCtx) -> RpcError {
    let msg = if crate::translate::prefers_turkish(ctx) {
        format!("Anahtarın adı en çok {KEY_LABEL_MAX} karakter olabilir, görünmeyen karakter içeremez ve \"env\" olamaz.")
    } else {
        format!("The name of a key can have at most {KEY_LABEL_MAX} characters, no invisible characters, and cannot be \"env\".")
    };
    RpcError::invalid(msg).with_detail_code("key_label_invalid")
}

/// An API key as pasted: one token, no spaces, line breaks, control or invisible characters.
#[cfg(test)]
fn valid_key(k: &str) -> bool {
    key_problem(k).is_none()
}

/// Characters that cannot be seen but end up in a pasted key (the shared rule: zero-width spaces and joiners, fillers,
/// text-direction marks...). Control characters and line breaks have their own code.
fn invisible_char(c: char) -> bool {
    !c.is_control() && pm_remote_proto::names::is_hidden_char(c)
}

/// Why a pasted key is refused, as a stable code: `key_empty`, `key_too_long`, `key_has_spaces` (spaces, line breaks,
/// control characters), `key_invisible_chars` or `key_not_ascii` (a letter or emoji no request header can carry).
pub(crate) fn key_problem(k: &str) -> Option<&'static str> {
    if k.is_empty() {
        Some("key_empty")
    } else if k.len() > 4096 {
        Some("key_too_long")
    } else if k.chars().any(invisible_char) {
        Some("key_invisible_chars")
    } else if k.chars().any(|c| c.is_whitespace() || c.is_control()) {
        Some("key_has_spaces")
    } else if !k.is_ascii() {
        Some("key_not_ascii")
    } else {
        None
    }
}

/// The error for a refused key, with its code in `details.code`. The spaces text stays the one the pages already
/// translate; the newer cases are worded in the UI language here.
pub(crate) fn key_error(ctx: &UiCtx, k: &str) -> Option<RpcError> {
    let code = key_problem(k)?;
    let tr = crate::translate::prefers_turkish(ctx);
    let msg = match code {
        "key_too_long" if tr => "Bu bir API anahtarına benzemiyor: en çok 4096 karakter olabilir.",
        "key_too_long" => "that does not look like an API key (at most 4096 characters)",
        "key_invisible_chars" if tr => "Bu anahtarda görünmeyen karakterler var (ör. sıfır genişlikli boşluk); anahtarı sağlayıcının sayfasından yeniden kopyalayın.",
        "key_invisible_chars" => "that key contains invisible characters (such as a zero-width space); copy it again from the provider's page",
        "key_not_ascii" if tr => "Bu bir API anahtarına benzemiyor: yalnızca İngilizce harfler, rakamlar ve işaretler içerebilir (ş, ğ, ı veya emoji olamaz).",
        "key_not_ascii" => "that does not look like an API key (only plain English letters, digits and signs are allowed)",
        "key_empty" => "apiKey required",
        _ => "that does not look like an API key (no spaces or line breaks allowed)",
    };
    Some(RpcError::invalid(msg).with_detail_code(code))
}

/// Every label must name a saved key of the provider, once: checked before anything changes, so a stale list from
/// another window never leaves the order half applied.
pub(crate) fn check_order(order: &[String], keys: &[KeyInfo]) -> Result<(), RpcError> {
    for (i, l) in order.iter().enumerate() {
        if order[..i].contains(l) {
            return Err(RpcError::invalid(format!("key '{l}' is listed twice")));
        }
        if !keys.iter().any(|k| &k.label == l) {
            return Err(RpcError::invalid(format!("not found: key '{l}'")));
        }
    }
    Ok(())
}

/// When a key was last set, for the Secrets page (`feat_system.rs` reads it): `<prefix><provider>/<label>` -> unix ms.
pub(crate) const KV_KEY_SET_AT: &str = "polymind/secrets/updated/";

/// Every way to save a key goes through here or [`save_key`], so the page never shows the time of an older key.
pub(crate) async fn stamp_key(ctx: &UiCtx, provider: &str, label: &str) {
    if let Err(e) = ctx.deps.store.kv_set(&format!("{KV_KEY_SET_AT}{provider}/{label}"), &json!(now())).await {
        tracing::warn!("saving the time a key was set failed: {e}");
    }
}

/// The key is gone: so is its time.
pub(crate) async fn unstamp_key(ctx: &UiCtx, provider: &str, label: &str) {
    let _ = ctx.deps.store.kv_delete(&format!("{KV_KEY_SET_AT}{provider}/{label}")).await;
}

/// The provider is deleted with all its keys.
pub(crate) async fn unstamp_provider(ctx: &UiCtx, provider: &str) {
    for (k, _) in ctx.deps.store.kv_list(&format!("{KV_KEY_SET_AT}{provider}/")).await.unwrap_or_default() {
        let _ = ctx.deps.store.kv_delete(&k).await;
    }
}

/// Checks and saves one key: the rules of `polymind.keys.add` and `models.authSetApiKey`.
pub(crate) async fn save_key(ctx: &Arc<UiCtx>, provider: &str, key: &str, slot: KeySlot<'_>) -> Result<KeyInfo, RpcError> {
    if let Some(e) = key_error(ctx, key) {
        return Err(e);
    }
    let _one = key_labels_lock().lock().await;
    let st = ctx.deps.router.list_providers().await.into_iter().find(|s| s.config.id == provider).ok_or_else(|| RpcError::invalid(format!("not found: provider '{provider}'")))?;
    if st.config.auth == AuthMethod::CliLogin {
        return Err(RpcError::invalid("CLI providers use their own sign-in; Polymind never stores their credentials"));
    }
    // The router never sends a key to a built-in local runtime, so saving one would only look as if it did something.
    // (A hosted provider that works without a key may still take one: it raises the limits or serves Studio.)
    if st.config.builtin && st.config.auth == AuthMethod::None && st.config.tier == ProviderTier::Local {
        let msg = if crate::translate::prefers_turkish(ctx) {
            "Bu yerel çalışma ortamı anahtar kullanmaz. Sunucunuz anahtar istiyorsa onu özel sağlayıcı olarak ekleyin."
        } else {
            "This local runtime uses no key. If your server asks for one, add it as a custom provider."
        };
        return Err(RpcError::invalid(msg).with_detail_code("key_not_used"));
    }
    if let KeySlot::New(l) | KeySlot::Existing(l) | KeySlot::Any(l) = slot {
        // "env" is the key read from the environment variable; a saved key must not take its place.
        if !valid_label(l) {
            return Err(label_error(ctx));
        }
    }
    let taken = |l: &str| RpcError::invalid(format!("a key named '{l}' already exists")).with_detail_code("key_exists");
    // A label that looks like a saved one means that key: "add" is refused, "replace" replaces it.
    let slot = match slot {
        KeySlot::New(l) if saved_label(&st.keys, l).is_some() => return Err(taken(l)),
        KeySlot::Existing(l) => KeySlot::Existing(saved_label(&st.keys, l).unwrap_or(l)),
        KeySlot::Any(l) => KeySlot::Any(saved_label(&st.keys, l).unwrap_or(l)),
        other => other,
    };
    let info = match ctx.deps.router.save_key(provider, slot, key).await? {
        Ok(info) => info,
        Err(KeySlotError::Taken) => {
            let KeySlot::New(l) = slot else { return Err(RpcError::invalid("a key with this name already exists").with_detail_code("key_exists")) };
            return Err(taken(l));
        }
        Err(KeySlotError::Missing) => return Err(RpcError::invalid("This key no longer exists.").with_detail_code("not_found")),
    };
    stamp_key(ctx, provider, &info.label).await;
    // A custom server saved without a key: from now on its key has to be sent.
    if !st.config.builtin && st.config.auth == AuthMethod::None {
        ctx.deps.router.save_custom_provider(ProviderConfig { auth: AuthMethod::ApiKey, ..st.config }).await?;
        refresh_models_later(ctx);
    }
    // The router lists this provider's models itself after a new key (in the background); a full refresh here would
    // list it a second time and probe every other provider too.
    ctx.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
    keys_changed(ctx);
    Ok(info)
}

/// A text parameter that may be left out (or null, or blank), but not be of another type.
pub(crate) fn opt_text<'a>(p: &'a Value, k: &str) -> Result<Option<&'a str>, RpcError> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim()).filter(|s| !s.is_empty())),
        Some(_) => Err(RpcError::invalid(format!("{k} must be a string"))),
    }
}

fn refresh_models_later(ctx: &Arc<UiCtx>) {
    let c = ctx.clone();
    tokio::spawn(async move {
        let _ = <pm_router::Router as ModelRouter>::refresh(&c.deps.router).await;
        c.emit_event("chat.metadata.changed", json!({ "agentId": crate::convert::MAIN_AGENT }));
        c.emit_event("polymind.accounts.changed", json!({ "scope": "models", "ts": now() }));
    });
}

/// The Accounts page listens for this; keys changed here must show there too.
fn keys_changed(ctx: &Arc<UiCtx>) {
    ctx.emit_event("polymind.accounts.changed", json!({ "scope": "keys", "ts": now() }));
}

pub(crate) async fn set_api_key(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let provider = provider_param(p)?;
    let key = p.get("apiKey").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| RpcError::invalid("apiKey required"))?;
    let slot = opt_text(p, "profileId")?.map_or(KeySlot::Next, KeySlot::Any);
    let info = save_key(ctx, provider, key, slot).await?;
    Ok(json!({ "provider": provider, "profileId": info.label }))
}

pub(crate) async fn logout(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let provider = provider_param(p)?;
    let mut labels = p_str_list(p, "profileIds");
    let keys = ctx.deps.router.list_providers().await.into_iter().find(|s| s.config.id == provider).map(|s| s.keys).unwrap_or_default();
    if labels.is_empty() {
        labels = keys.into_iter().filter(|k| k.label != ENV_LABEL).map(|k| k.label).collect();
    } else {
        labels = saved_order(labels, &keys);
        if labels.iter().any(|l| l == ENV_LABEL) {
            return Err(RpcError::invalid("this key comes from an environment variable; remove it there"));
        }
        // two spellings of one key
        let mut seen = std::collections::HashSet::new();
        labels.retain(|l| seen.insert(l.clone()));
    }
    let mut removed = Vec::new();
    let mut failed = None;
    for l in labels {
        match ctx.deps.router.remove_key(provider, &l).await {
            Ok(()) => {
                unstamp_key(ctx, provider, l.trim()).await;
                removed.push(l);
            }
            Err(e) => {
                failed = Some(e);
                break;
            }
        }
    }
    // Keys removed before a failure are gone: the pages must show that even when the call fails.
    if !removed.is_empty() {
        refresh_models_later(ctx);
        keys_changed(ctx);
    }
    if let Some(e) = failed {
        return Err(e.into());
    }
    Ok(json!({ "provider": provider, "removedProfiles": removed, "abortedRunIds": [] }))
}

pub(crate) async fn order_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let provider = provider_param(p)?;
    let ids = p_str_list(p, "profileIds");
    let st = ctx.deps.router.list_providers().await.into_iter().find(|s| s.config.id == provider).ok_or_else(|| RpcError::invalid(format!("not found: provider '{provider}'")))?;
    let ids = saved_order(ids, &st.keys);
    check_order(&ids, &st.keys)?;
    // an empty list names no order: nothing changes
    if !ids.is_empty() {
        ctx.deps.router.set_key_order(provider, &ids).await?;
    }
    keys_changed(ctx);
    Ok(json!({ "provider": provider, "profileIds": ids }))
}

pub(crate) async fn probe(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let provider = provider_param(p)?;
    let t0 = Instant::now();
    let st = ctx.deps.router.test_provider(provider).await?;
    let ms = t0.elapsed().as_millis() as u64;
    let status = match st.health {
        ProviderHealth::Ok => "ok",
        ProviderHealth::AuthError => "auth",
        ProviderHealth::RateLimited => "rate_limit",
        ProviderHealth::NoKey => "skipped",
        ProviderHealth::Down => "unknown",
        ProviderHealth::NotInstalled => "no_model",
        ProviderHealth::Unknown => "unknown",
    };
    let mut entry = json!({ "label": st.config.display_name, "status": status, "latencyMs": ms });
    if let Some(e) = &st.last_error {
        entry["error"] = json!(e);
    }
    let mut out = json!({ "provider": provider, "status": status, "latencyMs": ms, "results": [entry] });
    if let Some(e) = &st.last_error {
        out["error"] = json!(e);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_keys_cannot_take_the_env_label() {
        assert!(valid_label("key-1") && valid_label("work key.2"));
        for bad in ["env", "ENV", "Env", "", " ", " work", "x\ny", &"k".repeat(41)] {
            assert!(!valid_label(bad), "{bad}");
        }
    }

    #[test]
    fn key_labels_follow_the_shared_name_rule() {
        for ok in ["kişisel", "Çalışma anahtarı", "ключ", "仕事", "👩\u{200D}💻", &"ş".repeat(40)] {
            assert!(valid_label(ok), "{ok:?}");
        }
        for bad in ["\u{202E}krow", "wo\u{200B}rk", "en\u{2060}v", "\u{3164}", "\u{301}", &"ş".repeat(41)] {
            assert!(!valid_label(bad), "{bad:?}");
        }
    }

    #[test]
    fn labels_that_look_the_same_have_one_form() {
        for (a, b) in [
            ("kişisel", "kis\u{327}isel"),
            ("ÇĞİÖŞÜ", "C\u{327}G\u{306}I\u{307}O\u{308}S\u{327}U\u{308}"),
            ("çğöşü", "c\u{327}g\u{306}o\u{308}s\u{327}u\u{308}"),
            ("iş", "i\u{307}s\u{327}"),
            // more than one mark, half composed, and in another order
            ("ế", "e\u{302}\u{301}"),
            ("ế", "ê\u{301}"),
            ("ệ", "ẹ\u{302}"),
            ("ệ", "e\u{302}\u{323}"),
            ("a\u{327}\u{301}", "á\u{327}"),
            // spaces of another kind or number
            ("work key", "work\u{A0}key"),
            ("work key", "work  key"),
            ("work key", "work\u{2009}key"),
            ("work key", "work\u{3000} key"),
        ] {
            assert_eq!(label_form(a), label_form(b), "{a:?} {b:?}");
        }
        for (a, b) in [("kişisel", "kisisel"), ("iş", "İŞ"), ("ı", "i"), ("ş", "ș"), ("i\u{307}\u{301}", "í"), ("e\u{302}\u{301}", "e\u{301}\u{302}"), ("work", "Work"), ("work key", "workkey")] {
            assert_ne!(label_form(a), label_form(b), "{a:?} {b:?}");
        }
        for (_, _, pairs) in COMPOSED {
            assert_eq!(pairs.chars().count() % 2, 0, "{pairs}");
        }
    }

    #[test]
    fn keys_are_one_printable_token() {
        assert!(valid_key("sk-abc_123.XYZ"));
        for bad in ["", "a b", "a\tb", "a\u{0}b", "a\u{7f}b", "a\u{a0}b", &"k".repeat(4097)] {
            assert!(!valid_key(bad), "{bad:?}");
        }
    }

    #[test]
    fn invisible_characters_and_long_keys_get_their_own_codes() {
        for c in ['\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{FEFF}', '\u{3164}', '\u{E0041}'] {
            let k = format!("sk-abc{c}def");
            assert!(!valid_key(&k), "{k:?}");
            assert_eq!(key_problem(&k), Some("key_invisible_chars"), "{:?}", c);
        }
        assert_eq!(key_problem("\u{FEFF}sk-abc"), Some("key_invisible_chars"));
        assert_eq!(key_problem(&"k".repeat(4097)), Some("key_too_long"));
        assert_eq!(key_problem("sk abc"), Some("key_has_spaces"));
        assert_eq!(key_problem("sk\nabc"), Some("key_has_spaces"));
        assert_eq!(key_problem(""), Some("key_empty"));
        assert_eq!(key_problem("fake🔑İşğ"), Some("key_not_ascii"));
        assert_eq!(key_problem(&"k".repeat(4096)), None);
    }

    #[test]
    fn key_order_is_checked_before_it_is_applied() {
        let key = |l: &str| KeyInfo { provider_id: "groq".into(), label: l.into(), masked: "x".into(), priority: 0, enabled: true, cooldown_until: None, last_error: None };
        let keys = [key("a"), key("b")];
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(check_order(&s(&["b", "a"]), &keys).is_ok());
        assert!(check_order(&[], &keys).is_ok());
        assert!(check_order(&s(&["a", "ghost"]), &keys).is_err(), "unknown label");
        assert!(check_order(&s(&["a", "a"]), &keys).is_err(), "listed twice");
    }
}
