mod clipboard;
mod config;
mod ipc;
mod item_view;
mod overlay;
mod parser;
mod pricing;
mod pseudo;
mod ranges;
mod rate_limit;
mod relative_time;
mod settings;
mod theme;
mod toast;
mod trade;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{Application, gio, glib};
use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

use crate::clipboard::capture_item_text;
use crate::config::{Config, HoldModifier, TradeStatus};
use crate::ipc::{
    HyprlandClient, WindowGuardOutcome, compute_overlay_dimensions, evaluate_window_guard,
    event_socket_path_from_env, format_hyprland_bind, is_workspace_change_event,
    update_hyprland_lua_bind,
};
use crate::overlay::PriceOverlay;
use crate::parser::{ItemRarity, ParsedItem, parse_poe2_item};
use crate::pricing::{format_price_summary, summarize_prices};
use crate::rate_limit::{RateLimiter, default_state_path};
use crate::settings::SettingsUpdate;
use crate::theme::load_css;
use crate::toast::ToastOverlay;
use crate::trade::{
    AffixFilter, BaseSearchFilters, CachedTradeMetadata, NinjaCurrencyResult, StatIndex,
    TradeClient, load_disk_icon_cache, load_metadata_cache, ninja_reference_query,
    resolve_exchange_id, save_disk_icon_cache, save_metadata_cache, static_icon_slug,
};

const LOG_FILE_NAME: &str = "path-of-hypr.log";

struct DaemonState {
    overlay: PriceOverlay,
    toast: ToastOverlay,
    config: Arc<RwLock<Config>>,
    trade_client: Arc<TradeClient>,
    rate_limiter: Arc<RateLimiter>,
    stat_index: Arc<RwLock<StatIndex>>,
    currency_icon_urls: Arc<RwLock<HashMap<String, String>>>,
    currency_names: Arc<RwLock<HashMap<String, String>>>,
    item_icon_cache: Arc<RwLock<HashMap<String, Vec<u8>>>>,
    active_icon_key: RefCell<Option<String>>,
    icon_fetches_in_flight: Arc<Mutex<HashSet<String>>>,
    _hold_guard: gio::ApplicationHoldGuard,
    trigger_in_flight: Arc<AtomicBool>,
    search_in_flight: Arc<AtomicBool>,
}

thread_local! {
    static UI_STATE: RefCell<Option<DaemonState>> = const { RefCell::new(None) };
}

enum CliCommand {
    Daemon,
    Trigger,
    Help,
    Invalid(String),
}

enum TriggerUiAction {
    ShowItem {
        item: ParsedItem,
        window_address: String,
        width_px: i32,
        height_px: i32,
    },
    ShowToast(String),
}

struct InFlightGuard(Arc<AtomicBool>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct IconFetchGuard {
    in_flight: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl Drop for IconFetchGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = self.in_flight.lock() {
            set.remove(&self.key);
        }
    }
}

#[derive(Clone)]
struct TeeMakeWriter {
    file: Option<Arc<Mutex<File>>>,
}

struct TeeWriter {
    file: Option<Arc<Mutex<File>>>,
}

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = io::stderr().write(buf)?;
        if let Some(file) = &self.file
            && let Ok(mut guard) = file.lock()
        {
            guard.write_all(&buf[..written])?;
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stderr().flush()?;
        if let Some(file) = &self.file
            && let Ok(mut guard) = file.lock()
        {
            guard.flush()?;
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for TeeMakeWriter {
    type Writer = TeeWriter;

    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter {
            file: self.file.clone(),
        }
    }
}

fn resolve_log_path() -> PathBuf {
    if let Some(runtime_dir) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(runtime_dir).join(LOG_FILE_NAME);
    }
    PathBuf::from("/tmp").join(LOG_FILE_NAME)
}

fn init_tracing(is_daemon: bool) -> Option<PathBuf> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let (file_handle, log_path) = if is_daemon {
        let path = resolve_log_path();
        match OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
        {
            Ok(file) => (Some(Arc::new(Mutex::new(file))), Some(path)),
            Err(err) => {
                eprintln!(
                    "warning: failed to open daemon log file {}: {err}",
                    path.display()
                );
                (None, None)
            }
        }
    } else {
        (None, None)
    };

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(file_handle.is_none())
        .with_writer(TeeMakeWriter { file: file_handle })
        .init();

    log_path
}

fn parse_cli_command(args: &[std::ffi::OsString]) -> CliCommand {
    match args.get(1).and_then(|arg| arg.to_str()) {
        Some("--daemon") if args.len() == 2 => CliCommand::Daemon,
        Some("--trigger") if args.len() == 2 => CliCommand::Trigger,
        Some("--help" | "-h") if args.len() == 2 => CliCommand::Help,
        Some(other) => CliCommand::Invalid(other.to_string()),
        None => CliCommand::Help,
    }
}

