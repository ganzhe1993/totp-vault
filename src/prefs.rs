//! Non-secret UI preferences. Nothing in this file may contain a vault key, a secret,
//! a Cloudflare token or decrypted account data.
//!
//! The file lives next to the app's other user configuration so it survives an
//! application restart, unlike the in-memory `State` fields it seeds.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Values offered by the auto-lock picker. Kept here so persistence and UI
/// validate against exactly the same set.
pub const AUTO_LOCK_CHOICES: &[u32] = &[0, 1, 2, 5, 10, 15, 30];
pub const DEFAULT_AUTO_LOCK_MIN: u32 = 5;
/// Not a picker choice: a mobile biometric gate locks as soon as the app leaves
/// the foreground. Stored as a distinct value so a device with no gate can tell the
/// forced policy from a real minute count.
pub const AUTO_LOCK_IMMEDIATE: u32 = u32::MAX;

/// Bar geometry ranges, in points. Defaults match `theme::metrics` for a fresh
/// settings file; every saved field is required.
pub const TOP_BAR_H_MIN: i32 = 32;
pub const TOP_BAR_H_MAX: i32 = 80;
pub const TOP_CONTENT_Y_MIN: i32 = -24;
pub const TOP_CONTENT_Y_MAX: i32 = 24;
pub const BOTTOM_BAR_H_MIN: i32 = 48;
pub const BOTTOM_BAR_H_MAX: i32 = 96;
pub const BOTTOM_CONTENT_Y_MIN: i32 = -24;
pub const BOTTOM_CONTENT_Y_MAX: i32 = 24;
pub const DEFAULT_TOP_BAR_H: i32 = 50;
pub const DEFAULT_BOTTOM_BAR_H: i32 = 70;

/// Space below the phone status bar, in points. Only iOS/Android use it; desktop
/// windows own their titlebar band instead. The slider never reaches 0: 20 pt is the
/// smallest gap that still keeps content off the status bar.
pub const PHONE_TOP_PAD_MIN: i32 = 20;
pub const PHONE_TOP_PAD_MAX: i32 = 200;
pub const DEFAULT_PHONE_TOP_PAD: i32 = 50;

/// The saved appearance choice. It travels as a number (0/1/2) so an out-of-range
/// value from an older development build falls back to "follow system" instead of
/// rejecting the whole preferences file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "u8", into = "u8")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl From<u8> for ThemeChoice {
    fn from(value: u8) -> Self {
        match value {
            1 => Self::Light,
            2 => Self::Dark,
            _ => Self::System,
        }
    }
}

impl From<ThemeChoice> for u8 {
    fn from(value: ThemeChoice) -> Self {
        match value {
            ThemeChoice::System => 0,
            ThemeChoice::Light => 1,
            ThemeChoice::Dark => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prefs {
    /// Minutes of inactivity before auto-lock; 0 disables idle locking.
    pub auto_lock_min: u32,
    /// Runtime index into `crate::i18n::TAGS`.
    ///
    /// Saved as a BCP-47 tag (`"de"`) so reordering the catalogue cannot silently
    /// change a user's language.
    #[serde(serialize_with = "ser_locale", deserialize_with = "de_locale")]
    pub locale: usize,
    /// True once the user picked a language by hand. While it is false the locale
    /// follows the system language on every launch; once true the saved choice always
    /// wins.
    pub locale_manual: bool,
    pub theme_override: ThemeChoice,
    /// Stable sync identity. A new id on every launch would look like a new device.
    pub device_id: String,
    /// Height of the top bar on screens that still have one.
    pub top_bar_h: i32,
    /// Vertical shift of the top bar's content; positive moves it down.
    pub top_content_y: i32,
    /// Space below the phone's status bar. Ignored on desktop, where the window
    /// titlebar band is used instead.
    pub phone_top_pad: i32,
    /// Height of the bottom navigation bar.
    pub bottom_bar_h: i32,
    /// Vertical shift of the bottom bar's content; positive moves it down.
    pub bottom_content_y: i32,
}

fn ser_locale<S: Serializer>(index: &usize, serializer: S) -> Result<S::Ok, S::Error> {
    let tag = crate::i18n::TAGS.get(*index).copied().unwrap_or("en");
    serializer.serialize_str(tag)
}

fn de_locale<'de, D: Deserializer<'de>>(deserializer: D) -> Result<usize, D::Error> {
    let tag = String::deserialize(deserializer)?;
    Ok(crate::i18n::index_of(&tag).unwrap_or(0))
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            auto_lock_min: DEFAULT_AUTO_LOCK_MIN,
            locale: 0,
            locale_manual: false,
            theme_override: ThemeChoice::System,
            device_id: String::new(),
            top_bar_h: DEFAULT_TOP_BAR_H,
            top_content_y: 0,
            phone_top_pad: DEFAULT_PHONE_TOP_PAD,
            bottom_bar_h: DEFAULT_BOTTOM_BAR_H,
            bottom_content_y: 0,
        }
    }
}

/// The per-user directory this app owns. Desktop follows the XDG config location; Android
/// has neither `$XDG_CONFIG_HOME` nor a writable temp dir, so everything (prefs, vault, log,
/// key) lives under the app's own private `files` directory inside its sandbox.
pub fn app_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        let package = std::fs::read("/proc/self/cmdline")
            .ok()
            .and_then(|raw| {
                raw.split(|b| *b == 0)
                    .next()
                    .map(|name| String::from_utf8_lossy(name).into_owned())
            })
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "totp-vault".to_string());
        // /data/user/0/<package> is this app's private storage; no JNI round-trip needed.
        let dir = PathBuf::from(format!("/data/user/0/{package}/files"));
        if std::fs::create_dir_all(&dir).is_ok() {
            return dir;
        }
        std::env::temp_dir()
    }
    #[cfg(not(target_os = "android"))]
    {
        dirs::config_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
            .unwrap_or_else(std::env::temp_dir)
    }
}

