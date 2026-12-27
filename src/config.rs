use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Edge {
    Left,
    Right,
    Top,
}

impl Edge {
    pub fn is_vertical(self) -> bool {
        matches!(self, Edge::Left | Edge::Right)
    }

    pub fn name(self) -> &'static str {
        match self {
            Edge::Left => "left",
            Edge::Right => "right",
            Edge::Top => "top",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Volume,
    Brightness,
    Scrub,
    VirtualDesktop,
    AltTab,
    Scroll,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrubMode {
    Arrows,
    JL,
    MediaTrack,
    HScroll,
}

impl Default for ScrubMode {
    fn default() -> Self {
        Self::Arrows
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub enabled: bool,
    pub corner_deadzone: f32,
    pub activation_threshold: f32,
    pub suppress_cursor: bool,
    pub safety_timeout_ms: u64,
    pub brightness_osd: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            corner_deadzone: 0.06,
            activation_threshold: 0.018,
            suppress_cursor: true,
            safety_timeout_ms: 400,
            brightness_osd: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EdgeConfig {
    pub enabled: bool,
    pub zone_size: f32,
    pub action: ActionKind,
    pub step_size: f32,
    pub invert: bool,
    pub brightness_step: i32,
    pub scrub_mode: ScrubMode,
}

impl Default for EdgeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            zone_size: 0.10,
            action: ActionKind::None,
            step_size: 0.03,
            invert: false,
            brightness_step: 5,
            scrub_mode: ScrubMode::Arrows,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EdgesConfig {
    pub right: EdgeConfig,
    pub left: EdgeConfig,
    pub top: EdgeConfig,
}

impl Default for EdgesConfig {
    fn default() -> Self {
        Self {
            right: EdgeConfig {
                enabled: true,
                zone_size: 0.10,
                action: ActionKind::Volume,
                step_size: 0.025,
                invert: false,
                brightness_step: 5,
                scrub_mode: ScrubMode::Arrows,
            },
            left: EdgeConfig {
                enabled: true,
                zone_size: 0.10,
                action: ActionKind::Brightness,
                step_size: 0.03,
                invert: false,
                brightness_step: 5,
                scrub_mode: ScrubMode::Arrows,
            },
            top: EdgeConfig {
                enabled: true,
                zone_size: 0.12,
                action: ActionKind::Scrub,
                step_size: 0.045,
                invert: false,
                brightness_step: 5,
                scrub_mode: ScrubMode::Arrows,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub edges: EdgesConfig,
}

impl Config {
    pub fn edge(&self, edge: Edge) -> &EdgeConfig {
        match edge {
            Edge::Left => &self.edges.left,
            Edge::Right => &self.edges.right,
            Edge::Top => &self.edges.top,
        }
    }

    pub fn config_path() -> PathBuf {
        // Place config.toml next to the executable (or in current working directory if running via cargo)
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let candidate = dir.join("config.toml");
                if candidate.exists() {
                    return candidate;
                }
                // When running from target/debug or target/release during dev, check workspace root
                if let Some(parent) = dir.parent().and_then(|p| p.parent()) {
                    if parent.join("Cargo.toml").exists() {
                        return parent.join("config.toml");
                    }
                }
                return candidate;
            }
        }
        PathBuf::from("config.toml")
    }

    pub fn load_or_create(path: &Path) -> Self {
        if !path.exists() {
            let _ = fs::write(path, DEFAULT_CONFIG_TOML);
            return Self::default();
        }
        match fs::read_to_string(path) {
            Ok(content) => toml::from_str(&content).unwrap_or_else(|err| {
                eprintln!("Failed to parse {}: {err}. Using defaults.", path.display());
                Self::default()
            }),
            Err(err) => {
                eprintln!("Failed to read {}: {err}. Using defaults.", path.display());
                Self::default()
            }
        }
    }
}

pub const DEFAULT_CONFIG_TOML: &str = r#"# Trackpad Edge Gestures Configuration
# Right-click the tray icon -> "Reload Config" after saving to apply changes live.

[general]
# Start with edge gestures enabled
enabled = true
# Ignore small corner regions so adjacent edges don't conflict (0.0 - 0.25)
corner_deadzone = 0.06
# Minimum slide distance along the edge before locking into gesture mode (0.005 - 0.10)
activation_threshold = 0.018
# Freeze mouse cursor while sliding along an edge
suppress_cursor = true
# Safety timeout (ms) to release cursor lock if no touchpad packets arrive
safety_timeout_ms = 400
# Show native Windows 11-style brightness OSD overlay when adjusting brightness
brightness_osd = true

[edges.right]
enabled = true
# Width of right edge zone (0.10 = rightmost 10% of trackpad)
zone_size = 0.10
# Actions: "volume", "brightness", "scrub", "virtual_desktop", "alt_tab", "scroll", "none"
action = "volume"
# Smaller step_size = more sensitive (0.025 ≈ 40 steps full height)
step_size = 0.025
# Slide up = increase; set true to invert
invert = false

[edges.left]
enabled = true
zone_size = 0.10
action = "brightness"
step_size = 0.03
invert = false
# Percentage change per brightness step (1 - 20)
brightness_step = 5

[edges.top]
enabled = true
zone_size = 0.12
action = "scrub"
step_size = 0.045
invert = false
# Scrub modes: "arrows" (Left/Right), "j_l" (YouTube 10s), "media_track", "hscroll"
scrub_mode = "arrows"
"#;