fn usage_text() -> &'static str {
    "Usage: path-of-hypr [--daemon | --trigger | --help]\n\n\
     Options:\n  \
       --daemon   Start the background GTK4 overlay daemon\n  \
       --trigger  Run the PoE 2 window guard and item capture\n  \
       --help     Show this help message\n"
}

fn apply_settings(
    shared_config: &Arc<RwLock<Config>>,
    update: SettingsUpdate,
) -> Result<String, String> {
    let current = shared_config
        .read()
        .map_err(|_| "failed to read current configuration".to_string())?
        .clone();

    let hotkey_changed = current.overlay.hold_modifier != update.hold_modifier
        || current.hyprland.trigger_key != update.trigger_key;

    let mut candidate = current;
    candidate.overlay.hold_modifier = update.hold_modifier;
    candidate.hyprland.trigger_key = update.trigger_key;
    if !update.league.trim().is_empty() {
        candidate.trade.league = update.league;
    }
    candidate.trade.status = update.trade_status;
    candidate.trade.default_range = update.range_mode;
    candidate.trade.default_range_percent = update.range_percent;
    candidate.trade.preload_icons = update.preload_icons;
    let range_settings = candidate.trade.range_settings();

    candidate.save().map_err(|err| err.to_string())?;

    let (lua_updated, reloaded) = if hotkey_changed {
        let updated = update_hyprland_lua_bind(
            candidate.overlay.hold_modifier,
            &candidate.hyprland.trigger_key,
        )
        .map_err(|err| err.to_string())?;

        let did_reload = if updated {
            match HyprlandClient::from_env(&candidate.hyprland) {
                Ok(client) => match client.reload() {
                    Ok(()) => true,
                    Err(err) => {
                        warn!(error = %err, "failed to reload Hyprland after updating hotkeys");
                        false
                    }
                },
                Err(err) => {
                    warn!(error = %err, "failed to connect to Hyprland for reload");
                    false
                }
            }
        } else {
            false
        };
        (updated, did_reload)
    } else {
        (false, false)
    };

    let hold_modifier = candidate.overlay.hold_modifier;
    let bind_display = format_hyprland_bind(hold_modifier, &candidate.hyprland.trigger_key);
    let saved_league = candidate.trade.league.clone();
    let saved_status = candidate.trade.status;

    let mut guard = shared_config
        .write()
        .map_err(|_| "failed to update live configuration".to_string())?;
    *guard = candidate;
    drop(guard);

    UI_STATE.with(|cell| {
        if let Some(state) = cell.borrow().as_ref() {
            state.overlay.set_hold_modifier(hold_modifier);
            state.overlay.set_range_settings(range_settings);
        }
    });

    info!(
        bind = %bind_display,
        league = %saved_league,
        status = %saved_status.api_option(),
        lua_updated,
        reloaded,
        "saved settings"
    );

    if hotkey_changed {
        if lua_updated && reloaded {
            Ok(format!("Saved ({bind_display}) and reloaded Hyprland."))
        } else if lua_updated {
            Ok(format!(
                "Saved ({bind_display}). Run 'hyprctl reload' to apply."
            ))
        } else {
            Ok(format!(
                "Saved to config.toml. Update hl.bind to \"{bind_display}\" in path-of-hypr.lua."
            ))
        }
    } else {
        Ok("Settings saved.".to_string())
    }
}

fn apply_loaded_metadata(
    metadata: CachedTradeMetadata,
    shared_config: &Arc<RwLock<Config>>,
    stat_index: &Arc<RwLock<StatIndex>>,
    currency_icon_urls: &Arc<RwLock<HashMap<String, String>>>,
    currency_names: &Arc<RwLock<HashMap<String, String>>>,
) {
    let preferred = shared_config
        .read()
        .map(|cfg| cfg.trade.league.clone())
        .unwrap_or_default();

    if preferred.is_empty()
        && let Some(first) = metadata.leagues.first()
        && let Ok(mut guard) = shared_config.write()
    {
        guard.trade.league = first.id.clone();
    }

    let built_stats = metadata.build_stat_index();
    if let Ok(mut guard) = stat_index.write() {
        *guard = built_stats;
    }

    if let Ok(mut guard) = currency_icon_urls.write() {
        *guard = metadata.currency_icons;
    }

    if let Ok(mut guard) = currency_names.write() {
        *guard = metadata.currency_names;
    }

    let leagues = metadata.leagues;
    glib::MainContext::default().invoke(move || {
        UI_STATE.with(|cell| {
            if let Some(state) = cell.borrow().as_ref() {
                state.overlay.set_leagues(leagues, &preferred);
            }
        });
    });
}

