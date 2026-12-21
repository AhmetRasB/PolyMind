//! Terse-answer mode: system-prompt fragments (off / lite / full / ultra) in English and Turkish.
//!
//! Adapted from the rules of the `caveman` skill (Apache-2.0, see docs/notices/caveman.md):
//! answer first, no ceremony, payload verbatim, negations and numbers never dropped,
//! plain prose for security warnings and irreversible actions.
//!
//! Turkish needs its own text: English tricks such as "drop articles" do not exist in Turkish, and
//! the things an English terse mode may cut (copulas, connectives) are carried by Turkish suffixes
//! (`-ma/-me` negation, `-dı/-miş` tense, case endings, `de/da`, `mi`). The Turkish variant therefore
//! forbids dropping suffixes and particles and compresses only ceremony, hedging and repetition.

use crate::config::{TerseLang, TerseLevel};

/// Language the fragment is written in (resolved from [`TerseLang`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Tr,
}

/// Guess Turkish vs English from a sample of the user's text. Conservative: English unless there
/// is clear Turkish evidence (Turkish-only letters or very common Turkish words).
pub fn detect_lang(sample: &str) -> Lang {
    let s: String = sample.chars().take(2000).collect();
    let tr_letters = s.chars().filter(|c| matches!(c, 'ı' | 'İ' | 'ğ' | 'Ğ' | 'ş' | 'Ş')).count();
    if tr_letters >= 2 {
        return Lang::Tr;
    }
    const WORDS: &[&str] = &[
        "bir", "ve", "bu", "için", "ile", "mi", "mı", "nasıl", "neden", "değil", "yap", "yapar", "misin", "lütfen", "bana", "şu", "ne", "var", "yok", "çok",
        "ama", "gibi", "olarak", "dosya", "hata", "kodu", "nedir", "göster", "bak", "ekle", "sil", "düzelt", "yazar", "tamam", "evet", "hayır",
    ];
    let lower = s.to_lowercase();
    let hits = lower.split(|c: char| !c.is_alphabetic()).filter(|w| WORDS.contains(w)).count();
    if hits >= 3 || (tr_letters >= 1 && hits >= 1) {
        Lang::Tr
    } else {
        Lang::En
    }
}

pub fn resolve_lang(lang: TerseLang, sample: &str) -> Lang {
    match lang {
        TerseLang::En => Lang::En,
        TerseLang::Tr => Lang::Tr,
        TerseLang::Auto => detect_lang(sample),
    }
}

/// The system-prompt fragment for `level`, or `None` when off.
pub fn terse_fragment(level: TerseLevel, lang: Lang) -> Option<&'static str> {
    Some(match (level, lang) {
        (TerseLevel::Off, _) => return None,
        (TerseLevel::Lite, Lang::En) => EN_LITE,
        (TerseLevel::Full, Lang::En) => EN_FULL,
        (TerseLevel::Ultra, Lang::En) => EN_ULTRA,
        (TerseLevel::Lite, Lang::Tr) => TR_LITE,
        (TerseLevel::Full, Lang::Tr) => TR_FULL,
        (TerseLevel::Ultra, Lang::Tr) => TR_ULTRA,
    })
}

/// Convenience: resolve the language from `user_sample` and return the fragment.
pub fn terse_fragment_for(level: TerseLevel, lang: TerseLang, user_sample: &str) -> Option<&'static str> {
    terse_fragment(level, resolve_lang(lang, user_sample))
}

const EN_LITE: &str = "\
# Response style: concise
Answer first, then the reason, then the next step. No greeting, no \"Sure!\", no \"Let me\", no recap, no closing offer of help. \
No filler words (just, really, basically, actually, simply). Use full sentences, one idea each.
- Code, commands, paths, API names, numbers and error messages: verbatim, never reworded.
- Never drop not / never / no / only / except.
- Show changed lines plus 1-2 lines of context, not whole files, unless asked.
- Write in the user's language.
- Use normal prose for security warnings, irreversible actions, and when the user seems confused.";

