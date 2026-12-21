//! `i18n.py`: the language is passed explicitly instead of living in a global.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    En,
    Tr,
}

impl Lang {
    /// "en" / "tr" (case-insensitive); anything else -> `None`.
    pub fn parse(s: &str) -> Option<Lang> {
        match s.trim().to_lowercase().as_str() {
            "en" => Some(Lang::En),
            "tr" => Some(Lang::Tr),
            _ => None,
        }
    }

    /// `AGENT_COUNCIL_LANG` env var, default English.
    pub fn from_env() -> Lang {
        std::env::var("AGENT_COUNCIL_LANG").ok().and_then(|v| Lang::parse(&v)).unwrap_or(Lang::En)
    }

    pub fn is_tr(self) -> bool {
        self == Lang::Tr
    }

    /// `toggle_lang()`
    pub fn toggled(self) -> Lang {
        match self {
            Lang::En => Lang::Tr,
            Lang::Tr => Lang::En,
        }
    }

    /// `t(en, tr)` as a method.
    pub fn pick<'a>(self, en: &'a str, tr: &'a str) -> &'a str {
        if self == Lang::Tr {
            tr
        } else {
            en
        }
    }
}

/// `t(en_text, tr_text)`: pick the string for `lang`.
pub fn t(lang: Lang, en: impl Into<String>, tr: impl Into<String>) -> String {
    if lang == Lang::Tr {
        tr.into()
    } else {
        en.into()
    }
}