fn spawn_metadata_loader(
    trade_client: Arc<TradeClient>,
    shared_config: Arc<RwLock<Config>>,
    stat_index: Arc<RwLock<StatIndex>>,
    currency_icon_urls: Arc<RwLock<HashMap<String, String>>>,
    currency_names: Arc<RwLock<HashMap<String, String>>>,
) {
    if let Err(err) = thread::Builder::new()
        .name("poe2-metadata".to_string())
        .spawn(move || {
            let cached = load_metadata_cache();
            if let Some(ref fresh) = cached
                && fresh.is_fresh()
            {
                debug!(leagues = fresh.leagues.len(), "loaded metadata cache");
                apply_loaded_metadata(
                    fresh.clone(),
                    &shared_config,
                    &stat_index,
                    &currency_icon_urls,
                    &currency_names,
                );
                return;
            }

            match trade_client.fetch_all_metadata() {
                Ok(fresh) => {
                    info!(leagues = fresh.leagues.len(), "refreshed trade2 metadata");
                    if let Err(err) = save_metadata_cache(&fresh) {
                        warn!(error = %err, "failed to save metadata cache");
                    }
                    apply_loaded_metadata(
                        fresh,
                        &shared_config,
                        &stat_index,
                        &currency_icon_urls,
                        &currency_names,
                    );
                }
                Err(err) => {
                    warn!(error = %err, "failed to fetch trade2 metadata");
                    if let Some(stale) = cached {
                        warn!("using stale metadata cache");
                        apply_loaded_metadata(
                            stale,
                            &shared_config,
                            &stat_index,
                            &currency_icon_urls,
                            &currency_names,
                        );
                    }
                }
            }
        })
    {
        warn!(error = %err, "failed to spawn metadata loader thread");
    }
}

fn spawn_item_icon_fetch(state: &DaemonState, item: ParsedItem, icon_key: String) {
    let inserted = state
        .icon_fetches_in_flight
        .lock()
        .map(|mut set| set.insert(icon_key.clone()))
        .unwrap_or(false);
    if !inserted {
        return;
    }

    let in_flight = Arc::clone(&state.icon_fetches_in_flight);
    let client = Arc::clone(&state.trade_client);
    let limiter = Arc::clone(&state.rate_limiter);
    let currency_icon_urls = Arc::clone(&state.currency_icon_urls);
    let item_icon_cache = Arc::clone(&state.item_icon_cache);
    let (league, preload_icons) = state
        .config
        .read()
        .map(|cfg| (cfg.trade.league.clone(), cfg.trade.preload_icons))
        .unwrap_or_else(|_| (String::new(), false));

    let fallback_key = icon_key.clone();
    if let Err(err) = thread::Builder::new()
        .name("poe2-icon-fetch".to_string())
        .spawn(move || {
            let _guard = IconFetchGuard {
                in_flight,
                key: icon_key.clone(),
            };

            let static_url = currency_icon_urls.read().ok().and_then(|map| {
                let by_name_id = item
                    .name
                    .as_deref()
                    .map(static_icon_slug)
                    .and_then(|slug| map.get(&slug).cloned());
                let base_slug = static_icon_slug(&item.base_type);
                by_name_id
                    .or_else(|| map.get(&base_slug).cloned())
                    .or_else(|| {
                        base_slug
                            .strip_suffix("-orb")
                            .and_then(|short| map.get(short).cloned())
                    })
            });

            let icon_url = if let Some(url) = static_url {
                Some(url)
            } else if preload_icons && !league.trim().is_empty() {
                let snap = limiter.snapshot();
                if snap.blocked_remaining_secs.is_some() || snap.ratio >= 0.50 {
                    debug!(
                        ratio = snap.ratio,
                        key = %icon_key,
                        "skipping background trade icon lookup to preserve rate limit headroom"
                    );
                    None
                } else {
                    let icon_filters = BaseSearchFilters {
                        match_base: true,
                        non_unique_only: item.rarity != ItemRarity::Unique,
                        ..BaseSearchFilters::default()
                    };
                    match client.search_and_fetch(
                        &league,
                        &item,
                        &[],
                        &icon_filters,
                        &StatIndex::default(),
                        1,
                        TradeStatus::Any,
                    ) {
                        Ok(res) => res.item_icon,
                        Err(err) => {
                            debug!(error = %err, key = %icon_key, "background item icon lookup failed");
                            None
                        }
                    }
                }
            } else {
                None
            };

            let fetched_bytes = icon_url.and_then(|url| match client.fetch_icon_bytes(&url) {
                Ok(bytes) => {
                    if let Ok(mut cache) = item_icon_cache.write() {
                        cache.insert(icon_key.clone(), bytes.clone());
                    }
                    if let Err(err) = save_disk_icon_cache(&icon_key, &bytes) {
                        warn!(error = %err, key = %icon_key, "failed to save disk icon cache");
                    }
                    Some(bytes)
                }
                Err(err) => {
                    warn!(error = %err, url = %url, "failed to download item icon");
                    None
                }
            });

            let snapshot = limiter.snapshot();
            glib::MainContext::default().invoke(move || {
                UI_STATE.with(|cell| {
                    if let Some(state) = cell.borrow().as_ref() {
                        state.overlay.update_rate_limit(snapshot);
                        if let Some(bytes) = fetched_bytes
                            && state.active_icon_key.borrow().as_deref() == Some(icon_key.as_str())
                        {
                            state.overlay.set_item_icon(&bytes);
                        }
                    }
                });
            });
        })
    {
        warn!(error = %err, "failed to spawn item icon fetch thread");
        if let Ok(mut set) = state.icon_fetches_in_flight.lock() {
            set.remove(&fallback_key);
        }
    }
}

