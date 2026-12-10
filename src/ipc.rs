use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

use crate::config::{HoldModifier, HyprlandConfig};

const HYPR_DIR_NAME: &str = "hypr";
const HYPR_SOCKET_NAME: &str = ".socket.sock";
const HYPR_EVENT_SOCKET_NAME: &str = ".socket2.sock";
const ACTIVE_WINDOW_QUERY: &str = "j/activewindow";
const RELOAD_COMMAND: &str = "reload";
const DISPATCH_OK_RESPONSE: &str = "ok";
const HYPR_MODULE_SUBPATH: &str = "hypr/config/path-of-hypr.lua";

// Explicit key-state sequence ensures XWayland/Wine sees real Control_L and Alt_L press/release
// events regardless of which modifier the user bound to trigger the overlay.
// Release events use empty mods so X11/Wine never drops the key-up under a stale modifier mask.
const COPY_KEY_SEQUENCE: [(&str, &str, &str); 6] = [
    ("", "Control_L", "down"),
    ("CTRL", "Alt_L", "down"),
    ("CTRL ALT", "c", "down"),
    ("CTRL ALT", "c", "up"),
    ("", "Alt_L", "up"),
    ("", "Control_L", "up"),
];

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("missing or empty environment variable {var}")]
    MissingEnvVar { var: &'static str },
    #[error("failed to connect to Hyprland socket {path}: {source}")]
    SocketConnect {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Hyprland socket I/O failed for command '{command}': {source}")]
    SocketIo {
        command: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse Hyprland activewindow JSON: {0}")]
    InvalidJson(#[from] serde_json::Error),
    #[error("Hyprland dispatch rejected command with response: {response}")]
    DispatchFailed { response: String },
    #[error("failed to update Hyprland Lua config {path}: {source}")]
    LuaConfigIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ActiveWindow {
    pub address: String,
    pub class: String,
    pub title: String,
    pub size: [i32; 2],
    pub fullscreen: i32,
    pub fullscreen_client: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowGuardOutcome {
    Allowed(ActiveWindow),
    NotTargetWindow,
}

#[derive(Debug, Clone)]
pub struct HyprlandClient {
    socket_path: PathBuf,
    timeout: Duration,
}

impl HyprlandClient {
    pub fn from_env(config: &HyprlandConfig) -> Result<Self, IpcError> {
        let runtime_dir =
            env::var("XDG_RUNTIME_DIR").map_err(|_| IpcError::MissingEnvVar {
                var: "XDG_RUNTIME_DIR",
            })?;
        if runtime_dir.trim().is_empty() {
            return Err(IpcError::MissingEnvVar {
                var: "XDG_RUNTIME_DIR",
            });
        }

        let instance_sig =
            env::var("HYPRLAND_INSTANCE_SIGNATURE").map_err(|_| IpcError::MissingEnvVar {
                var: "HYPRLAND_INSTANCE_SIGNATURE",
            })?;
        if instance_sig.trim().is_empty() {
            return Err(IpcError::MissingEnvVar {
                var: "HYPRLAND_INSTANCE_SIGNATURE",
            });
        }

        let socket_path = PathBuf::from(runtime_dir)
            .join(HYPR_DIR_NAME)
            .join(instance_sig)
            .join(HYPR_SOCKET_NAME);

        Ok(Self {
            socket_path,
            timeout: Duration::from_millis(config.socket_timeout_ms),
        })
    }

    pub fn query_active_window(&self) -> Result<Option<ActiveWindow>, IpcError> {
        let raw_json = send_socket_command(&self.socket_path, ACTIVE_WINDOW_QUERY, self.timeout)?;
        parse_active_window(&raw_json)
    }

    pub fn send_copy_shortcut(&self, window_address: &str) -> Result<(), IpcError> {
        for (idx, (mods, key, state)) in COPY_KEY_SEQUENCE.iter().enumerate() {
            // Brief pause before releasing modifiers so Wine processes Ctrl+Alt+C first.
            if idx == 4 {
                std::thread::sleep(Duration::from_millis(10));
            }
            let command = format_send_key_state_command(mods, key, state, window_address);
            let response = send_socket_command(&self.socket_path, &command, self.timeout)?;
            let trimmed = response.trim();
            if trimmed != DISPATCH_OK_RESPONSE {
                return Err(IpcError::DispatchFailed {
                    response: trimmed.to_string(),
                });
            }
        }
        Ok(())
    }

    pub fn release_modifier(
        &self,
        modifier: HoldModifier,
        window_address: &str,
    ) -> Result<(), IpcError> {
        for key in modifier_release_keys(modifier) {
            let command = format_send_key_state_command("", key, "up", window_address);
            let response = send_socket_command(&self.socket_path, &command, self.timeout)?;
            let trimmed = response.trim();
            if trimmed != DISPATCH_OK_RESPONSE {
                return Err(IpcError::DispatchFailed {
                    response: trimmed.to_string(),
                });
            }
        }
        Ok(())
    }

    pub fn reload(&self) -> Result<(), IpcError> {
        let response = send_socket_command(&self.socket_path, RELOAD_COMMAND, self.timeout)?;
        let trimmed = response.trim();
        if trimmed == DISPATCH_OK_RESPONSE {
            Ok(())
        } else {
            Err(IpcError::DispatchFailed {
                response: trimmed.to_string(),
            })
        }
    }
}

pub fn event_socket_path_from_env() -> Result<PathBuf, IpcError> {
    let runtime_dir = env::var("XDG_RUNTIME_DIR").map_err(|_| IpcError::MissingEnvVar {
        var: "XDG_RUNTIME_DIR",
    })?;
    if runtime_dir.trim().is_empty() {
        return Err(IpcError::MissingEnvVar {
            var: "XDG_RUNTIME_DIR",
        });
    }

    let instance_sig =
        env::var("HYPRLAND_INSTANCE_SIGNATURE").map_err(|_| IpcError::MissingEnvVar {
            var: "HYPRLAND_INSTANCE_SIGNATURE",
        })?;
    if instance_sig.trim().is_empty() {
        return Err(IpcError::MissingEnvVar {
            var: "HYPRLAND_INSTANCE_SIGNATURE",
        });
    }

    Ok(PathBuf::from(runtime_dir)
        .join(HYPR_DIR_NAME)
        .join(instance_sig)
        .join(HYPR_EVENT_SOCKET_NAME))
}

pub fn is_workspace_change_event(line: &str) -> bool {
    line.starts_with("workspace>>")
        || line.starts_with("workspacev2>>")
        || line.starts_with("activespecial>>")
        || line.starts_with("activespecialv2>>")
        || line.starts_with("focusedmon>>")
        || line.starts_with("focusedmonv2>>")
}

pub fn parse_active_window(raw_json: &str) -> Result<Option<ActiveWindow>, IpcError> {
    let window: ActiveWindow = serde_json::from_str(raw_json)?;
    // Hyprland returns `{}` when no window currently has focus.
    if window.address.is_empty() && window.class.is_empty() {
        return Ok(None);
    }
    Ok(Some(window))
}

pub fn evaluate_window_guard(
    window: Option<ActiveWindow>,
    config: &HyprlandConfig,
) -> WindowGuardOutcome {
    let Some(window) = window else {
        return WindowGuardOutcome::NotTargetWindow;
    };

    let is_target_class = config
        .target_window_classes
        .iter()
        .any(|target| window.class.eq_ignore_ascii_case(target.trim()));

    if !is_target_class {
        return WindowGuardOutcome::NotTargetWindow;
    }

    WindowGuardOutcome::Allowed(window)
}

fn escape_lua_string(value: &str) -> String {
    value.trim().replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn compute_overlay_dimensions(
    window_size: [i32; 2],
    width_percent: u8,
    height_percent: u8,
    fallback_width: i32,
    fallback_height: i32,
) -> (i32, i32) {
    const MIN_OVERLAY_WIDTH: i32 = 480;
    const MIN_OVERLAY_HEIGHT: i32 = 420;

    let width = if window_size[0] > 0 && width_percent > 0 {
        let scaled = ((window_size[0] as f64) * (width_percent as f64 / 100.0)).round() as i32;
        scaled.clamp(MIN_OVERLAY_WIDTH.min(window_size[0]), window_size[0])
    } else {
        fallback_width
    };

    let height = if window_size[1] > 0 && height_percent > 0 {
        let scaled = ((window_size[1] as f64) * (height_percent as f64 / 100.0)).round() as i32;
        scaled.clamp(MIN_OVERLAY_HEIGHT.min(window_size[1]), window_size[1])
    } else {
        fallback_height
    };

    (width, height)
}

pub fn format_hyprland_bind(modifier: HoldModifier, trigger_key: &str) -> String {
    let key = trigger_key.trim();
    match modifier.as_hyprland_mod() {
        Some(mod_name) => format!("{mod_name} + {key}"),
        None => key.to_string(),
    }
}

pub fn update_lua_trigger_bind(
    lua_content: &str,
    modifier: HoldModifier,
    trigger_key: &str,
) -> Option<String> {
    let new_bind = format_hyprland_bind(modifier, trigger_key);
    let mut updated = false;
    let mut out_lines = Vec::new();

    for line in lua_content.lines() {
        if !updated && line.contains("hl.bind(") && line.contains("--trigger") {
            if let Some(replaced) = replace_first_quoted_arg(line, &new_bind) {
                out_lines.push(replaced);
                updated = true;
                continue;
            }
        }
        out_lines.push(line.to_string());
    }

    if !updated {
        return None;
    }

    let mut result = out_lines.join("\n");
    if lua_content.ends_with('\n') {
        result.push('\n');
    }
    Some(result)
}

fn replace_first_quoted_arg(line: &str, replacement: &str) -> Option<String> {
    let bind_idx = line.find("hl.bind(")?;
    let after_bind = &line[bind_idx..];
    let open_rel = after_bind.find('"')?;
    let open_idx = bind_idx + open_rel;
    let rest = &line[open_idx + 1..];
    let close_rel = rest.find('"')?;
    let close_idx = open_idx + 1 + close_rel;

    let mut out = String::with_capacity(line.len() + replacement.len());
    out.push_str(&line[..=open_idx]);
    out.push_str(&escape_lua_string(replacement));
    out.push_str(&line[close_idx..]);
    Some(out)
}

pub fn hyprland_module_lua_path() -> Option<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join(HYPR_MODULE_SUBPATH));
    }
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".config").join(HYPR_MODULE_SUBPATH))
}

pub fn update_hyprland_lua_bind(
    modifier: HoldModifier,
    trigger_key: &str,
) -> Result<bool, IpcError> {
    let Some(path) = hyprland_module_lua_path() else {
        return Ok(false);
    };
    if !path.exists() {
        return Ok(false);
    }

    let original = fs::read_to_string(&path).map_err(|source| IpcError::LuaConfigIo {
        path: path.clone(),
        source,
    })?;
    let Some(updated) = update_lua_trigger_bind(&original, modifier, trigger_key) else {
        return Ok(false);
    };
    if updated == original {
        return Ok(false);
    }

    fs::write(&path, updated).map_err(|source| IpcError::LuaConfigIo { path, source })?;
    Ok(true)
}

pub fn modifier_release_keys(modifier: HoldModifier) -> &'static [&'static str] {
    match modifier {
        HoldModifier::Ctrl => &["Alt_L", "Control_L", "Control_R"],
        HoldModifier::Alt => &["Control_L", "Alt_L", "Alt_R"],
        HoldModifier::Shift => &["Alt_L", "Control_L", "Shift_L", "Shift_R"],
        HoldModifier::Super => &["Alt_L", "Control_L", "Super_L", "Super_R"],
        HoldModifier::None => &["Alt_L", "Control_L"],
    }
}

