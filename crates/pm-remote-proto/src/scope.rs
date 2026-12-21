//! Per-device scope model (docs/REMOTE_ACCESS.md section 4).
//!
//! `Read < Chat < Approve < Full`. `approve_dangerous` is an independent flag, not part of any level.
//! Mapping onto gateway scopes (`operator.*`) is owned by `pm-ui-server` (`policy.rs`).

use serde::{Deserialize, Serialize};

use crate::error::ProtoError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Read,
    Chat,
    Approve,
    Full,
}

impl Scope {
    pub const ALL: [Scope; 4] = [Scope::Read, Scope::Chat, Scope::Approve, Scope::Full];

    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Read => "read",
            Scope::Chat => "chat",
            Scope::Approve => "approve",
            Scope::Full => "full",
        }
    }

    /// True when this scope includes everything `required` allows.
    pub fn allows(self, required: Scope) -> bool {
        self >= required
    }
}

impl std::str::FromStr for Scope {
    type Err = ProtoError;
    fn from_str(s: &str) -> Result<Self, ProtoError> {
        match s {
            "read" => Ok(Scope::Read),
            "chat" => Ok(Scope::Chat),
            "approve" => Ok(Scope::Approve),
            "full" => Ok(Scope::Full),
            _ => Err(ProtoError::BadScope),
        }
    }
}

impl Default for Scope {
    /// New phones start with `chat`.
    fn default() -> Self {
        Scope::Chat
    }
}

/// Scope plus the independent dangerous-approval flag (JSON: `{"scope":"chat","approveDangerous":false}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceGrant {
    pub scope: Scope,
    #[serde(default)]
    pub approve_dangerous: bool,
}

impl DeviceGrant {
    pub fn new(scope: Scope, approve_dangerous: bool) -> Self {
        Self { scope, approve_dangerous }
    }

    /// May this device resolve an approval? Dangerous ones also need the flag (and, per section 5, a
    /// desktop confirmation, which is enforced by the desktop and not modelled here).
    pub fn can_resolve_approval(&self, dangerous: bool) -> bool {
        self.scope.allows(Scope::Approve) && (!dangerous || self.approve_dangerous)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordering() {
        assert!(Scope::Read < Scope::Chat && Scope::Chat < Scope::Approve && Scope::Approve < Scope::Full);
        assert!(Scope::Full.allows(Scope::Read));
        assert!(!Scope::Chat.allows(Scope::Approve));
        assert_eq!(Scope::default(), Scope::Chat);
    }

    #[test]
    fn serde_names() {
        for s in Scope::ALL {
            let j = serde_json::to_string(&s).unwrap();
            assert_eq!(j, format!("\"{}\"", s.as_str()));
            assert_eq!(serde_json::from_str::<Scope>(&j).unwrap(), s);
            assert_eq!(s.as_str().parse::<Scope>().unwrap(), s);
        }
        assert!(serde_json::from_str::<Scope>("\"admin\"").is_err());
        assert!("Read".parse::<Scope>().is_err());
    }

    #[test]
    fn grant_json_and_rules() {
        let g = DeviceGrant::new(Scope::Full, false);
        assert_eq!(serde_json::to_string(&g).unwrap(), r#"{"scope":"full","approveDangerous":false}"#);
        let parsed: DeviceGrant = serde_json::from_str(r#"{"scope":"approve"}"#).unwrap();
        assert!(!parsed.approve_dangerous);
        assert!(serde_json::from_str::<DeviceGrant>(r#"{"scope":"read","x":1}"#).is_err());
        // full does not switch the flag on
        assert!(!g.can_resolve_approval(true));
        assert!(g.can_resolve_approval(false));
        assert!(DeviceGrant::new(Scope::Approve, true).can_resolve_approval(true));
        // chat can never resolve approvals, flag or not
        assert!(!DeviceGrant::new(Scope::Chat, true).can_resolve_approval(false));
    }
}
