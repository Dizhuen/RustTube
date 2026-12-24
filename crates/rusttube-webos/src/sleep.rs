//! Hardware LG webOS 3.5 Sleep Mode controller via Luna Service (`com.webos.settingsservice` & `com.webos.audio`).
//!
//! Controls real TV picture hardware parameters (affects both Starfish video plane and UI):
//! - Screen color filters (Warm W40, Night Red W50, true 0-saturation B&W, Warm B&W)
//! - Hardware backlight ceiling (`brightness_cap`)
//! - Static video brightness lock (`fixed_video_brightness`): disables dynamic contrast,
//!   auto energy-saving, local dimming, and motion eye care, and locks backlight/contrast/brightness
//!   to constant levels so LED backlight heat never fluctuates (eliminates plastic chassis creaking).
//! - Volume ceiling (`volume_cap`) via `com.webos.audio/getVolume` + `setVolume`.
//! - Always snapshots original TV settings before first change and restores them on disable/exit.

use rusttube_core::config::SleepModeConfig;
use rusttube_core::json::JsonValue;
use rusttube_core::models::SleepScreenFilter;
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::{Arc, Mutex};

const PICTURE_KEYS: [&str; 10] = [
    "backlight",
    "contrast",
    "brightness",
    "color",
    "colorTemperature",
    "eyeComfortMode",
    "dynamicContrast",
    "energySaving",
    "localDimming",
    "motionEyeCare",
];

#[derive(Debug, Clone, Default)]
pub struct SavedTvPicture {
    pub values: BTreeMap<String, String>,
}

impl SavedTvPicture {
    pub fn backlight_u8(&self) -> Option<u8> {
        self.values
            .get("backlight")
            .and_then(|s| s.trim().parse::<u8>().ok())
    }
}

#[derive(Default)]
struct SleepInner {
    saved: Option<SavedTvPicture>,
    applied: bool,
}

#[derive(Clone, Default)]
pub struct WebosSleepController {
    inner: Arc<Mutex<SleepInner>>,
}

impl WebosSleepController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies (or restores if `cfg.enabled == false`) hardware TV Sleep Mode settings asynchronously.
    pub fn apply_async(&self, cfg: SleepModeConfig) {
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            if let Ok(mut guard) = inner.lock() {
                apply_locked(&mut guard, &cfg);
            }
        });
    }

    /// Periodic lightweight volume ceiling check while Sleep Mode is active.
    pub fn enforce_volume_cap_async(&self, cap: u8) {
        if cap == 0 {
            return;
        }
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            if let Ok(guard) = inner.try_lock() {
                if guard.applied {
                    enforce_volume_cap_now(cap);
                }
            }
        });
    }

    /// Synchronous restore called when the app exits so original TV settings are never left modified.
    pub fn restore_sync(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            restore_locked(&mut guard);
        }
    }
}

impl Drop for WebosSleepController {
    fn drop(&mut self) {
        // Only restore when the last Arc reference is dropped.
        if Arc::strong_count(&self.inner) == 1 {
            self.restore_sync();
        }
    }
}

fn has_luna_send() -> bool {
    std::path::Path::new("/usr/bin/luna-send").exists()
        || std::path::Path::new("/usr/bin/luna-send-pub").exists()
}

fn luna_call(uri: &str, payload: &str) -> Option<JsonValue> {
    if !has_luna_send() {
        return None;
    }
    let attempts: [(&str, Vec<&str>); 2] = [
        ("luna-send", vec!["-n", "1", uri, payload]),
        ("luna-send-pub", vec!["-n", "1", "-a", "com.rusttube.app", uri, payload]),
    ];
    for (bin, args) in &attempts {
        if let Ok(out) = Command::new(bin).args(args).output() {
            if out.status.success() {
                if let Ok(text) = std::str::from_utf8(&out.stdout) {
                    if let Ok(val) = JsonValue::parse(text.trim()) {
                        let ok = val
                            .get("returnValue")
                            .and_then(JsonValue::as_bool)
                            .unwrap_or(true);
                        if ok {
                            return Some(val);
                        }
                    }
                }
            }
        }
    }
    None
}

