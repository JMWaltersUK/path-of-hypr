use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use thiserror::Error;
use wl_clipboard_rs::copy::{
    ClipboardType as CopyClipboardType, MimeType as CopyMimeType, Options as CopyOptions,
    Seat as CopySeat, Source,
};
use wl_clipboard_rs::paste::{ClipboardType, Error as PasteError, MimeType, Seat, get_contents};

use crate::config::ClipboardConfig;
use crate::ipc::{HyprlandClient, IpcError};

const SENTINEL_PREFIX: &str = "__path_of_hypr_sentinel_";
const SENTINEL_VERIFY_TIMEOUT: Duration = Duration::from_millis(60);
const SENTINEL_VERIFY_INTERVAL: Duration = Duration::from_millis(5);

static SENTINEL_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Error)]
pub enum ClipboardError {
    #[error("failed to read Wayland clipboard: {0}")]
    ReadFailed(String),
    #[error("failed to write Wayland clipboard sentinel: {0}")]
    WriteFailed(String),
    #[error("failed to dispatch copy shortcut to PoE 2: {0}")]
    ShortcutDispatch(#[from] IpcError),
    #[error("clipboard updated but did not contain Path of Exile 2 item text")]
    InvalidItemText,
    #[error("timed out waiting for Path of Exile 2 to update the clipboard")]
    Timeout,
}

pub fn next_sentinel_token() -> String {
    let seq = SENTINEL_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{SENTINEL_PREFIX}{}_{seq}__", std::process::id())
}

pub fn is_sentinel_token(text: &str) -> bool {
    text.trim().starts_with(SENTINEL_PREFIX)
}

pub fn is_valid_poe2_item_text(text: &str, valid_prefixes: &[String]) -> bool {
    let cleaned = text.trim_start_matches('\u{feff}');
    let Some(first_line) = cleaned
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
    else {
        return false;
    };

    valid_prefixes
        .iter()
        .any(|prefix| !prefix.is_empty() && first_line.starts_with(prefix.as_str()))
}

pub fn has_clipboard_updated(before: Option<&str>, current: Option<&str>) -> bool {
    let Some(current_text) = current else {
        return false;
    };
    if current_text.trim().is_empty() || is_sentinel_token(current_text) {
        return false;
    }
    before != Some(current_text)
}

pub fn read_clipboard_text() -> Result<Option<String>, ClipboardError> {
    match get_contents(ClipboardType::Regular, Seat::Unspecified, MimeType::Text) {
        Ok((mut pipe, _mime_type)) => {
            let mut contents = String::new();
            pipe.read_to_string(&mut contents)
                .map_err(|err| ClipboardError::ReadFailed(err.to_string()))?;
            Ok(Some(contents))
        }
        Err(PasteError::NoSeats | PasteError::ClipboardEmpty | PasteError::NoMimeType) => Ok(None),
        Err(err) => Err(ClipboardError::ReadFailed(err.to_string())),
    }
}

pub fn copy_text_to_clipboard(text: &str) -> Result<(), ClipboardError> {
    let mut opts = CopyOptions::new();
    opts.clipboard(CopyClipboardType::Regular);
    opts.seat(CopySeat::All);
    opts.copy(
        Source::Bytes(text.as_bytes().to_vec().into_boxed_slice()),
        CopyMimeType::Text,
    )
    .map_err(|err| ClipboardError::WriteFailed(err.to_string()))
}

fn write_clipboard_sentinel(sentinel: &str) -> Result<(), ClipboardError> {
    let mut opts = CopyOptions::new();
    opts.clipboard(CopyClipboardType::Regular);
    opts.seat(CopySeat::All);
    // Marks the sentinel with x-kde-passwordManagerHint=secret so clipboard history daemons ignore it.
    opts.sensitive(true);
    opts.copy(
        Source::Bytes(sentinel.as_bytes().to_vec().into_boxed_slice()),
        CopyMimeType::Text,
    )
    .map_err(|err| ClipboardError::WriteFailed(err.to_string()))
}

fn wait_for_sentinel_active(sentinel: &str) -> Result<bool, ClipboardError> {
    let deadline = Instant::now() + SENTINEL_VERIFY_TIMEOUT;
    loop {
        if read_clipboard_text()?.as_deref() == Some(sentinel) {
            return Ok(true);
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(false);
        }
        let remaining = deadline.saturating_duration_since(now);
        thread::sleep(SENTINEL_VERIFY_INTERVAL.min(remaining));
    }
}

pub fn capture_item_text(
    ipc: &HyprlandClient,
    window_address: &str,
    config: &ClipboardConfig,
) -> Result<String, ClipboardError> {
    let previous = read_clipboard_text()?;
    let sentinel = next_sentinel_token();
    write_clipboard_sentinel(&sentinel)?;

    let before = if wait_for_sentinel_active(&sentinel)? {
        Some(sentinel)
    } else {
        previous
    };

    // Give Hyprland/Wine a brief moment to release the trigger key before Ctrl+Alt+C.
    if config.pre_copy_delay_ms > 0 {
        thread::sleep(Duration::from_millis(config.pre_copy_delay_ms));
    }

    ipc.send_copy_shortcut(window_address)?;

    let start = Instant::now();
    let timeout = Duration::from_millis(config.poll_timeout_ms);
    let interval = Duration::from_millis(config.poll_interval_ms);
    let retry_after =
        (config.retry_after_ms > 0).then(|| Duration::from_millis(config.retry_after_ms));
    let deadline = start + timeout;
    let mut retried = false;

    // Avoid a t = 0ms read before PoE 2 has processed the dispatched copy shortcut.
    thread::sleep(interval.min(timeout));

    loop {
        let current = read_clipboard_text()?;
        if has_clipboard_updated(before.as_deref(), current.as_deref()) {
            let text = current.unwrap_or_default();
            if is_valid_poe2_item_text(&text, &config.valid_prefixes) {
                return Ok(text);
            }
            return Err(ClipboardError::InvalidItemText);
        }

        let now = Instant::now();
        if now >= deadline {
            return Err(ClipboardError::Timeout);
        }

        if !retried
            && let Some(retry_delay) = retry_after
            && now.duration_since(start) >= retry_delay
        {
            ipc.send_copy_shortcut(window_address)?;
            retried = true;
        }

        let remaining = deadline.saturating_duration_since(now);
        thread::sleep(interval.min(remaining));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_prefixes() -> Vec<String> {
        vec!["Item Class:".to_string(), "Rarity:".to_string()]
    }

    #[test]
    fn accepts_poe2_item_class_and_rarity_headers() {
        let prefixes = default_prefixes();

        let poe2_item = "Item Class: Martial Weapons\nRarity: Rare\nDoom Reaver\nExpert Dualstring Bow";
        assert!(is_valid_poe2_item_text(poe2_item, &prefixes));

        let legacy_rarity = "\u{feff}\n  Rarity: Unique\nHeadhunter\nHeavy Belt";
        assert!(is_valid_poe2_item_text(legacy_rarity, &prefixes));
    }

    #[test]
    fn rejects_non_item_or_empty_clipboard_text() {
        let prefixes = default_prefixes();

        assert!(!is_valid_poe2_item_text("", &prefixes));
        assert!(!is_valid_poe2_item_text("   \n\t ", &prefixes));
        assert!(!is_valid_poe2_item_text("https://pathofexile.com/trade2", &prefixes));
        assert!(!is_valid_poe2_item_text("Some random chat message", &prefixes));
    }

    #[test]
    fn detects_clipboard_updates_accurately() {
        assert!(!has_clipboard_updated(None, None));
        assert!(!has_clipboard_updated(None, Some("   ")));
        assert!(!has_clipboard_updated(Some("abc"), Some("abc")));
        assert!(has_clipboard_updated(None, Some("Item Class: Rings")));
        assert!(has_clipboard_updated(
            Some("old text"),
            Some("Item Class: Rings")
        ));
    }

    #[test]
    fn generates_unique_sentinels_and_ignores_them_as_updates() {
        let first = next_sentinel_token();
        let second = next_sentinel_token();
        assert_ne!(first, second);
        assert!(is_sentinel_token(&first));
        assert!(is_sentinel_token(&second));
        assert!(!is_sentinel_token("Item Class: Belts"));

        assert!(!has_clipboard_updated(Some(&first), Some(&first)));
        assert!(!has_clipboard_updated(None, Some(&first)));
        assert!(!has_clipboard_updated(Some("old item"), Some(&second)));
        assert!(has_clipboard_updated(Some(&first), Some("Item Class: Belts")));
    }
}