pub fn path() -> PathBuf {
    app_dir().join("TOTP Vault").join("prefs.json")
}

/// Out-of-range values are clamped and an unknown locale tag falls back to the
/// system language. A missing field is a shape error: this app is pre-release, so
/// old development settings are rejected instead of migrated.
pub fn load_from(path: &Path) -> Result<Prefs, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut p: Prefs = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if p.auto_lock_min != AUTO_LOCK_IMMEDIATE && !AUTO_LOCK_CHOICES.contains(&p.auto_lock_min) {
        p.auto_lock_min = DEFAULT_AUTO_LOCK_MIN;
    }
    // A language nobody picked follows the system on every launch. An index out of range
    // cannot be a deliberate choice either, so it falls back to the same rule.
    if p.locale >= crate::i18n::NAMES.len() {
        p.locale_manual = false;
    }
    if !p.locale_manual {
        p.locale = crate::i18n::detect();
    }
    p.top_bar_h = p.top_bar_h.clamp(TOP_BAR_H_MIN, TOP_BAR_H_MAX);
    p.top_content_y = p.top_content_y.clamp(TOP_CONTENT_Y_MIN, TOP_CONTENT_Y_MAX);
    p.phone_top_pad = p.phone_top_pad.clamp(PHONE_TOP_PAD_MIN, PHONE_TOP_PAD_MAX);
    p.bottom_bar_h = p.bottom_bar_h.clamp(BOTTOM_BAR_H_MIN, BOTTOM_BAR_H_MAX);
    p.bottom_content_y = p
        .bottom_content_y
        .clamp(BOTTOM_CONTENT_Y_MIN, BOTTOM_CONTENT_Y_MAX);
    Ok(p)
}