fn start_currency_lookup(
    want_id: String,
    display_name: String,
    stack_size: u32,
    force_refresh: bool,
) {
    let context = UI_STATE.with(|cell| {
        let slot = cell.borrow();
        let state = slot.as_ref()?;
        if state
            .search_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        let cfg = state.config.read().ok()?.clone();
        state
            .overlay
            .set_search_status("Fetching poe.ninja market prices...", false);
        Some((
            cfg,
            Arc::clone(&state.trade_client),
            Arc::clone(&state.rate_limiter),
            Arc::clone(&state.currency_icon_urls),
            Arc::clone(&state.search_in_flight),
        ))
    });

    let Some((cfg, client, limiter, currency_icon_urls, in_flight)) = context else {
        return;
    };

    if let Err(err) = thread::Builder::new()
        .name("poe2-ninja".to_string())
        .spawn(move || {
            let _guard = InFlightGuard(in_flight);
            let res = client.lookup_ninja_currency(
                &cfg.trade.league,
                &want_id,
                &display_name,
                force_refresh,
            );
            let snapshot = limiter.snapshot();

            match res {
                Ok(Some(result)) => {
                    let needed_currencies: HashSet<String> = result
                        .quotes
                        .iter()
                        .map(|q| q.currency_id.to_ascii_lowercase())
                        .collect();
                    let mut currency_icon_bytes = HashMap::new();
                    if let Ok(url_map) = currency_icon_urls.read() {
                        for currency_id in needed_currencies {
                            if let Some(url) = url_map.get(&currency_id)
                                && let Ok(bytes) = client.fetch_icon_bytes(url)
                            {
                                currency_icon_bytes.insert(currency_id, bytes);
                            }
                        }
                    }

                    glib::MainContext::default().invoke(move || {
                        UI_STATE.with(|cell| {
                            if let Some(state) = cell.borrow().as_ref() {
                                state.overlay.show_ninja_currency_results(
                                    &result,
                                    stack_size,
                                    &currency_icon_bytes,
                                    snapshot,
                                );
                            }
                        });
                    });
                }
                Ok(None) => {
                    let msg = format!(
                        "No poe.ninja price data found for {display_name} in {}.",
                        cfg.trade.league
                    );
                    glib::MainContext::default().invoke(move || {
                        UI_STATE.with(|cell| {
                            if let Some(state) = cell.borrow().as_ref() {
                                state.overlay.set_search_status(&msg, false);
                            }
                        });
                    });
                }
                Err(err) => {
                    warn!(error = %err, "poe.ninja currency lookup failed");
                    let msg = err.to_string();
                    glib::MainContext::default().invoke(move || {
                        UI_STATE.with(|cell| {
                            if let Some(state) = cell.borrow().as_ref() {
                                state.overlay.update_rate_limit(snapshot);
                                state.overlay.set_search_status(&msg, true);
                            }
                        });
                    });
                }
            }
        })
    {
        warn!(error = %err, "failed to spawn poe.ninja lookup thread");
    }
}