fn fetch_current_tv_picture() -> SavedTvPicture {
    let keys_json = JsonValue::Array(
        PICTURE_KEYS
            .iter()
            .map(|k| JsonValue::String((*k).into()))
            .collect(),
    );
    let req = JsonValue::object(vec![
        ("category", JsonValue::String("picture".into())),
        ("keys", keys_json),
    ])
    .to_json_string();
    let mut saved = SavedTvPicture::default();
    if let Some(resp) = luna_call("luna://com.webos.settingsservice/getSystemSettings", &req) {
        if let Some(settings) = resp.get("settings").and_then(JsonValue::as_object) {
            for (k, v) in settings {
                let s = match v {
                    JsonValue::String(st) => st.clone(),
                    JsonValue::Number(n) => format!("{}", (*n).round() as i64),
                    JsonValue::Bool(b) => if *b { "on".into() } else { "off".into() },
                    _ => continue,
                };
                if !s.is_empty() {
                    saved.values.insert(k.clone(), s);
                }
            }
        }
    }
    saved
}

fn apply_locked(state: &mut SleepInner, cfg: &SleepModeConfig) {
    if !cfg.enabled {
        restore_locked(state);
        return;
    }
    if state.saved.is_none() {
        state.saved = Some(fetch_current_tv_picture());
    }
    let saved = state.saved.as_ref().cloned().unwrap_or_default();
    let payload = build_sleep_picture_payload(cfg, &saved);
    if !payload.is_empty() {
        let _ = luna_call("luna://com.webos.settingsservice/setSystemSettings", &payload);
    }
    state.applied = true;
    if cfg.volume_cap > 0 {
        enforce_volume_cap_now(cfg.volume_cap);
    }
}

fn restore_locked(state: &mut SleepInner) {
    if !state.applied {
        return;
    }
    if let Some(ref saved) = state.saved {
        let payload = build_restore_picture_payload(saved);
        if !payload.is_empty() {
            let _ = luna_call("luna://com.webos.settingsservice/setSystemSettings", &payload);
        }
    }
    state.saved = None;
    state.applied = false;
}

fn enforce_volume_cap_now(cap: u8) {
    if cap == 0 || !has_luna_send() {
        return;
    }
    if let Some(resp) = luna_call("luna://com.webos.audio/getVolume", "{}") {
        let cur = resp
            .get("volume")
            .and_then(JsonValue::as_u64)
            .or_else(|| resp.path(&["volumeStatus", "volume"]).and_then(JsonValue::as_u64));
        if let Some(v) = cur {
            if v > cap as u64 {
                let set_req = JsonValue::object(vec![
                    ("volume", JsonValue::Number(cap as f64)),
                ])
                .to_json_string();
                let _ = luna_call("luna://com.webos.audio/setVolume", &set_req);
            }
        }
    }
}

/// Builds the `com.webos.settingsservice/setSystemSettings` JSON payload for active Sleep Mode.
pub fn build_sleep_picture_payload(cfg: &SleepModeConfig, saved: &SavedTvPicture) -> String {
    let mut map: BTreeMap<String, JsonValue> = BTreeMap::new();

    // Helper: restore a single key to its original TV value if known.
    let restore_key = |m: &mut BTreeMap<String, JsonValue>, key: &str| {
        if let Some(v) = saved.values.get(key) {
            m.insert(key.into(), JsonValue::String(v.clone()));
        }
    };

    // 1. Hardware screen color filter
    match cfg.screen_filter {
        SleepScreenFilter::Off => {
            restore_key(&mut map, "color");
            restore_key(&mut map, "colorTemperature");
            restore_key(&mut map, "eyeComfortMode");
        }
        SleepScreenFilter::Warm => {
            restore_key(&mut map, "color");
            map.insert("colorTemperature".into(), JsonValue::String("W40".into()));
            map.insert("eyeComfortMode".into(), JsonValue::String("on".into()));
        }
        SleepScreenFilter::RedShift => {
            restore_key(&mut map, "color");
            map.insert("colorTemperature".into(), JsonValue::String("W50".into()));
            map.insert("eyeComfortMode".into(), JsonValue::String("on".into()));
        }
        SleepScreenFilter::Grayscale => {
            map.insert("color".into(), JsonValue::String("0".into()));
            restore_key(&mut map, "colorTemperature");
            restore_key(&mut map, "eyeComfortMode");
        }
        SleepScreenFilter::WarmGrayscale => {
            map.insert("color".into(), JsonValue::String("0".into()));
            map.insert("colorTemperature".into(), JsonValue::String("W40".into()));
            map.insert("eyeComfortMode".into(), JsonValue::String("on".into()));
        }
    }

    // 2. Fixed video brightness (anti-creak static backlight lock) vs brightness ceiling
    if cfg.fixed_video_brightness {
        map.insert("dynamicContrast".into(), JsonValue::String("off".into()));
        map.insert("energySaving".into(), JsonValue::String("off".into()));
        map.insert("localDimming".into(), JsonValue::String("off".into()));
        map.insert("motionEyeCare".into(), JsonValue::String("off".into()));
        map.insert("contrast".into(), JsonValue::String("75".into()));
        map.insert("brightness".into(), JsonValue::String("50".into()));
        let fixed_bl = if cfg.brightness_cap > 0 {
            cfg.brightness_cap
        } else {
            saved.backlight_u8().unwrap_or(35).min(45)
        };
        map.insert("backlight".into(), JsonValue::String(fixed_bl.to_string()));
    } else {
        restore_key(&mut map, "dynamicContrast");
        restore_key(&mut map, "energySaving");
        restore_key(&mut map, "localDimming");
        restore_key(&mut map, "motionEyeCare");
        restore_key(&mut map, "contrast");
        restore_key(&mut map, "brightness");
        if cfg.brightness_cap > 0 {
            let target_bl = saved
                .backlight_u8()
                .map(|orig| orig.min(cfg.brightness_cap))
                .unwrap_or(cfg.brightness_cap);
            map.insert("backlight".into(), JsonValue::String(target_bl.to_string()));
        } else {
            restore_key(&mut map, "backlight");
        }
    }

    if map.is_empty() {
        return String::new();
    }
    JsonValue::object(vec![
        ("category", JsonValue::String("picture".into())),
        ("settings", JsonValue::Object(map)),
    ])
    .to_json_string()
}