/// Write-then-rename: a crash cannot leave a half-written settings file.
pub fn save_to(path: &Path, p: &Prefs) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "no preference directory".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(p).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(windows)]
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    let result = std::fs::rename(&tmp, path).map_err(|e| e.to_string());
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "totp-prefs-{tag}-{}-{}",
            std::process::id(),
            crate::model::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn prefs_round_trip() {
        let dir = tmp_dir("roundtrip");
        let path = dir.join("nested").join("prefs.json");
        let p = Prefs {
            auto_lock_min: 0,
            locale: 1,
            locale_manual: true,
            theme_override: ThemeChoice::Dark,
            device_id: "device-1".into(),
            top_bar_h: 42,
            top_content_y: -6,
            phone_top_pad: 88,
            bottom_bar_h: 72,
            bottom_content_y: 8,
        };
        save_to(&path, &p).unwrap();
        assert_eq!(load_from(&path).unwrap(), p);
        assert!(!path.with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The forced mobile-biometric policy is not a picker value, but it must survive
    /// a save/load instead of being clamped back to the default.
    #[test]
    fn the_forced_immediate_policy_round_trips() {
        let dir = tmp_dir("immediate");
        let path = dir.join("prefs.json");
        let p = Prefs {
            auto_lock_min: AUTO_LOCK_IMMEDIATE,
            ..Default::default()
        };
        save_to(&path, &p).unwrap();
        assert_eq!(load_from(&path).unwrap().auto_lock_min, AUTO_LOCK_IMMEDIATE);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The bug this guards: clearing the app data leaves no language choice behind, and
    /// the first window came up in English on a non-English desktop. Until someone picks
    /// a language the saved index must be replaced by the system language.
    #[test]
    fn an_unpicked_language_is_replaced_by_the_system_one() {
        let dir = tmp_dir("follow-system");
        let path = dir.join("prefs.json");
        let p = Prefs {
            locale: 6,
            locale_manual: false,
            ..Default::default()
        };
        save_to(&path, &p).unwrap();
        let p = load_from(&path).unwrap();
        assert!(!p.locale_manual);
        assert_eq!(p.locale, crate::i18n::detect());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Once the user picks a language by hand, no later launch may override it with the
    /// system language.
    #[test]
    fn a_hand_picked_language_wins_over_the_system() {
        let dir = tmp_dir("manual-wins");
        let path = dir.join("prefs.json");
        let p = Prefs {
            locale: 6,
            locale_manual: true,
            ..Default::default()
        };
        save_to(&path, &p).unwrap();
        let p = load_from(&path).unwrap();
        assert!(p.locale_manual);
        assert_eq!(p.locale, 6);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Pre-release builds do not migrate old settings shapes: a file missing a field is
    /// rejected and the app starts from defaults instead of guessing at the intent.
    #[test]
    fn an_incomplete_prefs_file_is_rejected() {
        let dir = tmp_dir("incomplete");
        let path = dir.join("prefs.json");
        std::fs::write(&path, br#"{"device_id":"d","locale":"de"}"#).unwrap();
        assert!(load_from(&path).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The language is written as its tag, so a future reorder of `TAGS` cannot turn
    /// a German user into a Greek one.
    #[test]
    fn locale_is_saved_as_a_tag() {
        let dir = tmp_dir("locale-tag");
        let path = dir.join("prefs.json");
        let p = Prefs {
            locale: 2,
            locale_manual: true,
            ..Default::default()
        };
        save_to(&path, &p).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"locale\": \"de\""), "{raw}");
        assert_eq!(load_from(&path).unwrap().locale, 2);

        std::fs::write(&path, raw.replace("\"de\"", "\"el\"")).unwrap();
        assert_eq!(load_from(&path).unwrap().locale, 3);

        std::fs::write(&path, raw.replace("\"de\"", "\"xx\"")).unwrap();
        assert_eq!(load_from(&path).unwrap().locale, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn broken_prefs_do_not_brick_startup() {
        let dir = tmp_dir("broken");
        let path = dir.join("prefs.json");
        std::fs::write(&path, b"{not json").unwrap();
        assert!(load_from(&path).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn out_of_range_prefs_are_clamped() {
        let dir = tmp_dir("clamped");
        let path = dir.join("prefs.json");
        std::fs::write(
            &path,
            br#"{"auto_lock_min":999,"locale":"xx","locale_manual":true,"theme_override":9,"device_id":"d","top_bar_h":999,"top_content_y":-999,"phone_top_pad":999,"bottom_bar_h":0,"bottom_content_y":999}"#,
        )
        .unwrap();
        let p = load_from(&path).unwrap();
        assert_eq!(p.auto_lock_min, DEFAULT_AUTO_LOCK_MIN);
        assert!(p.locale < crate::i18n::NAMES.len());
        assert_eq!(p.theme_override, ThemeChoice::System);
        assert_eq!(p.top_bar_h, TOP_BAR_H_MAX);
        assert_eq!(p.top_content_y, TOP_CONTENT_Y_MIN);
        assert_eq!(p.phone_top_pad, PHONE_TOP_PAD_MAX);
        assert_eq!(p.bottom_bar_h, BOTTOM_BAR_H_MIN);
        assert_eq!(p.bottom_content_y, BOTTOM_CONTENT_Y_MAX);
        let _ = std::fs::remove_dir_all(dir);
    }
}
