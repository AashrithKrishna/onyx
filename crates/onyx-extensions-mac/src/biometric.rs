//! Bitwarden's biometric unlock protocol, answered by Onyx on the `com.8bit.bitwarden` port
//! when no desktop host is reachable. Ported from Nook's `BitwardenBiometricHandler.swift`.
//!
//! Message in:  `{command, userId, timestamp, messageId}`
//! Message out: `{message: {timestamp, messageId, response, [userKeyB64]}}`

use serde_json::{Value, json};

pub const APPLICATION_ID: &str = "com.8bit.bitwarden";
/// Bitwarden's Chrome Web Store ID (needs a store install to count) and its Safari bundle ID.
pub const CHROME_ID: &str = "nngceckbapebfimnlniiiahkandclblb";
pub const SAFARI_ID: &str = "com.bitwarden.desktop.safari";
pub const KEYCHAIN_SERVICE: &str = "Bitwarden_biometric";
pub const TOUCH_ID_REASON: &str = "Unlock your Bitwarden vault";

/// Bitwarden's `BiometricStatus` numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum Status {
    Available = 0,
    UnlockNeeded = 1,
    HardwareUnavailable = 2,
    AutoSetupNeeded = 3,
    ManualSetupNeeded = 4,
    PlatformUnsupported = 5,
}

/// Touch ID and the Keychain. Every call may block: run `handle` off the main thread.
pub trait Platform {
    fn biometrics(&self) -> Status;
    fn has_key(&self, user_id: &str) -> bool;
    /// Prompt for Touch ID.
    fn authenticate(&self, reason: &str) -> bool;
    /// Prompt for Touch ID, then read the user's key as base64.
    fn unlock(&self, user_id: &str) -> Option<String>;
}

pub fn keychain_account(user_id: &str) -> String {
    format!("{user_id}_user_biometric")
}

/// Only Bitwarden reaches the handler: any extension can name any application ID, so the ID
/// says nothing about who's calling.
pub fn allowed(extension_id: &str, store_verified: bool) -> bool {
    (extension_id == CHROME_ID && store_verified) || extension_id == SAFARI_ID
}

/// The reply to `msg`, or `None` for a command this handler doesn't know (the caller falls
/// through to its generic handling).
pub fn handle(msg: &Value, platform: &dyn Platform, now_ms: u64) -> Option<Value> {
    let message_id = msg["messageId"].as_i64().unwrap_or(0);
    let user_id = msg["userId"].as_str().unwrap_or_default();
    let reply = |response: Value, key: Option<String>| {
        let mut inner =
            json!({ "timestamp": now_ms, "messageId": message_id, "response": response });
        if let Some(key) = key {
            inner["userKeyB64"] = key.into();
        }
        json!({ "message": inner })
    };
    Some(match msg["command"].as_str()? {
        "getBiometricsStatus" => reply((platform.biometrics() as i64).into(), None),
        "getBiometricsStatusForUser" => {
            let status = match platform.biometrics() {
                Status::Available if !platform.has_key(user_id) => Status::ManualSetupNeeded,
                other => other,
            };
            reply((status as i64).into(), None)
        }
        "authenticateWithBiometrics" => reply(platform.authenticate(TOUCH_ID_REASON).into(), None),
        "unlockWithBiometricsForUser" => match platform.unlock(user_id) {
            Some(key) => reply(true.into(), Some(key)),
            None => reply(false.into(), None),
        },
        _ => return None,
    })
}

/// Bitwarden Desktop stores the key as base64 text; raw bytes are encoded.
pub fn key_to_base64(stored: &[u8]) -> String {
    use base64::Engine;
    match std::str::from_utf8(stored).map(str::trim) {
        Ok(t)
            if t.len() >= 4
                && t.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)) =>
        {
            t.to_owned()
        }
        _ => base64::engine::general_purpose::STANDARD.encode(stored),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        status: Status,
        key: Option<&'static str>,
        touch: bool,
    }

    impl Platform for Fake {
        fn biometrics(&self) -> Status {
            self.status
        }
        fn has_key(&self, _: &str) -> bool {
            self.key.is_some()
        }
        fn authenticate(&self, _: &str) -> bool {
            self.touch
        }
        fn unlock(&self, _: &str) -> Option<String> {
            self.touch.then(|| self.key.map(str::to_owned)).flatten()
        }
    }

    const OK: Fake = Fake {
        status: Status::Available,
        key: Some("a2V5"),
        touch: true,
    };

    fn msg(command: &str) -> Value {
        json!({"command": command, "userId": "u1", "messageId": 7, "timestamp": 1})
    }

    #[test]
    fn status_reports_hardware() {
        let none = Fake {
            status: Status::HardwareUnavailable,
            ..OK
        };
        let r = handle(&msg("getBiometricsStatus"), &none, 99).unwrap();
        assert_eq!(
            r,
            json!({"message": {"timestamp": 99, "messageId": 7, "response": 2}})
        );
        assert_eq!(
            handle(&msg("getBiometricsStatus"), &OK, 99).unwrap()["message"]["response"],
            0
        );
    }

    #[test]
    fn status_for_user_without_key_is_manual_setup() {
        let no_key = Fake { key: None, ..OK };
        assert_eq!(
            handle(&msg("getBiometricsStatusForUser"), &no_key, 0).unwrap()["message"]["response"],
            4
        );
        assert_eq!(
            handle(&msg("getBiometricsStatusForUser"), &OK, 0).unwrap()["message"]["response"],
            0
        );
    }

    #[test]
    fn unlock_success_includes_key() {
        let r = handle(&msg("unlockWithBiometricsForUser"), &OK, 5).unwrap();
        assert_eq!(
            r,
            json!({"message": {"timestamp": 5, "messageId": 7, "response": true, "userKeyB64": "a2V5"}})
        );
    }

    #[test]
    fn unlock_failure_is_false_without_key() {
        let denied = Fake { touch: false, ..OK };
        let r = handle(&msg("unlockWithBiometricsForUser"), &denied, 5).unwrap();
        assert_eq!(r["message"]["response"], false);
        assert!(r["message"].get("userKeyB64").is_none());
        assert_eq!(
            handle(&msg("authenticateWithBiometrics"), &denied, 5).unwrap()["message"]["response"],
            false
        );
    }

    #[test]
    fn unknown_command_falls_through() {
        assert_eq!(handle(&msg("setupEncryption"), &OK, 0), None);
        assert_eq!(handle(&json!({"x": 1}), &OK, 0), None);
    }

    #[test]
    fn only_bitwarden_ids_are_allowed() {
        assert!(allowed(CHROME_ID, true));
        assert!(!allowed(CHROME_ID, false));
        assert!(allowed(SAFARI_ID, false));
        assert!(!allowed("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", true));
    }

    #[test]
    fn key_encoding() {
        assert_eq!(key_to_base64(b"a2V5\n"), "a2V5");
        assert_eq!(key_to_base64(&[0xff, 0x00, 0x01]), "/wAB");
    }
}