fn start_trade_search(
    item: ParsedItem,
    filters: Vec<AffixFilter>,
    base_filters: BaseSearchFilters,
) {
    let context = UI_STATE.with(|cell| {
        let slot = cell.borrow();
        let state = slot.as_ref()?;
        if state
            .search_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        let cfg = state.config.read().ok()?.clone();
        state
            .overlay
            .set_search_status("Searching PoE 2 Trade...", false);
        Some((
            cfg,
            Arc::clone(&state.trade_client),
            Arc::clone(&state.rate_limiter),
            Arc::clone(&state.stat_index),
            Arc::clone(&state.currency_icon_urls),
            Arc::clone(&state.item_icon_cache),
            Arc::clone(&state.search_in_flight),
        ))
    });

    let Some((
        cfg,
        client,
        limiter,
        stat_index,
        currency_icon_urls,
        item_icon_cache,
        in_flight,
    )) = context
    else {
        return;
    };

    if let Err(err) = thread::Builder::new()
        .name("poe2-search".to_string())
        .spawn(move || {
            let _guard = InFlightGuard(in_flight);

            let stats = match stat_index.read() {
                Ok(guard) => guard.clone(),
                Err(_) => StatIndex::default(),
            };

            let target_league = cfg.trade.league.clone();
            let target_status = cfg.trade.status;

            let search_res = client.search_and_fetch(
                &target_league,
                &item,
                &filters,
                &base_filters,
                &stats,
                cfg.trade.max_listings,
                target_status,
            );
            let snapshot = limiter.snapshot();

            match search_res {
                Ok(result) => {
                    let icon_url = result.item_icon.clone();
                    let listing_prices: Vec<(f64, String)> = result
                        .listings
                        .iter()
                        .map(|l| (l.price_amount, l.price_currency.clone()))
                        .collect();
                    let divine_values = client.divine_values_for_league(&target_league);
                    let price_summary = summarize_prices(&listing_prices, &divine_values)
                        .map(|s| format_price_summary(&s));

                    let needed_currencies: HashSet<String> = result
                        .listings
                        .iter()
                        .map(|l| l.price_currency.to_ascii_lowercase())
                        .collect();

                    let mut currency_icon_bytes = HashMap::new();
                    if let Ok(url_map) = currency_icon_urls.read() {
                        for currency_id in needed_currencies {
                            if let Some(url) = url_map.get(&currency_id) {
                                match client.fetch_icon_bytes(url) {
                                    Ok(bytes) => {
                                        currency_icon_bytes.insert(currency_id, bytes);
                                    }
                                    Err(err) => {
                                        warn!(
                                            error = %err,
                                            currency = %currency_id,
                                            "failed to download currency icon"
                                        );
                                    }
                                }
                            }
                        }
                    }

                    glib::MainContext::default().invoke(move || {
                        UI_STATE.with(|cell| {
                            if let Some(state) = cell.borrow().as_ref() {
                                state.overlay.show_trade_results(
                                    &result,
                                    &currency_icon_bytes,
                                    price_summary.as_deref(),
                                    snapshot,
                                );
                            }
                        });
                    });

                    let cache_key = item.icon_cache_key();
                    let already_cached = item_icon_cache
                        .read()
                        .map(|cache| cache.contains_key(&cache_key))
                        .unwrap_or(false);
                    let icon_matches_item =
                        base_filters.match_base || item.rarity == ItemRarity::Unique;

                    if icon_matches_item
                        && !already_cached
                        && let Some(url) = icon_url
                    {
                        match client.fetch_icon_bytes(&url) {
                            Ok(bytes) => {
                                if let Ok(mut cache) = item_icon_cache.write() {
                                    cache.insert(cache_key.clone(), bytes.clone());
                                }
                                if let Err(err) = save_disk_icon_cache(&cache_key, &bytes) {
                                    warn!(error = %err, key = %cache_key, "failed to save disk icon cache");
                                }
                                glib::MainContext::default().invoke(move || {
                                    UI_STATE.with(|cell| {
                                        if let Some(state) = cell.borrow().as_ref()
                                            && state.active_icon_key.borrow().as_deref()
                                                == Some(cache_key.as_str())
                                        {
                                            state.overlay.set_item_icon(&bytes);
                                        }
                                    });
                                });
                            }
                            Err(err) => {
                                warn!(error = %err, url = %url, "failed to download item icon");
                            }
                        }
                    }
                }
                Err(err) => {
                    warn!(error = %err, "trade search failed");
                    let msg = err.to_string();
                    glib::MainContext::default().invoke(move || {
                        UI_STATE.with(|cell| {
                            if let Some(state) = cell.borrow().as_ref() {
                                state.overlay.update_rate_limit(snapshot);
                                state.overlay.set_search_status(&msg, true);
                            }
                        });
                    });
                }
            }
        })
    {
        warn!(error = %err, "failed to spawn trade search thread");
    }
}

fn format_ninja_reference_banner(result: &NinjaCurrencyResult) -> Option<String> {
    if result.quotes.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = result
        .quotes
        .iter()
        .take(2)
        .map(|q| {
            let short = match q.currency_id.as_str() {
                "divine" => "div",
                "exalted" => "ex",
                "chaos" => "chaos",
                other => other,
            };
            if q.unit_value >= 100.0 {
                format!("~{} {short}", q.unit_value.round() as i64)
            } else if q.unit_value >= 1.0 {
                format!("~{:.1} {short}", q.unit_value)
            } else {
                format!("~{:.2} {short}", q.unit_value)
            }
        })
        .collect();
    if let Some(change) = result.change_7d_pct {
        let sign = if change >= 0.0 { "+" } else { "" };
        parts.push(format!("7d: {sign}{change:.1}%"));
    }
    Some(format!("poe.ninja: {}", parts.join(" | ")))
}

