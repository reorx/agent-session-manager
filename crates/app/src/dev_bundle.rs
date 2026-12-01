//! The development bundle (`make dev-bundle`) must never open the installed app's data. Its
//! Info.plist sets `ASM_DB` through `LSEnvironment`, which only LaunchServices applies (`open`,
//! Finder): run the binary inside it directly and the default, the installed app's index, ledgers
//! and `state.json`, would be used. So it refuses to start instead.

use std::ffi::OsStr;

/// `DEV_BUNDLE_ID` of `scripts/release/config.sh`.
pub const DEV_BUNDLE_ID: &str = "com.reorx.agent-session-manager.dev";

/// Why the app must not start; `None` when it may.
pub fn refusal(bundle_id: Option<&str>, asm_db: Option<&OsStr>) -> Option<&'static str> {
    let own_data = asm_db.is_some_and(|db| !db.is_empty());
    (bundle_id == Some(DEV_BUNDLE_ID) && !own_data).then_some(
        "Agent Session Manager Dev: ASM_DB is not set, so this would read and write the installed app's data. \
         Start the bundle with `open` (its Info.plist sets ASM_DB), or set ASM_DB yourself.",
    )
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn the_dev_bundle_without_its_own_database_does_not_start() {
        for unset in [None, Some(OsStr::new(""))] {
            let why = refusal(Some(DEV_BUNDLE_ID), unset).expect("refused");
            assert!(why.contains("open") && why.contains("ASM_DB"), "says what to do: {why}");
        }
        assert_eq!(refusal(Some(DEV_BUNDLE_ID), Some(OsStr::new("/tmp/x/index.sqlite"))), None);
    }

    #[test]
    fn the_installed_app_and_a_bare_binary_start_with_the_default() {
        assert_eq!(refusal(Some("com.reorx.agent-session-manager"), None), None);
        assert_eq!(refusal(None, None), None);
    }

    #[test]
    fn the_id_is_the_one_the_bundle_script_gives_it() {
        let config = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/release/config.sh")).unwrap();
        assert!(config.lines().any(|line| line == format!("DEV_BUNDLE_ID={DEV_BUNDLE_ID}")), "config.sh and dev_bundle.rs differ");
    }
}
