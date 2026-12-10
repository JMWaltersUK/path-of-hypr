use std::env;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

const CONFIG_DIR_NAME: &str = "path-of-hypr";
const CONFIG_FILE_NAME: &str = "config.toml";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config file {path}: {source}")]
    ReadFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to write config file {path}: {source}")]
    WriteFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("unable to determine config file path (XDG_CONFIG_HOME and HOME are unset)")]
    MissingConfigPath,
    #[error("failed to parse TOML config: {0}")]
    ParseToml(#[from] toml::de::Error),
    #[error("failed to serialize TOML config: {0}")]
    SerializeToml(#[from] toml::ser::Error),
    #[error("invalid configuration value for {field}: {reason}")]
    InvalidValue { field: &'static str, reason: String },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    pub application: ApplicationConfig,
    pub hyprland: HyprlandConfig,
    pub clipboard: ClipboardConfig,
    pub overlay: OverlayConfig,
    pub toast: ToastConfig,
    pub trade: TradeConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ApplicationConfig {
    pub app_id: String,
    pub overlay_namespace: String,
    pub toast_namespace: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HyprlandConfig {
    pub target_window_classes: Vec<String>,
    pub socket_timeout_ms: u64,
    pub trigger_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ClipboardConfig {
    pub pre_copy_delay_ms: u64,
    pub retry_after_ms: u64,
    pub poll_timeout_ms: u64,
    pub poll_interval_ms: u64,
    pub valid_prefixes: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum HoldModifier {
    #[default]
    Ctrl,
    Alt,
    Shift,
    Super,
    None,
}

impl HoldModifier {
    pub const ALL: [Self; 5] = [
        Self::Ctrl,
        Self::Alt,
        Self::Shift,
        Self::Super,
        Self::None,
    ];

    pub const LABELS: [&'static str; 5] = ["Ctrl", "Alt", "Shift", "Super", "None"];

    pub fn index(self) -> u32 {
        match self {
            Self::Ctrl => 0,
            Self::Alt => 1,
            Self::Shift => 2,
            Self::Super => 3,
            Self::None => 4,
        }
    }

    pub fn from_index(index: u32) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or(Self::Ctrl)
    }

    pub fn as_hyprland_mod(self) -> Option<&'static str> {
        match self {
            Self::Ctrl => Some("CTRL"),
            Self::Alt => Some("ALT"),
            Self::Shift => Some("SHIFT"),
            Self::Super => Some("SUPER"),
            Self::None => None,
        }
    }

    pub fn display_label(self) -> Option<&'static str> {
        match self {
            Self::Ctrl => Some("Ctrl"),
            Self::Alt => Some("Alt"),
            Self::Shift => Some("Shift"),
            Self::Super => Some("Super"),
            Self::None => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct OverlayConfig {
    pub width_percent: u8,
    pub height_percent: u8,
    pub fallback_width: i32,
    pub fallback_height: i32,
    pub margin_px: i32,
    pub deadzone_px: i32,
    pub hold_modifier: HoldModifier,
    pub title: String,
    pub close_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ToastConfig {
    pub width: i32,
    pub top_margin_px: i32,
    pub duration_ms: u64,
    pub capture_failed_message: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum TradeStatus {
    #[default]
    Available,
    Securable,
    OnlineLeague,
    Online,
    Any,
}

impl TradeStatus {
    pub const ALL: [Self; 5] = [
        Self::Available,
        Self::Securable,
        Self::OnlineLeague,
        Self::Online,
        Self::Any,
    ];

    pub const LABELS: [&'static str; 5] = [
        "Instant Buyout & In Person",
        "Instant Buyout Only",
        "In Person (Online in League)",
        "In Person (Online)",
        "Any",
    ];

    pub fn api_option(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Securable => "securable",
            Self::OnlineLeague => "onlineleague",
            Self::Online => "online",
            Self::Any => "any",
        }
    }

    pub fn index(self) -> u32 {
        match self {
            Self::Available => 0,
            Self::Securable => 1,
            Self::OnlineLeague => 2,
            Self::Online => 3,
            Self::Any => 4,
        }
    }

    pub fn from_index(index: u32) -> Self {
        Self::ALL
            .get(index as usize)
            .copied()
            .unwrap_or(Self::Available)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RangeMode {
    #[default]
    Tier,
    Percent,
    MinOnly,
    Exact,
}

impl RangeMode {
    pub const ALL: [Self; 4] = [Self::Tier, Self::Percent, Self::MinOnly, Self::Exact];

    pub const LABELS: [&'static str; 4] = [
        "Tier range",
        "Percent of roll (min only)",
        "Tier minimum (min only)",
        "Exact roll",
    ];

    pub fn index(self) -> u32 {
        match self {
            Self::Tier => 0,
            Self::Percent => 1,
            Self::MinOnly => 2,
            Self::Exact => 3,
        }
    }

    pub fn from_index(index: u32) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or(Self::Tier)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeSettings {
    pub mode: RangeMode,
    pub percent: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TradeConfig {
    pub league: String,
    pub user_agent: String,
    pub request_timeout_ms: u64,
    pub max_listings: usize,
    pub status: TradeStatus,
    pub default_range: RangeMode,
    pub default_range_percent: u8,
    pub preload_icons: bool,
}

impl TradeConfig {
    pub fn range_settings(&self) -> RangeSettings {
        RangeSettings {
            mode: self.default_range,
            percent: self.default_range_percent,
        }
    }
}

impl Default for ApplicationConfig {
    fn default() -> Self {
        Self {
            app_id: "dev.pathofhypr.path-of-hypr".to_string(),
            overlay_namespace: "path-of-hypr".to_string(),
            toast_namespace: "path-of-hypr-toast".to_string(),
        }
    }
}

impl Default for HyprlandConfig {
    fn default() -> Self {
        Self {
            target_window_classes: vec![
                "steam_app_2694490".to_string(),
                "pathofexile".to_string(),
            ],
            socket_timeout_ms: 500,
            trigger_key: "D".to_string(),
        }
    }
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            pre_copy_delay_ms: 65,
            retry_after_ms: 180,
            poll_timeout_ms: 450,
            poll_interval_ms: 25,
            valid_prefixes: vec!["Item Class:".to_string(), "Rarity:".to_string()],
        }
    }
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            width_percent: 60,
            height_percent: 80,
            fallback_width: 640,
            fallback_height: 640,
            margin_px: 16,
            deadzone_px: 48,
            hold_modifier: HoldModifier::Ctrl,
            title: "Path of Exile 2 - Item Capture".to_string(),
            close_hint: "Esc to close".to_string(),
        }
    }
}

impl Default for ToastConfig {
    fn default() -> Self {
        Self {
            width: 420,
            top_margin_px: 48,
            duration_ms: 2600,
            capture_failed_message:
                "No Path of Exile 2 item copied. Hover over an item and press {hotkey} again."
                    .to_string(),
        }
    }
}

impl Default for TradeConfig {
    fn default() -> Self {
        Self {
            league: String::new(),
            user_agent: "path-of-hypr/0.1.0 (Hyprland PoE 2 Overlay)".to_string(),
            request_timeout_ms: 10_000,
            max_listings: 10,
            status: TradeStatus::Available,
            default_range: RangeMode::Tier,
            default_range_percent: 90,
            preload_icons: false,
        }
    }
}

impl Config {
    pub fn format_trigger_hotkey(&self) -> String {
        let key = self.hyprland.trigger_key.trim();
        match self.overlay.hold_modifier.display_label() {
            Some(mod_label) => format!("{mod_label}+{key}"),
            None => key.to_string(),
        }
    }

    pub fn resolve_capture_failed_message(&self) -> String {
        let hotkey = self.format_trigger_hotkey();
        let raw = self.toast.capture_failed_message.trim();
        let is_legacy_default = raw.is_empty()
            || raw == "No Path of Exile 2 item copied. Hover over an item and press Ctrl+H again."
            || raw == "No Path of Exile 2 item copied. Hover over an item and press Ctrl+D again.";
        if is_legacy_default {
            return format!(
                "No Path of Exile 2 item copied. Hover over an item and press {hotkey} again."
            );
        }
        raw.replace("{hotkey}", &hotkey)
    }

    pub fn default_path() -> Option<PathBuf> {
        if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return Some(
                PathBuf::from(xdg)
                    .join(CONFIG_DIR_NAME)
                    .join(CONFIG_FILE_NAME),
            );
        }

        env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join(".config")
                    .join(CONFIG_DIR_NAME)
                    .join(CONFIG_FILE_NAME)
            })
    }

    pub fn load() -> Result<Self, ConfigError> {
        let Some(path) = Self::default_path() else {
            let defaults = Self::default();
            defaults.validate()?;
            return Ok(defaults);
        };

        if !path.exists() {
            let defaults = Self::default();
            defaults.validate()?;
            return Ok(defaults);
        }

        let raw = fs::read_to_string(&path).map_err(|source| ConfigError::ReadFile {
            path: path.clone(),
            source,
        })?;
        Self::from_toml_str(&raw)
    }

    pub fn from_toml_str(raw: &str) -> Result<Self, ConfigError> {
        let config: Self = toml::from_str(raw)?;
        config.validate()?;
        Ok(config)
    }

    pub fn save(&self) -> Result<PathBuf, ConfigError> {
        self.validate()?;
        let path = Self::default_path().ok_or(ConfigError::MissingConfigPath)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| ConfigError::WriteFile {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let serialized = toml::to_string_pretty(self)?;
        fs::write(&path, serialized).map_err(|source| ConfigError::WriteFile {
            path: path.clone(),
            source,
        })?;
        Ok(path)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.application.app_id.trim().is_empty() {
            return Err(ConfigError::InvalidValue {
                field: "application.app_id",
                reason: "must not be empty".to_string(),
            });
        }
        if self.application.overlay_namespace.trim().is_empty() {
            return Err(ConfigError::InvalidValue {
                field: "application.overlay_namespace",
                reason: "must not be empty".to_string(),
            });
        }
        if self.application.toast_namespace.trim().is_empty() {
            return Err(ConfigError::InvalidValue {
                field: "application.toast_namespace",
                reason: "must not be empty".to_string(),
            });
        }
        if self.hyprland.target_window_classes.is_empty()
            || self
                .hyprland
                .target_window_classes
                .iter()
                .all(|class_name| class_name.trim().is_empty())
        {
            return Err(ConfigError::InvalidValue {
                field: "hyprland.target_window_classes",
                reason: "must contain at least one non-empty window class".to_string(),
            });
        }
        if self.hyprland.socket_timeout_ms == 0 {
            return Err(ConfigError::InvalidValue {
                field: "hyprland.socket_timeout_ms",
                reason: "must be greater than 0".to_string(),
            });
        }
        if self.hyprland.trigger_key.trim().is_empty() {
            return Err(ConfigError::InvalidValue {
                field: "hyprland.trigger_key",
                reason: "must not be empty".to_string(),
            });
        }
        if self.clipboard.poll_timeout_ms == 0 {
            return Err(ConfigError::InvalidValue {
                field: "clipboard.poll_timeout_ms",
                reason: "must be greater than 0".to_string(),
            });
        }
        if self.clipboard.poll_interval_ms == 0 {
            return Err(ConfigError::InvalidValue {
                field: "clipboard.poll_interval_ms",
                reason: "must be greater than 0".to_string(),
            });
        }
        if self.clipboard.poll_interval_ms > self.clipboard.poll_timeout_ms {
            return Err(ConfigError::InvalidValue {
                field: "clipboard.poll_interval_ms",
                reason: "must not exceed clipboard.poll_timeout_ms".to_string(),
            });
        }
        if self.clipboard.retry_after_ms > self.clipboard.poll_timeout_ms {
            return Err(ConfigError::InvalidValue {
                field: "clipboard.retry_after_ms",
                reason: "must not exceed clipboard.poll_timeout_ms".to_string(),
            });
        }
        if self.clipboard.valid_prefixes.is_empty()
            || self
                .clipboard
                .valid_prefixes
                .iter()
                .all(|prefix| prefix.trim().is_empty())
        {
            return Err(ConfigError::InvalidValue {
                field: "clipboard.valid_prefixes",
                reason: "must contain at least one non-empty prefix".to_string(),
            });
        }
        if self.overlay.width_percent > 100 {
            return Err(ConfigError::InvalidValue {
                field: "overlay.width_percent",
                reason: "must be between 0 and 100".to_string(),
            });
        }
        if self.overlay.height_percent > 100 {
            return Err(ConfigError::InvalidValue {
                field: "overlay.height_percent",
                reason: "must be between 0 and 100".to_string(),
            });
        }
        if self.overlay.fallback_width <= 0 {
            return Err(ConfigError::InvalidValue {
                field: "overlay.fallback_width",
                reason: "must be positive".to_string(),
            });
        }
        if self.overlay.fallback_height <= 0 {
            return Err(ConfigError::InvalidValue {
                field: "overlay.fallback_height",
                reason: "must be positive".to_string(),
            });
        }
        if self.overlay.margin_px < 0 {
            return Err(ConfigError::InvalidValue {
                field: "overlay.margin_px",
                reason: "must be non-negative".to_string(),
            });
        }
        if self.toast.width <= 0 {
            return Err(ConfigError::InvalidValue {
                field: "toast.width",
                reason: "must be positive".to_string(),
            });
        }
        if self.toast.top_margin_px < 0 {
            return Err(ConfigError::InvalidValue {
                field: "toast.top_margin_px",
                reason: "must be non-negative".to_string(),
            });
        }
        if self.toast.duration_ms == 0 {
            return Err(ConfigError::InvalidValue {
                field: "toast.duration_ms",
                reason: "must be greater than 0".to_string(),
            });
        }
        if self.trade.request_timeout_ms == 0 {
            return Err(ConfigError::InvalidValue {
                field: "trade.request_timeout_ms",
                reason: "must be greater than 0".to_string(),
            });
        }
        if self.trade.max_listings == 0 || self.trade.max_listings > 10 {
            return Err(ConfigError::InvalidValue {
                field: "trade.max_listings",
                reason: "must be between 1 and 10".to_string(),
            });
        }
        if !(1..=100).contains(&self.trade.default_range_percent) {
            return Err(ConfigError::InvalidValue {
                field: "trade.default_range_percent",
                reason: "must be between 1 and 100".to_string(),
            });
        }
        if self.trade.user_agent.trim().is_empty() {
            return Err(ConfigError::InvalidValue {
                field: "trade.user_agent",
                reason: "must not be empty".to_string(),
            });
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        let cfg = Config::default();
        assert!(cfg.validate().is_ok());
        assert_eq!(
            cfg.hyprland.target_window_classes,
            vec!["steam_app_2694490", "pathofexile"]
        );
        assert_eq!(cfg.clipboard.valid_prefixes, vec!["Item Class:", "Rarity:"]);
    }

    #[test]
    fn partial_toml_overrides_preserve_defaults() {
        let raw = r#"
            [hyprland]
            target_window_classes = ["steam_app_2694490", "PathOfExileSteam.exe"]

            [clipboard]
            poll_timeout_ms = 600

            [overlay]
            hold_modifier = "alt"
        "#;

        let cfg = Config::from_toml_str(raw);
        assert!(cfg.is_ok());
        if let Ok(cfg) = cfg {
            assert_eq!(
                cfg.hyprland.target_window_classes,
                vec!["steam_app_2694490", "PathOfExileSteam.exe"]
            );
            assert_eq!(cfg.clipboard.poll_timeout_ms, 600);
            assert_eq!(cfg.clipboard.poll_interval_ms, 25);
            assert_eq!(cfg.overlay.width_percent, 60);
            assert_eq!(cfg.overlay.height_percent, 80);
            assert_eq!(cfg.overlay.fallback_width, 640);
            assert_eq!(cfg.overlay.fallback_height, 640);
            assert_eq!(cfg.overlay.hold_modifier, HoldModifier::Alt);
        }
    }

    #[test]
    fn validation_rejects_invalid_poll_window_and_empty_classes() {
        let bad_interval = r#"
            [clipboard]
            poll_timeout_ms = 50
            poll_interval_ms = 100
        "#;
        assert!(matches!(
            Config::from_toml_str(bad_interval),
            Err(ConfigError::InvalidValue {
                field: "clipboard.poll_interval_ms",
                ..
            })
        ));

        let empty_classes = r#"
            [hyprland]
            target_window_classes = []
        "#;
        assert!(matches!(
            Config::from_toml_str(empty_classes),
            Err(ConfigError::InvalidValue {
                field: "hyprland.target_window_classes",
                ..
            })
        ));
    }

    #[test]
    fn resolves_capture_failed_message_with_active_hotkey() {
        let mut cfg = Config::default();
        cfg.overlay.hold_modifier = HoldModifier::Alt;
        cfg.hyprland.trigger_key = "D".to_string();
        assert_eq!(
            cfg.resolve_capture_failed_message(),
            "No Path of Exile 2 item copied. Hover over an item and press Alt+D again."
        );

        cfg.toast.capture_failed_message =
            "No Path of Exile 2 item copied. Hover over an item and press Ctrl+H again."
                .to_string();
        cfg.overlay.hold_modifier = HoldModifier::Ctrl;
        cfg.hyprland.trigger_key = "F".to_string();
        assert_eq!(
            cfg.resolve_capture_failed_message(),
            "No Path of Exile 2 item copied. Hover over an item and press Ctrl+F again."
        );
    }
}