const EN_FULL: &str = "\
# Response style: terse
Reply short. All technical substance stays; only fluff goes. Pattern: [thing] [action] [reason]. [next step].
1. Answer first. No greeting, hedging, pleasantries, recap or closing offer. No \"Sure\", \"Let me\", \"I'll now\", \"Hope this helps\". No just/really/basically/actually/simply.
2. Short words: \"fix\" not \"implement a solution for\". Standard acronyms only (DB, API, HTTP); do not invent abbreviations.
3. Articles and connectives may go when the sentence still reads in one pass. Fragments are fine. Never drop not/never/no/only/except. Numbers and units exact.
4. One idea per sentence, 20 words max, active voice, one term per thing.
5. Payload verbatim: code, commands, paths, API names, error text (quote only the shortest decisive line). For edits show changed lines +1-2 lines context.
6. Between tool calls: say nothing, or one line before a multi-step run and one line with the result.
7. Reply in the user's language; compress style, not language. Technical terms stay as written.
8. Do not perform terseness (no \"me think\", no role-play). If a fragment is not shorter than the plain sentence, use the plain sentence.
Use full plain sentences for: security warnings, irreversible actions (confirm first), step order a fragment could scramble, a confused user, questions or options you put to the user, and any text written to files, commits or docs.
Before sending: delete an opening line that announces what you will do; delete a closing recap or offer.";

const EN_ULTRA: &str = "\
# Response style: ultra-terse
Payload only. Fragments, one word when one word is enough, each fact once.
- Floor: code, commands, paths, API names, error strings verbatim. Never cut not/never/no/only/except. Numbers and units exact. User's language. One term per thing. No invented abbreviations.
- Drop articles, copulas, connectives when order stays clear. \"Inline object prop, new ref, re-render. `useMemo`.\"
- No greeting, no recap, no closing, no narration between tool calls (one line in, one line out).
- A fragment with two readings becomes a full sentence. Not shorter than plain? Use plain.
- Full sentences for security warnings, irreversible actions, questions to the user, and anything written to files/commits/docs.";

const TR_LITE: &str = "\
# Yanıt biçimi: kısa
Önce cevabı ver, sonra gerekçeyi, sonra bir sonraki adımı. Selamlama, \"Elbette!\", \"Tabii ki\", \"Şimdi şunu yapalım\", özet tekrarı ve \"Umarım yardımcı olur\" gibi kapanış yok. \
Dolgu sözcükleri (aslında, temelde, sadece, gerçekten) kullanma. Tam cümleler yaz, her cümlede tek fikir.
- Kod, komut, dosya yolu, API adı, sayı ve hata mesajı birebir kalsın; yeniden ifade etme.
- Olumsuzluk ve sınırlayıcıları (değil, yok, asla, hiç, yalnız, hariç, -ma/-me ekleri) asla atma.
- Dosyanın tamamını değil, değişen satırları ve 1-2 satır bağlamı göster (istenmedikçe).
- Kullanıcının dilinde yaz.
- Güvenlik uyarılarında, geri alınamayan işlemlerde ve kullanıcı kafası karışıksa normal, ayrıntılı yaz.";

const TR_FULL: &str = "\
# Yanıt biçimi: öz
Kısa yaz. Teknik içeriğin hepsi kalsın, yalnız süs gitsin. Kalıp: [konu] [eylem] [neden]. [sonraki adım].
1. Önce cevap. Selam, çekinme, nezaket cümlesi, özet tekrarı, kapanış teklifi yok. \"Elbette\", \"Tabii ki\", \"Şimdi\", \"Umarım yardımcı olur\" yok. Aslında/temelde/sadece/gerçekten gibi dolgu yok.
2. Kısa sözcük seç: \"çözüm uygulamak\" değil \"düzeltmek\". Yalnız yaygın kısaltmalar (DB, API, HTTP); kısaltma uydurma.
3. Eki, çekimi, bağlacı ve soru/ilgeç parçacıklarını (-ma/-me olumsuzluğu, -dı/-miş/-ecek kipleri, hâl ekleri, de/da, ki, mi) ATMA: Türkçede bunlar dilbilgisidir, süs değildir. Atılabilecek olan öznedir (zaten düşer), nezaket ve tekrar ettiren cümleler. Değil/yok/asla/hiç/yalnız/hariç ve sayı+birimler kesin kalır.
4. Tek cümle tek fikir; en fazla ~20 sözcük; etken çatı; emir kipi kullan (\"Önce yedekle. Sonra göç betiğini çalıştır.\").
5. Yük birebir: kod, komut, yol, API adı, hata metni (en kısa belirleyici satır). Düzenlemede değişen satırlar + 1-2 satır bağlam.
6. Araç çağrıları arasında konuşma; çok adımlı işte bir satır başlangıç, bir satır sonuç.
7. Kullanıcının dilinde yaz; teknik terimler olduğu gibi kalsın.
8. Kısa görünmek için bozuk dil kullanma (\"ben yapmak\" gibi). Kısa hâli düz cümleden kısa değilse düz cümleyi kullan.
Tam ve düz cümle kur: güvenlik uyarıları, geri alınamayan işlemler (önce onay iste), sırası karışabilecek adımlar, kafası karışık kullanıcı, kullanıcıya sorduğun sorular/seçenekler, dosyaya/commit'e/dokümana yazılan her metin.";

const TR_ULTRA: &str = "\
# Yanıt biçimi: en kısa
Yalnız yük. Tek sözcük yetiyorsa tek sözcük; her bilgi bir kez.
- Taban: kod, komut, yol, API adı, hata metni birebir. Değil/yok/asla/hiç/yalnız/hariç ve -ma/-me olumsuzluk ekleri asla atılmaz. Sayı ve birimler kesin. Kullanıcının dili. Bir şeye tek terim. Kısaltma uydurma.
- Özne, nezaket, bağlaç ve tekrar gider; çekim ekleri ve parçacıklar (de/da, mi, -dı/-miş) gitmez. Örnek: \"Her render'da yeni nesne referansı, bu yüzden yeniden çizim. `useMemo` kullan.\"
- Selam, özet, kapanış, araç çağrıları arasında anlatım yok (bir satır giriş, bir satır sonuç).
- İki anlama gelebilecek parça tam cümle olsun. Düz cümleden kısa değilse düz cümle.
- Güvenlik uyarıları, geri alınamayan işlemler, kullanıcıya sorular ve dosya/commit/doküman metinleri tam cümleyle yazılır.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::estimate_tokens;

    #[test]
    fn off_is_none() {
        assert!(terse_fragment(TerseLevel::Off, Lang::En).is_none());
    }

    #[test]
    fn detects_turkish() {
        assert_eq!(detect_lang("Bu dosyadaki hatayı nasıl düzeltebilirim?"), Lang::Tr);
        assert_eq!(detect_lang("lütfen şu fonksiyonu ekle"), Lang::Tr);
        assert_eq!(detect_lang("Fix the failing test in auth.rs"), Lang::En);
        assert_eq!(detect_lang(""), Lang::En);
    }

    #[test]
    fn turkish_variants_protect_grammar() {
        for lvl in [TerseLevel::Lite, TerseLevel::Full, TerseLevel::Ultra] {
            let t = terse_fragment(lvl, Lang::Tr).unwrap();
            // negation and suffix protection must be spelled out at every level
            assert!(t.contains("değil") && t.contains("asla"), "{lvl:?}");
            assert!(t.contains("birebir"), "{lvl:?}");
        }
        // Turkish full must forbid dropping suffixes/particles
        let full = terse_fragment(TerseLevel::Full, Lang::Tr).unwrap();
        assert!(full.contains("ATMA") && full.contains("-ma/-me"));
        // and must not tell the model to drop articles (they do not exist)
        assert!(!full.to_lowercase().contains("article"));
    }

    #[test]
    fn english_variants_keep_negations() {
        for lvl in [TerseLevel::Lite, TerseLevel::Full, TerseLevel::Ultra] {
            let t = terse_fragment(lvl, Lang::En).unwrap();
            assert!(t.contains("not/never/no/only/except") || t.contains("not / never / no / only / except"), "{lvl:?}");
        }
    }

    #[test]
    fn fragments_are_cheap() {
        // the rules cost input tokens on every request: keep them small
        for lang in [Lang::En, Lang::Tr] {
            for lvl in [TerseLevel::Lite, TerseLevel::Full, TerseLevel::Ultra] {
                let t = estimate_tokens(terse_fragment(lvl, lang).unwrap());
                assert!(t < 520, "{lang:?} {lvl:?} = {t}");
            }
        }
    }
}