fn spawn_ninja_reference_fetch(state: &DaemonState, item: &ParsedItem, expected_key: String) {
    let Some((want_id, display_name)) = ninja_reference_query(item) else {
        return;
    };
    let league = state
        .config
        .read()
        .map(|cfg| cfg.trade.league.clone())
        .unwrap_or_default();
    if league.trim().is_empty() {
        return;
    }
    let client = Arc::clone(&state.trade_client);
    if let Err(err) = thread::Builder::new()
        .name("poe2-ninja-ref".to_string())
        .spawn(move || {
            let Ok(Some(result)) =
                client.lookup_ninja_currency(&league, &want_id, &display_name, false)
            else {
                return;
            };
            let Some(banner) = format_ninja_reference_banner(&result) else {
                return;
            };
            glib::MainContext::default().invoke(move || {
                UI_STATE.with(|cell| {
                    if let Some(state) = cell.borrow().as_ref()
                        && state.active_icon_key.borrow().as_deref() == Some(expected_key.as_str())
                    {
                        state.overlay.set_ninja_reference(&banner);
                    }
                });
            });
        })
    {
        debug!(error = %err, "failed to spawn poe.ninja reference thread");
    }
}

fn spawn_workspace_watcher() {
    let Ok(socket_path) = event_socket_path_from_env() else {
        debug!("Hyprland event socket env vars unavailable; workspace auto-hide disabled");
        return;
    };

    if let Err(err) = thread::Builder::new()
        .name("poe2-hypr-events".to_string())
        .spawn(move || {
            loop {
                match UnixStream::connect(&socket_path) {
                    Ok(stream) => {
                        let mut reader = BufReader::new(stream);
                        let mut line = String::new();
                        loop {
                            line.clear();
                            match reader.read_line(&mut line) {
                                Ok(0) => break,
                                Ok(_) => {
                                    if is_workspace_change_event(&line) {
                                        glib::MainContext::default().invoke(|| {
                                            UI_STATE.with(|cell| {
                                                if let Some(state) = cell.borrow().as_ref() {
                                                    state.overlay.hide_if_visible();
                                                }
                                            });
                                        });
                                    }
                                }
                                Err(err) => {
                                    debug!(error = %err, "Hyprland event socket read ended");
                                    break;
                                }
                            }
                        }
                    }
                    Err(err) => {
                        debug!(error = %err, "failed to connect to Hyprland event socket");
                    }
                }
                thread::sleep(Duration::from_secs(2));
            }
        })
    {
        warn!(error = %err, "failed to spawn Hyprland workspace watcher thread");
    }
}