pub fn format_send_key_state_command(
    mods: &str,
    key: &str,
    state: &str,
    window_address: &str,
) -> String {
    // Hyprland 0.55+ evaluates `dispatch ...` IPC commands as `hl.dispatch(...)` Lua code.
    format!(
        "dispatch hl.dsp.send_key_state({{ mods = \"{}\", key = \"{}\", state = \"{}\", window = \"address:{}\" }})",
        escape_lua_string(mods),
        escape_lua_string(key),
        escape_lua_string(state),
        escape_lua_string(window_address)
    )
}

fn send_socket_command(
    socket_path: &Path,
    command: &str,
    timeout: Duration,
) -> Result<String, IpcError> {
    // Hyprland closes .socket.sock after one request/response pair, so open and drop per call.
    let mut stream = UnixStream::connect(socket_path).map_err(|source| IpcError::SocketConnect {
        path: socket_path.to_path_buf(),
        source,
    })?;

    stream
        .set_read_timeout(Some(timeout))
        .map_err(|source| IpcError::SocketIo {
            command: command.to_string(),
            source,
        })?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|source| IpcError::SocketIo {
            command: command.to_string(),
            source,
        })?;

    stream
        .write_all(command.as_bytes())
        .map_err(|source| IpcError::SocketIo {
            command: command.to_string(),
            source,
        })?;
    stream.flush().map_err(|source| IpcError::SocketIo {
        command: command.to_string(),
        source,
    })?;
    stream
        .shutdown(Shutdown::Write)
        .map_err(|source| IpcError::SocketIo {
            command: command.to_string(),
            source,
        })?;

    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|source| IpcError::SocketIo {
            command: command.to_string(),
            source,
        })?;

    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steam_poe2_window_and_allows_windowed_or_borderless() {
        let cfg = HyprlandConfig::default();

        let windowed_json = r#"{
            "address": "0x55b73d7be770",
            "class": "steam_app_2694490",
            "title": "Path of Exile 2",
            "fullscreen": 0,
            "fullscreenClient": 0
        }"#;
        let parsed = parse_active_window(windowed_json);
        assert!(parsed.is_ok());
        if let Ok(window) = parsed {
            assert!(matches!(
                evaluate_window_guard(window, &cfg),
                WindowGuardOutcome::Allowed(_)
            ));
        }

        let borderless_json = r#"{
            "address": "0x55b73d7be770",
            "class": "PathOfExile",
            "title": "Path of Exile 2",
            "fullscreen": 1,
            "fullscreenClient": 1
        }"#;
        let parsed_borderless = parse_active_window(borderless_json);
        assert!(parsed_borderless.is_ok());
        if let Ok(window) = parsed_borderless {
            assert!(matches!(
                evaluate_window_guard(window, &cfg),
                WindowGuardOutcome::Allowed(_)
            ));
        }
    }

    #[test]
    fn allows_target_window_regardless_of_fullscreen_state_and_rejects_others() {
        let cfg = HyprlandConfig::default();

        let fullscreen_json = r#"{
            "address": "0x55b73d7be770",
            "class": "steam_app_2694490",
            "title": "Path of Exile 2",
            "fullscreen": 2,
            "fullscreenClient": 2
        }"#;
        let parsed = parse_active_window(fullscreen_json);
        assert!(parsed.is_ok());
        if let Ok(window) = parsed {
            assert!(matches!(
                evaluate_window_guard(window, &cfg),
                WindowGuardOutcome::Allowed(_)
            ));
        }

        let terminal_json = r#"{
            "address": "0x1234",
            "class": "kitty",
            "title": "zsh",
            "fullscreen": 0,
            "fullscreenClient": 0
        }"#;
        let parsed_terminal = parse_active_window(terminal_json);
        assert!(parsed_terminal.is_ok());
        if let Ok(window) = parsed_terminal {
            assert_eq!(
                evaluate_window_guard(window, &cfg),
                WindowGuardOutcome::NotTargetWindow
            );
        }
    }

    #[test]
    fn handles_empty_activewindow_and_malformed_json() {
        let cfg = HyprlandConfig::default();

        let empty = parse_active_window("{}");
        assert!(matches!(empty, Ok(None)));
        if let Ok(window) = empty {
            assert_eq!(
                evaluate_window_guard(window, &cfg),
                WindowGuardOutcome::NotTargetWindow
            );
        }

        let malformed = parse_active_window("{not valid json");
        assert!(matches!(malformed, Err(IpcError::InvalidJson(_))));
    }

    #[test]
    fn formats_send_key_state_command_for_target_address() {
        assert_eq!(
            format_send_key_state_command("CTRL ALT", "c", "down", "0x55b73d7be770"),
            "dispatch hl.dsp.send_key_state({ mods = \"CTRL ALT\", key = \"c\", state = \"down\", window = \"address:0x55b73d7be770\" })"
        );
        assert_eq!(
            modifier_release_keys(HoldModifier::Ctrl),
            &["Alt_L", "Control_L", "Control_R"]
        );
        assert_eq!(
            modifier_release_keys(HoldModifier::None),
            &["Alt_L", "Control_L"]
        );
    }

    #[test]
    fn updates_lua_trigger_bind_without_touching_other_lines() {
        let lua = "local bin = \"/tmp/path-of-hypr\"\n\
                   hl.bind(\"CTRL + H\", hl.dsp.exec_cmd(bin .. \" --trigger\"))\n\
                   hl.layer_rule({ match = { namespace = \"^path-of-hypr$\" }, dim_around = true })\n";

        let updated = update_lua_trigger_bind(lua, HoldModifier::Alt, "D");
        assert!(updated.is_some());
        if let Some(updated) = updated {
            assert!(updated.contains("hl.bind(\"ALT + D\", hl.dsp.exec_cmd(bin .. \" --trigger\"))"));
            assert!(updated.contains("dim_around = true"));
        }

        let no_mod = update_lua_trigger_bind(lua, HoldModifier::None, "F6");
        assert!(no_mod.is_some());
        if let Some(no_mod) = no_mod {
            assert!(no_mod.contains("hl.bind(\"F6\", hl.dsp.exec_cmd(bin .. \" --trigger\"))"));
        }
    }

    #[test]
    fn computes_overlay_dimensions_as_percentages_with_fallback() {
        assert_eq!(
            compute_overlay_dimensions([2560, 1440], 50, 75, 640, 640),
            (1280, 1080)
        );
        assert_eq!(
            compute_overlay_dimensions([1920, 1080], 50, 75, 640, 640),
            (960, 810)
        );
        assert_eq!(
            compute_overlay_dimensions([0, 0], 50, 75, 640, 640),
            (640, 640)
        );
        assert_eq!(
            compute_overlay_dimensions([1920, 1080], 0, 0, 640, 640),
            (640, 640)
        );
    }

    #[test]
    fn detects_regular_and_special_workspace_change_events() {
        assert!(is_workspace_change_event("workspace>>2\n"));
        assert!(is_workspace_change_event("workspacev2>>2,2\n"));
        assert!(is_workspace_change_event("activespecial>>magic,DP-1\n"));
        assert!(is_workspace_change_event("activespecialv2>>-99,magic,DP-1\n"));
        assert!(is_workspace_change_event("focusedmon>>DP-2,3\n"));
        assert!(!is_workspace_change_event("activewindow>>steam_app_2694490,Path of Exile 2\n"));
    }
}