/// Builds the restore payload for `com.webos.settingsservice/setSystemSettings`.
pub fn build_restore_picture_payload(saved: &SavedTvPicture) -> String {
    if saved.values.is_empty() {
        return String::new();
    }
    let mut map: BTreeMap<String, JsonValue> = BTreeMap::new();
    for (k, v) in &saved.values {
        map.insert(k.clone(), JsonValue::String(v.clone()));
    }
    JsonValue::object(vec![
        ("category", JsonValue::String("picture".into())),
        ("settings", JsonValue::Object(map)),
    ])
    .to_json_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_payload_fixed_brightness_disables_all_dynamic_backlight_modes() {
        let mut saved = SavedTvPicture::default();
        saved.values.insert("backlight".into(), "85".into());
        saved.values.insert("dynamicContrast".into(), "medium".into());
        saved.values.insert("energySaving".into(), "auto".into());
        saved.values.insert("localDimming".into(), "high".into());
        saved.values.insert("color".into(), "55".into());

        let cfg = SleepModeConfig {
            enabled: true,
            screen_filter: SleepScreenFilter::WarmGrayscale,
            volume_cap: 15,
            brightness_cap: 25,
            fixed_video_brightness: true,
        };
        let raw = build_sleep_picture_payload(&cfg, &saved);
        let parsed = JsonValue::parse(&raw).unwrap();
        assert_eq!(parsed.path(&["settings", "color"]).and_then(JsonValue::as_str), Some("0"));
        assert_eq!(parsed.path(&["settings", "colorTemperature"]).and_then(JsonValue::as_str), Some("W40"));
        assert_eq!(parsed.path(&["settings", "backlight"]).and_then(JsonValue::as_str), Some("25"));
        assert_eq!(parsed.path(&["settings", "dynamicContrast"]).and_then(JsonValue::as_str), Some("off"));
        assert_eq!(parsed.path(&["settings", "energySaving"]).and_then(JsonValue::as_str), Some("off"));
        assert_eq!(parsed.path(&["settings", "localDimming"]).and_then(JsonValue::as_str), Some("off"));
        assert_eq!(parsed.path(&["settings", "motionEyeCare"]).and_then(JsonValue::as_str), Some("off"));
    }

    #[test]
    fn sleep_payload_brightness_cap_clamps_without_increasing_low_backlight() {
        let mut saved = SavedTvPicture::default();
        saved.values.insert("backlight".into(), "15".into());
        let cfg = SleepModeConfig {
            enabled: true,
            screen_filter: SleepScreenFilter::Off,
            volume_cap: 0,
            brightness_cap: 40,
            fixed_video_brightness: false,
        };
        let raw = build_sleep_picture_payload(&cfg, &saved);
        let parsed = JsonValue::parse(&raw).unwrap();
        assert_eq!(parsed.path(&["settings", "backlight"]).and_then(JsonValue::as_str), Some("15"));

        let restore = build_restore_picture_payload(&saved);
        let rparsed = JsonValue::parse(&restore).unwrap();
        assert_eq!(rparsed.path(&["settings", "backlight"]).and_then(JsonValue::as_str), Some("15"));
    }
}