fn ensure_daemon_initialized(app: &Application, initial_config: &Config) {
    UI_STATE.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_some() {
            debug!("daemon instance already initialized");
            return;
        }

        load_css();
        let shared_config = Arc::new(RwLock::new(initial_config.clone()));
        let rate_limiter = Arc::new(
            default_state_path()
                .map(RateLimiter::with_persistence)
                .unwrap_or_else(RateLimiter::new),
        );
        let trade_client = Arc::new(TradeClient::new(
            &initial_config.trade,
            Arc::clone(&rate_limiter),
        ));
        let stat_index = Arc::new(RwLock::new(StatIndex::default()));
        let currency_icon_urls = Arc::new(RwLock::new(HashMap::new()));
        let currency_names = Arc::new(RwLock::new(HashMap::new()));
        let item_icon_cache = Arc::new(RwLock::new(HashMap::new()));

        let read_config = Arc::clone(&shared_config);
        let load_current_config = Rc::new(move || read_config.read().ok().map(|cfg| cfg.clone()));

        let save_config = Arc::clone(&shared_config);
        let on_save_settings = Rc::new(move |update: SettingsUpdate| {
            apply_settings(&save_config, update)
        });

        let on_search = Rc::new(
            |item: ParsedItem, filters: Vec<AffixFilter>, base_filters: BaseSearchFilters| {
                start_trade_search(item, filters, base_filters);
            },
        );

        let on_currency_lookup = Rc::new(
            |want_id: String, display_name: String, stack_size: u32, force_refresh: bool| {
                start_currency_lookup(want_id, display_name, stack_size, force_refresh);
            },
        );

        let release_config = Arc::clone(&shared_config);
        let on_hide_release_modifier = Rc::new(move |modifier: HoldModifier, addr: String| {
            let hypr_cfg = match release_config.read() {
                Ok(cfg) => cfg.hyprland.clone(),
                Err(_) => return,
            };
            if let Err(err) = thread::Builder::new()
                .name("poe2-release-mod".to_string())
                .spawn(move || {
                    if let Ok(client) = HyprlandClient::from_env(&hypr_cfg)
                        && let Err(err) = client.release_modifier(modifier, &addr)
                    {
                        debug!(error = %err, "failed to release hold modifier in target window");
                    }
                })
            {
                debug!(error = %err, "failed to spawn modifier release thread");
            }
        });

        let overlay = PriceOverlay::new(
            app,
            initial_config,
            Arc::clone(&rate_limiter),
            load_current_config,
            on_save_settings,
            on_search,
            on_currency_lookup,
            on_hide_release_modifier,
        );
        let toast = ToastOverlay::new(app, initial_config);
        let hold_guard = app.hold();

        // Keep ~/.config/hypr/config/path-of-hypr.lua in sync if the user edited config.toml manually.
        match update_hyprland_lua_bind(
            initial_config.overlay.hold_modifier,
            &initial_config.hyprland.trigger_key,
        ) {
            Ok(true) => {
                if let Ok(client) = HyprlandClient::from_env(&initial_config.hyprland)
                    && let Err(err) = client.reload()
                {
                    warn!(error = %err, "failed to reload Hyprland after syncing trigger bind");
                }
            }
            Ok(false) => {}
            Err(err) => warn!(error = %err, "failed to sync Hyprland Lua trigger bind on startup"),
        }

        spawn_metadata_loader(
            Arc::clone(&trade_client),
            Arc::clone(&shared_config),
            Arc::clone(&stat_index),
            Arc::clone(&currency_icon_urls),
            Arc::clone(&currency_names),
        );
        spawn_workspace_watcher();

        *slot = Some(DaemonState {
            overlay,
            toast,
            config: shared_config,
            trade_client,
            rate_limiter,
            stat_index,
            currency_icon_urls,
            currency_names,
            item_icon_cache,
            active_icon_key: RefCell::new(None),
            icon_fetches_in_flight: Arc::new(Mutex::new(HashSet::new())),
            _hold_guard: hold_guard,
            trigger_in_flight: Arc::new(AtomicBool::new(false)),
            search_in_flight: Arc::new(AtomicBool::new(false)),
        });
        info!("daemon started");
    });
}

fn handle_trigger() -> Result<(), String> {
    enum TriggerDispatch {
        DaemonMissing,
        AlreadyInFlight,
        Spawn(Config, Arc<AtomicBool>),
    }

    let action = UI_STATE.with(|cell| {
        let slot = cell.borrow();
        let Some(state) = slot.as_ref() else {
            return TriggerDispatch::DaemonMissing;
        };

        if state
            .trigger_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return TriggerDispatch::AlreadyInFlight;
        }

        let current_config = match state.config.read() {
            Ok(cfg) => cfg.clone(),
            Err(_) => {
                state.trigger_in_flight.store(false, Ordering::Release);
                return TriggerDispatch::DaemonMissing;
            }
        };

        TriggerDispatch::Spawn(current_config, Arc::clone(&state.trigger_in_flight))
    });

    match action {
        TriggerDispatch::DaemonMissing => {
            Err("path-of-hypr daemon is not running; start it with --daemon first.\n".to_string())
        }
        TriggerDispatch::AlreadyInFlight => {
            debug!("ignored duplicate trigger while capture is in flight");
            Ok(())
        }
        TriggerDispatch::Spawn(worker_config, in_flight) => {
            if let Err(err) = thread::Builder::new()
                .name("poe2-trigger".to_string())
                .spawn(move || run_trigger_worker(worker_config, in_flight))
            {
                return Err(format!("failed to spawn trigger worker thread: {err}\n"));
            }
            Ok(())
        }
    }
}

fn run_trigger_worker(config: Config, in_flight: Arc<AtomicBool>) {
    let _guard = InFlightGuard(in_flight);

    let ipc = match HyprlandClient::from_env(&config.hyprland) {
        Ok(client) => client,
        Err(err) => {
            error!(error = %err, "failed to initialize Hyprland IPC client");
            return;
        }
    };

    let active_window = match ipc.query_active_window() {
        Ok(window) => window,
        Err(err) => {
            error!(error = %err, "failed to query Hyprland activewindow");
            return;
        }
    };

    let ui_action = match evaluate_window_guard(active_window, &config.hyprland) {
        WindowGuardOutcome::NotTargetWindow => {
            debug!("active window is not Path of Exile 2; ignoring trigger");
            return;
        }
        WindowGuardOutcome::Allowed(window) => {
            debug!(
                class = %window.class,
                address = %window.address,
                fullscreen_client = window.fullscreen_client,
                "Path of Exile 2 window guard passed"
            );
            let (width_px, height_px) = compute_overlay_dimensions(
                window.size,
                config.overlay.width_percent,
                config.overlay.height_percent,
                config.overlay.fallback_width,
                config.overlay.fallback_height,
            );
            match capture_item_text(&ipc, &window.address, &config.clipboard) {
                Ok(text) => TriggerUiAction::ShowItem {
                    item: parse_poe2_item(&text),
                    window_address: window.address,
                    width_px,
                    height_px,
                },
                Err(err) => {
                    warn!(error = %err, "item clipboard capture failed");
                    TriggerUiAction::ShowToast(config.resolve_capture_failed_message())
                }
            }
        }
    };

    glib::MainContext::default().invoke(move || {
        UI_STATE.with(|cell| {
            let slot = cell.borrow();
            let Some(state) = slot.as_ref() else {
                return;
            };
            match ui_action {
                TriggerUiAction::ShowItem {
                    item,
                    window_address,
                    width_px,
                    height_px,
                } => {
                    state.overlay.set_target_window_address(window_address);
                    let snapshot = state.rate_limiter.snapshot();
                    let icon_key = item.icon_cache_key();
                    *state.active_icon_key.borrow_mut() = Some(icon_key.clone());

                    let cached_icon = state
                        .item_icon_cache
                        .read()
                        .ok()
                        .and_then(|cache| cache.get(&icon_key).cloned())
                        .or_else(|| {
                            let disk = load_disk_icon_cache(&icon_key)?;
                            if let Ok(mut cache) = state.item_icon_cache.write() {
                                cache.insert(icon_key.clone(), disk.clone());
                            }
                            Some(disk)
                        });

                    let exchange_id = state
                        .currency_names
                        .read()
                        .ok()
                        .zip(state.currency_icon_urls.read().ok())
                        .and_then(|(names, icons)| resolve_exchange_id(&item, &names, &icons));

                    if let Some(want_id) = exchange_id {
                        let stack_size = item.stack_size.unwrap_or(1).max(1);
                        let display_name = item.display_title();
                        state.overlay.show_currency_item(
                            item.clone(),
                            want_id.clone(),
                            width_px,
                            height_px,
                            snapshot,
                        );
                        if let Some(bytes) = cached_icon {
                            state.overlay.set_item_icon(&bytes);
                        } else {
                            spawn_item_icon_fetch(state, item, icon_key);
                        }
                        glib::idle_add_local_once(move || {
                            start_currency_lookup(want_id, display_name, stack_size, false);
                        });
                    } else {
                        state
                            .overlay
                            .show_item(item.clone(), width_px, height_px, snapshot);

                        spawn_ninja_reference_fetch(state, &item, icon_key.clone());

                        if let Some(bytes) = cached_icon {
                            state.overlay.set_item_icon(&bytes);
                        } else {
                            spawn_item_icon_fetch(state, item, icon_key);
                        }
                    }
                }
                TriggerUiAction::ShowToast(message) => {
                    state.toast.show(&message);
                }
            }
        });
    });
}

fn main() -> ExitCode {
    let is_daemon =
        env::args_os().nth(1).and_then(|a| a.into_string().ok()) == Some("--daemon".to_string());
    let log_path = init_tracing(is_daemon);
    if let Some(path) = &log_path {
        debug!(log_file = %path.display(), "daemon file logging enabled");
    }

    let config = match Config::load() {
        Ok(cfg) => cfg,
        Err(err) => {
            error!(error = %err, "failed to load configuration");
            return ExitCode::FAILURE;
        }
    };

    let app = Application::builder()
        .application_id(&config.application.app_id)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    app.connect_activate(|_| {});

    let cli_config = config.clone();
    app.connect_command_line(move |application, cmd| {
        let args = cmd.arguments();
        match parse_cli_command(&args) {
            CliCommand::Daemon => {
                ensure_daemon_initialized(application, &cli_config);
                glib::ExitCode::SUCCESS
            }
            CliCommand::Trigger => match handle_trigger() {
                Ok(()) => glib::ExitCode::SUCCESS,
                Err(msg) => {
                    cmd.printerr_literal(&msg);
                    glib::ExitCode::FAILURE
                }
            },
            CliCommand::Help => {
                cmd.print_literal(usage_text());
                glib::ExitCode::SUCCESS
            }
            CliCommand::Invalid(arg) => {
                cmd.printerr_literal(&format!("Unknown or malformed argument: {arg}\n\n"));
                cmd.printerr_literal(usage_text());
                glib::ExitCode::from(2u8)
            }
        }
    });

    let exit_code = app.run();
    if exit_code == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
