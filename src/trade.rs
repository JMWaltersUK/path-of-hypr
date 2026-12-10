use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tracing::{debug, warn};

use crate::config::{TradeConfig, TradeStatus};
use crate::parser::{AffixKind, ItemRarity, ParsedItem};
use crate::rate_limit::{POLICY_FETCH, POLICY_SEARCH, RateLimiter};

const TRADE2_BASE_URL: &str = "https://www.pathofexile.com/api/trade2";
const TRADE2_WEB_BASE_URL: &str = "https://www.pathofexile.com/trade2/search/poe2";
const POE_NINJA_EXCHANGE_URL: &str =
    "https://poe.ninja/poe2/api/economy/exchange/current/overview";
const POE_NINJA_WEB_BASE_URL: &str = "https://poe.ninja/poe2/economy";
const POE_NINJA_CACHE_TTL_SECS: u64 = 15 * 60;
const POE_NINJA_EXTRA_TYPES: [&str; 12] = [
    "Fragments",
    "Runes",
    "SoulCores",
    "Essences",
    "Ritual",
    "Expedition",
    "Delirium",
    "Breach",
    "Abyss",
    "Idols",
    "UncutGems",
    "LineageSupportGems",
];
const POECDN_ORIGIN: &str = "https://web.poecdn.com";
const METADATA_CACHE_TTL_SECS: u64 = 24 * 60 * 60;
const METADATA_CACHE_FILE: &str = "trade2_metadata.json";
const ICON_CACHE_DIR: &str = "icons";

#[derive(Debug, Error)]
pub enum TradeError {
    #[error("rate limit guard active: wait {wait_secs}s")]
    RateLimited { wait_secs: u64 },
    #[error("no Path of Exile 2 league selected or loaded")]
    MissingLeague,
    #[error("HTTP request failed: {0}")]
    Http(String),
    #[error("trade API returned HTTP {status}: {message}")]
    ApiStatus { status: u16, message: String },
    #[error("failed to parse trade API JSON: {0}")]
    Json(String),
    #[error("could not match selected affix(es) to PoE 2 trade stats: {}", templates.join(", "))]
    UnmatchedFilters { templates: Vec<String> },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LeagueInfo {
    pub id: String,
    #[serde(default)]
    pub realm: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedTradeMetadata {
    pub fetched_at_unix_secs: u64,
    pub leagues: Vec<LeagueInfo>,
    pub stat_groups: Vec<CachedStatGroup>,
    pub currency_icons: HashMap<String, String>,
    #[serde(default)]
    pub currency_names: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedStatGroup {
    pub id: String,
    pub entries: Vec<CachedStatEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedStatEntry {
    pub id: String,
    pub text: String,
}

impl CachedTradeMetadata {
    pub fn is_fresh(&self) -> bool {
        let now = unix_now_secs();
        !self.leagues.is_empty()
            && !self.stat_groups.is_empty()
            && !self.currency_names.is_empty()
            && now.saturating_sub(self.fetched_at_unix_secs) < METADATA_CACHE_TTL_SECS
    }

    pub fn build_stat_index(&self) -> StatIndex {
        let groups = self
            .stat_groups
            .iter()
            .map(|g| StatGroup {
                id: g.id.clone(),
                entries: g
                    .entries
                    .iter()
                    .map(|e| StatEntry {
                        id: e.id.clone(),
                        text: e.text.clone(),
                    })
                    .collect(),
            })
            .collect();
        build_stat_index(groups)
    }
}

pub fn cache_root_dir() -> Option<PathBuf> {
    if let Some(xdg_cache) = env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg_cache).join("path-of-hypr"));
    }
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".cache").join("path-of-hypr"))
}

pub fn metadata_cache_path() -> Option<PathBuf> {
    cache_root_dir().map(|dir| dir.join(METADATA_CACHE_FILE))
}

pub fn icon_cache_file_path(icon_key: &str) -> Option<PathBuf> {
    let filename = sanitize_icon_cache_filename(icon_key);
    if filename.is_empty() {
        return None;
    }
    cache_root_dir().map(|dir| dir.join(ICON_CACHE_DIR).join(format!("{filename}.png")))
}

pub fn load_disk_icon_cache(icon_key: &str) -> Option<Vec<u8>> {
    let path = icon_cache_file_path(icon_key)?;
    let bytes = fs::read(path).ok()?;
    if bytes.is_empty() { None } else { Some(bytes) }
}

pub fn save_disk_icon_cache(icon_key: &str, bytes: &[u8]) -> Result<(), TradeError> {
    let Some(path) = icon_cache_file_path(icon_key) else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| TradeError::Http(err.to_string()))?;
    }
    fs::write(path, bytes).map_err(|err| TradeError::Http(err.to_string()))
}

pub fn sanitize_icon_cache_filename(icon_key: &str) -> String {
    let mut out = String::with_capacity(icon_key.len());
    for ch in icon_key.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

pub fn static_icon_slug(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut prev_dash = false;
    for ch in label.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch == '\'' {
            // PoE static slugs drop apostrophes (e.g. "Hunter's" -> "hunters").
            continue;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

pub fn load_metadata_cache() -> Option<CachedTradeMetadata> {
    let path = metadata_cache_path()?;
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_metadata_cache(metadata: &CachedTradeMetadata) -> Result<(), TradeError> {
    let Some(path) = metadata_cache_path() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| TradeError::Http(err.to_string()))?;
    }
    let json =
        serde_json::to_string(metadata).map_err(|err| TradeError::Json(err.to_string()))?;
    fs::write(path, json).map_err(|err| TradeError::Http(err.to_string()))
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl LeagueInfo {
    pub fn display_name(&self) -> &str {
        if self.text.is_empty() {
            &self.id
        } else {
            &self.text
        }
    }
}

#[derive(Debug, Clone, Default)]
struct StatLookupBucket {
    by_kind_and_text: HashMap<(AffixKind, String), String>,
    by_text: HashMap<String, String>,
}

impl StatLookupBucket {
    fn insert(&mut self, kind: Option<AffixKind>, key: String, id: &str) {
        if let Some(kind) = kind {
            self.by_kind_and_text
                .entry((kind, key.clone()))
                .or_insert_with(|| id.to_string());
        }
        self.by_text.entry(key).or_insert_with(|| id.to_string());
    }

    fn lookup(&self, kind: AffixKind, key: &str) -> Option<&str> {
        self.by_kind_and_text
            .get(&(kind, key.to_string()))
            .or_else(|| self.by_text.get(key))
            .map(String::as_str)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatMatch<'a> {
    pub id: &'a str,
    pub negated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct StatIndex {
    exact: StatLookupBucket,
    sign_normalized: StatLookupBucket,
    plural_normalized: StatLookupBucket,
    scope_normalized: StatLookupBucket,
}

impl StatIndex {
    pub fn insert(&mut self, kind: Option<AffixKind>, text: &str, id: &str) {
        let exact_key = normalize_stat_text(text);
        let sign_key = normalize_stat_sign(&exact_key);
        let plural_key = normalize_stat_plural(&sign_key);
        let scope_key = normalize_stat_scope(&plural_key);

        self.exact.insert(kind, exact_key, id);
        self.sign_normalized.insert(kind, sign_key, id);
        self.plural_normalized.insert(kind, plural_key, id);
        self.scope_normalized.insert(kind, scope_key, id);
    }

    pub fn lookup(&self, kind: AffixKind, template: &str) -> Option<StatMatch<'_>> {
        if let Some(id) = self.lookup_direct(kind, template) {
            return Some(StatMatch { id, negated: false });
        }

        let inverted = invert_stat_polarity(template)?;
        self.lookup_direct(kind, &inverted)
            .map(|id| StatMatch { id, negated: true })
    }

    fn lookup_direct(&self, kind: AffixKind, template: &str) -> Option<&str> {
        let exact_key = normalize_stat_text(template);
        if let Some(id) = self.exact.lookup(kind, &exact_key) {
            return Some(id);
        }

        let sign_key = normalize_stat_sign(&exact_key);
        if let Some(id) = self.sign_normalized.lookup(kind, &sign_key) {
            return Some(id);
        }

        let plural_key = normalize_stat_plural(&sign_key);
        if let Some(id) = self.plural_normalized.lookup(kind, &plural_key) {
            return Some(id);
        }

        let scope_key = normalize_stat_scope(&plural_key);
        self.scope_normalized.lookup(kind, &scope_key)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AffixFilter {
    pub kind: AffixKind,
    pub stat_template: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NumericBounds {
    pub min: Option<u32>,
    pub max: Option<u32>,
}

impl NumericBounds {
    pub fn is_empty(self) -> bool {
        self.min.is_none() && self.max.is_none()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FloatBounds {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl FloatBounds {
    pub fn is_empty(self) -> bool {
        self.min.is_none() && self.max.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BaseSearchFilters {
    pub match_base: bool,
    pub non_unique_only: bool,
    pub rarity_option: Option<&'static str>,
    pub corrupted: Option<bool>,
    pub mirrored: Option<bool>,
    pub identified: Option<bool>,
    pub item_level: Option<NumericBounds>,
    pub required_level: Option<NumericBounds>,
    pub quality: Option<NumericBounds>,
    pub armour: Option<NumericBounds>,
    pub evasion: Option<NumericBounds>,
    pub energy_shield: Option<NumericBounds>,
    pub block_chance: Option<NumericBounds>,
    pub spirit: Option<NumericBounds>,
    pub physical_dps: Option<FloatBounds>,
    pub elemental_dps: Option<FloatBounds>,
    pub total_dps: Option<FloatBounds>,
    pub attacks_per_second: Option<FloatBounds>,
    pub crit_chance: Option<FloatBounds>,
    pub sockets: Option<NumericBounds>,
    pub gem_level: Option<NumericBounds>,
    pub waystone_tier: Option<NumericBounds>,
}

impl Default for BaseSearchFilters {
    fn default() -> Self {
        Self {
            match_base: true,
            non_unique_only: false,
            rarity_option: None,
            corrupted: None,
            mirrored: None,
            identified: None,
            item_level: None,
            required_level: None,
            quality: None,
            armour: None,
            evasion: None,
            energy_shield: None,
            block_chance: None,
            spirit: None,
            physical_dps: None,
            elemental_dps: None,
            total_dps: None,
            attacks_per_second: None,
            crit_chance: None,
            sockets: None,
            gem_level: None,
            waystone_tier: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TradeListing {
    pub price_amount: f64,
    pub price_currency: String,
    pub seller: String,
    pub indexed: String,
    pub item_name: String,
    pub item_icon: Option<String>,
    pub ilvl: Option<u32>,
    pub instant_buyout: bool,
    pub whisper: Option<String>,
    pub mods: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TradeSearchResult {
    pub total: u64,
    pub query_id: String,
    pub league: String,
    pub listings: Vec<TradeListing>,
    pub item_icon: Option<String>,
    pub unmatched_filters: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CurrencyQuote {
    pub currency_id: String,
    pub currency_name: String,
    pub unit_value: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NinjaCurrencyResult {
    pub league: String,
    pub item_id: String,
    pub item_name: String,
    pub quotes: Vec<CurrencyQuote>,
    pub volume_primary: Option<f64>,
    pub primary_currency: String,
    pub change_7d_pct: Option<f64>,
    pub web_url: String,
}

#[derive(Debug, Clone)]
struct NinjaItemRecord {
    id: String,
    name: String,
    details_id: String,
    overview_type: String,
    primary_value: f64,
    volume_primary: Option<f64>,
    change_7d_pct: Option<f64>,
}

#[derive(Debug, Clone)]
struct NinjaLeagueCache {
    fetched_at_unix_secs: u64,
    loaded_extra_types: bool,
    primary_currency: String,
    rates: HashMap<String, f64>,
    by_id: HashMap<String, NinjaItemRecord>,
    by_name: HashMap<String, String>,
}

impl NinjaLeagueCache {
    fn is_fresh(&self) -> bool {
        unix_now_secs().saturating_sub(self.fetched_at_unix_secs) < POE_NINJA_CACHE_TTL_SECS
    }

    fn resolve_record(&self, want_id: &str, display_name: &str) -> Option<&NinjaItemRecord> {
        let id_key = want_id.trim().to_ascii_lowercase();
        if let Some(rec) = self.by_id.get(&id_key) {
            return Some(rec);
        }
        let name_key = display_name.trim().to_ascii_lowercase();
        if let Some(mapped_id) = self.by_name.get(&name_key)
            && let Some(rec) = self.by_id.get(mapped_id)
        {
            return Some(rec);
        }
        None
    }

    fn build_result(&self, league: &str, rec: &NinjaItemRecord) -> NinjaCurrencyResult {
        let mut quotes = Vec::new();
        let primary = self.primary_currency.to_ascii_lowercase();

        // Always include Divine, Exalted, and Chaos quotes when available, skipping self-quotes
        // unless there are no other quotes.
        let targets: [(&str, &str); 3] = [
            ("divine", "Divine Orb"),
            ("exalted", "Exalted Orb"),
            ("chaos", "Chaos Orb"),
        ];

        for (cid, cname) in targets {
            if rec.id.eq_ignore_ascii_case(cid) {
                continue;
            }
            let unit_value = if cid == primary {
                Some(rec.primary_value)
            } else {
                self.rates
                    .get(cid)
                    .map(|rate| rec.primary_value * rate)
            };
            if let Some(val) = unit_value
                && val > 0.0
            {
                quotes.push(CurrencyQuote {
                    currency_id: cid.to_string(),
                    currency_name: cname.to_string(),
                    unit_value: val,
                });
            }
        }

        NinjaCurrencyResult {
            league: league.to_string(),
            item_id: rec.id.clone(),
            item_name: rec.name.clone(),
            quotes,
            volume_primary: rec.volume_primary,
            primary_currency: self.primary_currency.clone(),
            change_7d_pct: rec.change_7d_pct,
            web_url: poe_ninja_item_url(league, &rec.overview_type, &rec.details_id),
        }
    }
}

pub fn ninja_reference_query(item: &ParsedItem) -> Option<(String, String)> {
    if item.rarity == ItemRarity::Gem {
        let base = item.base_type.trim();
        if base.is_empty() {
            return None;
        }
        if base.to_ascii_lowercase().starts_with("uncut ")
            && let Some(lvl) = item.properties.gem_level
        {
            return Some((
                format!("{}-{lvl}", static_icon_slug(base)),
                format!("{base} (Level {lvl})"),
            ));
        }
        return Some((static_icon_slug(base), base.to_string()));
    }
    if item.rarity == ItemRarity::Unique
        && let Some(name) = item.name.as_deref().map(str::trim).filter(|n| !n.is_empty())
    {
        return Some((static_icon_slug(name), name.to_string()));
    }
    None
}

pub fn resolve_exchange_id(
    item: &ParsedItem,
    currency_names: &HashMap<String, String>,
    currency_icons: &HashMap<String, String>,
) -> Option<String> {
    let eligible = item.rarity == ItemRarity::Currency
        || (item.affixes.is_empty()
            && item.item_level.is_none()
            && matches!(item.rarity, ItemRarity::Normal | ItemRarity::Other));
    if !eligible {
        return None;
    }

    let key = item.base_type.trim().to_ascii_lowercase();
    if let Some(id) = currency_names.get(&key) {
        return Some(id.clone());
    }

    let slug = static_icon_slug(&item.base_type);
    if currency_icons.contains_key(&slug) {
        return Some(slug);
    }

    if let Some(short) = slug.strip_suffix("-orb")
        && currency_icons.contains_key(short)
    {
        return Some(short.to_string());
    }

    None
}

pub struct TradeClient {
    agent: ureq::Agent,
    limiter: Arc<RateLimiter>,
    icon_cache: Mutex<HashMap<String, Vec<u8>>>,
    ninja_cache: Mutex<HashMap<String, NinjaLeagueCache>>,
}

impl TradeClient {
    pub fn new(config: &TradeConfig, limiter: Arc<RateLimiter>) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_millis(config.request_timeout_ms)))
            .user_agent(config.user_agent.clone())
            .http_status_as_error(false)
            .build()
            .into();

        Self {
            agent,
            limiter,
            icon_cache: Mutex::new(HashMap::new()),
            ninja_cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn fetch_leagues(&self) -> Result<Vec<LeagueInfo>, TradeError> {
        let url = format!("{TRADE2_BASE_URL}/data/leagues");
        let mut response = self
            .agent
            .get(&url)
            .call()
            .map_err(|err| TradeError::Http(err.to_string()))?;

        let status = response.status().as_u16();
        if status == 429 {
            self.sync_rate_headers(&response, "trade-data-request-limit");
            return Err(TradeError::RateLimited {
                wait_secs: parse_retry_after(&response).unwrap_or(10),
            });
        }
        if status != 200 {
            return Err(TradeError::ApiStatus {
                status,
                message: read_error_body(&mut response),
            });
        }

        let payload: LeaguesResponse = response
            .body_mut()
            .read_json()
            .map_err(|err| TradeError::Json(err.to_string()))?;

        let poe2_only: Vec<LeagueInfo> = payload
            .result
            .iter()
            .filter(|league| league.realm.eq_ignore_ascii_case("poe2"))
            .cloned()
            .collect();

        if !poe2_only.is_empty() {
            Ok(poe2_only)
        } else {
            Ok(payload.result)
        }
    }

    pub fn fetch_stats_raw(&self) -> Result<Vec<CachedStatGroup>, TradeError> {
        let url = format!("{TRADE2_BASE_URL}/data/stats");
        let mut response = self
            .agent
            .get(&url)
            .call()
            .map_err(|err| TradeError::Http(err.to_string()))?;

        let status = response.status().as_u16();
        if status == 429 {
            self.sync_rate_headers(&response, "trade-data-request-limit");
            return Err(TradeError::RateLimited {
                wait_secs: parse_retry_after(&response).unwrap_or(10),
            });
        }
        if status != 200 {
            return Err(TradeError::ApiStatus {
                status,
                message: read_error_body(&mut response),
            });
        }

        let payload: StatsResponse = response
            .body_mut()
            .read_json()
            .map_err(|err| TradeError::Json(err.to_string()))?;

        Ok(payload
            .result
            .into_iter()
            .map(|g| CachedStatGroup {
                id: g.id,
                entries: g
                    .entries
                    .into_iter()
                    .map(|e| CachedStatEntry {
                        id: e.id,
                        text: e.text,
                    })
                    .collect(),
            })
            .collect())
    }

    pub fn fetch_static_data(
        &self,
    ) -> Result<(HashMap<String, String>, HashMap<String, String>), TradeError> {
        let url = format!("{TRADE2_BASE_URL}/data/static");
        let mut response = self
            .agent
            .get(&url)
            .call()
            .map_err(|err| TradeError::Http(err.to_string()))?;

        let status = response.status().as_u16();
        if status == 429 {
            self.sync_rate_headers(&response, "trade-data-request-limit");
            return Err(TradeError::RateLimited {
                wait_secs: parse_retry_after(&response).unwrap_or(10),
            });
        }
        if status != 200 {
            return Err(TradeError::ApiStatus {
                status,
                message: read_error_body(&mut response),
            });
        }

        let payload: StaticDataResponse = response
            .body_mut()
            .read_json()
            .map_err(|err| TradeError::Json(err.to_string()))?;

        Ok(build_static_maps(payload.result))
    }

    pub fn fetch_all_metadata(&self) -> Result<CachedTradeMetadata, TradeError> {
        let leagues = self.fetch_leagues()?;
        std::thread::sleep(Duration::from_millis(250));
        let stat_groups = self.fetch_stats_raw()?;
        std::thread::sleep(Duration::from_millis(250));
        let (currency_icons, currency_names) = self.fetch_static_data()?;

        Ok(CachedTradeMetadata {
            fetched_at_unix_secs: unix_now_secs(),
            leagues,
            stat_groups,
            currency_icons,
            currency_names,
        })
    }

    pub fn divine_values_for_league(&self, league: &str) -> HashMap<String, f64> {
        let league_trimmed = league.trim();
        if league_trimmed.is_empty() {
            return HashMap::new();
        }
        let league_key = league_trimmed.to_ascii_lowercase();

        let cache = {
            let cached = self.ninja_cache.lock().ok().and_then(|guard| {
                guard
                    .get(&league_key)
                    .filter(|c| c.is_fresh())
                    .cloned()
            });
            if let Some(existing) = cached {
                existing
            } else {
                let mut fresh = NinjaLeagueCache {
                    fetched_at_unix_secs: unix_now_secs(),
                    loaded_extra_types: false,
                    primary_currency: "divine".to_string(),
                    rates: HashMap::new(),
                    by_id: HashMap::new(),
                    by_name: HashMap::new(),
                };
                if let Err(err) =
                    self.fetch_ninja_overview_into(league_trimmed, "Currency", &mut fresh)
                {
                    debug!(error = %err, league = %league_trimmed, "failed to load poe.ninja currency rates");
                    return HashMap::new();
                }
                if let Ok(mut guard) = self.ninja_cache.lock() {
                    guard.insert(league_key, fresh.clone());
                }
                fresh
            }
        };

        let mut values = HashMap::new();
        let primary = cache.primary_currency.to_ascii_lowercase();
        let divine_scale = if primary == "divine" {
            1.0
        } else {
            cache
                .rates
                .get("divine")
                .copied()
                .filter(|r| *r > 0.0)
                .unwrap_or(1.0)
        };

        values.insert("divine".to_string(), 1.0);
        for (cid, rate) in &cache.rates {
            if *rate > 0.0 {
                values.insert(cid.clone(), divine_scale / *rate);
            }
        }
        for (id, rec) in &cache.by_id {
            if rec.primary_value > 0.0 {
                values
                    .entry(id.clone())
                    .or_insert(rec.primary_value * divine_scale);
            }
        }
        values
    }

    pub fn lookup_ninja_currency(
        &self,
        league: &str,
        want_id: &str,
        display_name: &str,
        force_refresh: bool,
    ) -> Result<Option<NinjaCurrencyResult>, TradeError> {
        let league_trimmed = league.trim();
        if league_trimmed.is_empty() {
            return Err(TradeError::MissingLeague);
        }
        let league_key = league_trimmed.to_ascii_lowercase();

        // 1. Check fresh in-memory cache first.
        if !force_refresh
            && let Ok(guard) = self.ninja_cache.lock()
            && let Some(cache) = guard.get(&league_key)
            && cache.is_fresh()
            && let Some(rec) = cache.resolve_record(want_id, display_name)
        {
            return Ok(Some(cache.build_result(league_trimmed, rec)));
        }

        // 2. Ensure base "Currency" overview is loaded (or refreshed).
        let mut working_cache = {
            let guard = self
                .ninja_cache
                .lock()
                .map_err(|_| TradeError::Http("ninja cache lock poisoned".to_string()))?;
            if !force_refresh
                && let Some(existing) = guard.get(&league_key)
                && existing.is_fresh()
            {
                existing.clone()
            } else {
                drop(guard);
                let mut fresh = NinjaLeagueCache {
                    fetched_at_unix_secs: unix_now_secs(),
                    loaded_extra_types: false,
                    primary_currency: "divine".to_string(),
                    rates: HashMap::new(),
                    by_id: HashMap::new(),
                    by_name: HashMap::new(),
                };
                self.fetch_ninja_overview_into(league_trimmed, "Currency", &mut fresh)?;
                fresh
            }
        };

        // 3. If not found in "Currency" (e.g. Rune, Essence, Soul Core, Omen, Fragment), load extra categories once.
        if working_cache.resolve_record(want_id, display_name).is_none()
            && !working_cache.loaded_extra_types
        {
            for overview_type in POE_NINJA_EXTRA_TYPES {
                if let Err(err) =
                    self.fetch_ninja_overview_into(league_trimmed, overview_type, &mut working_cache)
                {
                    debug!(error = %err, overview_type, "skipped poe.ninja overview category");
                }
            }
            working_cache.loaded_extra_types = true;
        }

        let result = working_cache
            .resolve_record(want_id, display_name)
            .map(|rec| working_cache.build_result(league_trimmed, rec));

        if let Ok(mut guard) = self.ninja_cache.lock() {
            guard.insert(league_key, working_cache);
        }

        Ok(result)
    }

    fn fetch_ninja_overview_into(
        &self,
        league: &str,
        overview_type: &str,
        cache: &mut NinjaLeagueCache,
    ) -> Result<(), TradeError> {
        let url = format!(
            "{POE_NINJA_EXCHANGE_URL}?league={}&type={}",
            encode_url_segment(league),
            encode_url_segment(overview_type)
        );
        let mut resp = self
            .agent
            .get(&url)
            .call()
            .map_err(|err| TradeError::Http(err.to_string()))?;

        let status = resp.status().as_u16();
        if status != 200 {
            return Err(TradeError::ApiStatus {
                status,
                message: read_error_body(&mut resp),
            });
        }

        let body: NinjaOverviewResponse = resp
            .body_mut()
            .read_json()
            .map_err(|err| TradeError::Json(err.to_string()))?;

        if !body.core.primary.is_empty() {
            cache.primary_currency = body.core.primary.to_ascii_lowercase();
        }
        for (currency, rate) in body.core.rates {
            if rate > 0.0 {
                cache.rates.insert(currency.to_ascii_lowercase(), rate);
            }
        }

        let mut item_meta: HashMap<String, (String, String)> = HashMap::new();
        for item in body.core.items.into_iter().chain(body.items.into_iter()) {
            let id_lower = item.id.to_ascii_lowercase();
            let details = if item.details_id.is_empty() {
                id_lower.clone()
            } else {
                item.details_id
            };
            item_meta.entry(id_lower).or_insert((item.name, details));
        }

        for line in body.lines {
            let id_lower = line.id.to_ascii_lowercase();
            let (name, details_id) = item_meta
                .get(&id_lower)
                .cloned()
                .unwrap_or_else(|| (line.id.clone(), id_lower.clone()));

            let name_key = name.trim().to_ascii_lowercase();
            if !name_key.is_empty() {
                cache.by_name.entry(name_key).or_insert_with(|| id_lower.clone());
            }

            cache.by_id.insert(
                id_lower.clone(),
                NinjaItemRecord {
                    id: id_lower,
                    name,
                    details_id,
                    overview_type: overview_type.to_string(),
                    primary_value: line.primary_value,
                    volume_primary: line.volume_primary_value,
                    change_7d_pct: line.sparkline.and_then(|s| s.total_change),
                },
            );
        }

        Ok(())
    }

    pub fn search_and_fetch(
        &self,
        league: &str,
        item: &ParsedItem,
        filters: &[AffixFilter],
        base_filters: &BaseSearchFilters,
        stat_index: &StatIndex,
        max_listings: usize,
        status: TradeStatus,
    ) -> Result<TradeSearchResult, TradeError> {
        let league_trimmed = league.trim();
        if league_trimmed.is_empty() {
            return Err(TradeError::MissingLeague);
        }

        let (payload, unmatched_templates) =
            build_search_payload(item, filters, base_filters, stat_index, status);
        let unmatched_filters = unmatched_templates.len();
        if !filters.is_empty() && unmatched_filters == filters.len() {
            return Err(TradeError::UnmatchedFilters {
                templates: unmatched_templates,
            });
        }

        // Ensure both search and fetch policies have headroom before spending a search request.
        self.limiter
            .check_available(POLICY_FETCH)
            .map_err(|blocked| TradeError::RateLimited {
                wait_secs: blocked.wait_secs,
            })?;
        self.acquire_slot(POLICY_SEARCH)?;
        let search_url = format!(
            "{TRADE2_BASE_URL}/search/poe2/{}",
            encode_url_segment(league_trimmed)
        );
        debug!(
            league = %league_trimmed,
            query = %payload["query"],
            "submitting trade search"
        );

        let mut search_resp = self
            .agent
            .post(&search_url)
            .send_json(&payload)
            .map_err(|err| TradeError::Http(err.to_string()))?;
        self.sync_rate_headers(&search_resp, POLICY_SEARCH);

        let search_status = search_resp.status().as_u16();
        if search_status == 429 {
            return Err(TradeError::RateLimited {
                wait_secs: parse_retry_after(&search_resp).unwrap_or(10),
            });
        }
        if search_status != 200 {
            return Err(TradeError::ApiStatus {
                status: search_status,
                message: read_error_body(&mut search_resp),
            });
        }

        let search_body: SearchResponse = search_resp
            .body_mut()
            .read_json()
            .map_err(|err| TradeError::Json(err.to_string()))?;

        let batch_size = max_listings.clamp(1, 10);
        let batch_ids: Vec<&str> = search_body
            .result
            .iter()
            .take(batch_size)
            .map(String::as_str)
            .collect();

        if batch_ids.is_empty() {
            return Ok(TradeSearchResult {
                total: search_body.total,
                query_id: search_body.id,
                league: league_trimmed.to_string(),
                listings: Vec::new(),
                item_icon: None,
                unmatched_filters,
            });
        }

        self.acquire_slot(POLICY_FETCH)?;

        let fetch_url = format!(
            "{TRADE2_BASE_URL}/fetch/{}?query={}&realm=poe2",
            batch_ids.join(","),
            encode_url_segment(&search_body.id)
        );

        let mut fetch_resp = self
            .agent
            .get(&fetch_url)
            .call()
            .map_err(|err| TradeError::Http(err.to_string()))?;
        self.sync_rate_headers(&fetch_resp, POLICY_FETCH);

        let fetch_status = fetch_resp.status().as_u16();
        if fetch_status == 429 {
            return Err(TradeError::RateLimited {
                wait_secs: parse_retry_after(&fetch_resp).unwrap_or(10),
            });
        }
        if fetch_status != 200 {
            return Err(TradeError::ApiStatus {
                status: fetch_status,
                message: read_error_body(&mut fetch_resp),
            });
        }

        let fetch_body: FetchResponse = fetch_resp
            .body_mut()
            .read_json()
            .map_err(|err| TradeError::Json(err.to_string()))?;

        let mut item_icon: Option<String> = None;
        let mut listings = Vec::new();
        for entry in fetch_body.result.into_iter().flatten() {
            if item_icon.is_none() {
                item_icon = entry.item.icon.clone();
            }
            let instant_buyout =
                status == TradeStatus::Securable || entry.listing.is_instant_buyout();
            if let Some(price) = entry.listing.price {
                let item_name = if !entry.item.name.is_empty() {
                    format!("{} ({})", entry.item.name, entry.item.type_line)
                } else {
                    entry.item.type_line
                };
                let mods: Vec<String> = entry
                    .item
                    .enchant_mods
                    .iter()
                    .chain(entry.item.implicit_mods.iter())
                    .chain(entry.item.rune_mods.iter())
                    .chain(entry.item.fractured_mods.iter())
                    .chain(entry.item.explicit_mods.iter())
                    .chain(entry.item.desecrated_mods.iter())
                    .filter_map(Value::as_str)
                    .map(crate::parser::strip_bracket_markup)
                    .filter(|m| !m.is_empty())
                    .collect();
                let whisper = entry
                    .listing
                    .whisper
                    .as_ref()
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|w| !w.is_empty())
                    .map(str::to_string);
                listings.push(TradeListing {
                    price_amount: price.amount,
                    price_currency: price.currency,
                    seller: entry.listing.account.name,
                    indexed: entry.listing.indexed,
                    item_name,
                    item_icon: entry.item.icon,
                    ilvl: entry.item.ilvl,
                    instant_buyout,
                    whisper,
                    mods,
                });
            }
        }

        Ok(TradeSearchResult {
            total: search_body.total,
            query_id: search_body.id,
            league: league_trimmed.to_string(),
            listings,
            item_icon,
            unmatched_filters,
        })
    }

    pub fn fetch_icon_bytes(&self, url: &str) -> Result<Vec<u8>, TradeError> {
        if let Ok(cache) = self.icon_cache.lock()
            && let Some(bytes) = cache.get(url)
        {
            return Ok(bytes.clone());
        }

        let mut response = self
            .agent
            .get(url)
            .call()
            .map_err(|err| TradeError::Http(err.to_string()))?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(TradeError::ApiStatus {
                status,
                message: format!("icon fetch returned HTTP {status}"),
            });
        }

        let bytes = response
            .body_mut()
            .read_to_vec()
            .map_err(|err| TradeError::Http(err.to_string()))?;

        if let Ok(mut cache) = self.icon_cache.lock() {
            cache.insert(url.to_string(), bytes.clone());
        }
        Ok(bytes)
    }

    fn acquire_slot(&self, policy: &str) -> Result<(), TradeError> {
        self.limiter
            .try_acquire(policy)
            .map(|_| ())
            .map_err(|blocked| TradeError::RateLimited {
                wait_secs: blocked.wait_secs,
            })
    }

    fn sync_rate_headers(&self, response: &ureq::http::Response<ureq::Body>, fallback_policy: &str) {
        let headers = response.headers();
        let policy = headers
            .get("x-rate-limit-policy")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_policy);

        let rules_csv = headers
            .get("x-rate-limit-rules")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("Ip,Account");

        let mut rule_pairs: Vec<(String, String)> = Vec::new();
        for rule in rules_csv.split(',').map(str::trim).filter(|r| !r.is_empty()) {
            let lower = rule.to_ascii_lowercase();
            let limit_name = format!("x-rate-limit-{lower}");
            let state_name = format!("x-rate-limit-{lower}-state");
            if let (Some(limit_val), Some(state_val)) = (
                headers.get(limit_name.as_str()).and_then(|v| v.to_str().ok()),
                headers.get(state_name.as_str()).and_then(|v| v.to_str().ok()),
            ) {
                rule_pairs.push((limit_val.to_string(), state_val.to_string()));
            }
        }

        let borrowed: Vec<(&str, &str)> = rule_pairs
            .iter()
            .map(|(l, s)| (l.as_str(), s.as_str()))
            .collect();
        let retry_after = parse_retry_after(response);

        if response.status().as_u16() == 429 {
            let rate_headers: Vec<(String, String)> = headers
                .iter()
                .filter_map(|(k, v)| {
                    let name = k.as_str().to_ascii_lowercase();
                    if name.starts_with("x-rate-limit") || name == "retry-after" || name == "server" {
                        Some((name, v.to_str().unwrap_or("<non-utf8>").to_string()))
                    } else {
                        None
                    }
                })
                .collect();
            warn!(
                policy = %policy,
                fallback_policy = %fallback_policy,
                retry_after = ?retry_after,
                rules = ?rule_pairs,
                headers = ?rate_headers,
                "received HTTP 429 from PoE 2 Trade API"
            );
        }

        // Always update the canonical endpoint policy so acquire_slot stays in sync even if
        // GGG returns a different x-rate-limit-policy header string.
        self.limiter
            .update_policy_from_headers(fallback_policy, &borrowed, retry_after);
        if policy != fallback_policy {
            self.limiter
                .update_policy_from_headers(policy, &borrowed, retry_after);
        }
    }
}

fn parse_retry_after(response: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn read_error_body(response: &mut ureq::http::Response<ureq::Body>) -> String {
    let raw = response
        .body_mut()
        .read_to_string()
        .unwrap_or_else(|_| "unknown error".to_string());
    summarize_error_body(&raw)
}

fn summarize_error_body(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "empty error response".to_string();
    }

    // Parse structured GGG JSON errors like {"error": {"message": "..."}}.
    if trimmed.starts_with('{')
        && let Ok(val) = serde_json::from_str::<Value>(trimmed)
        && let Some(msg) = val
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
    {
        return clamp_single_line(msg, 180);
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("<!doctype") || lower.starts_with("<html") || lower.contains("</html>") {
        if let Some(title) = extract_html_title(trimmed) {
            return clamp_single_line(&title, 180);
        }
        return "upstream server returned an HTML error page (temporary outage)".to_string();
    }

    clamp_single_line(trimmed, 180)
}

fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start_tag = lower.find("<title")?;
    let after_open = html[start_tag..].find('>')? + start_tag + 1;
    let end_tag = lower[after_open..].find("</title>")? + after_open;
    let title = html[after_open..end_tag].trim();
    if title.is_empty() {
        None
    } else {
        Some(title.to_string())
    }
}

fn clamp_single_line(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let truncated: String = collapsed.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{truncated}...")
    }
}

pub fn normalize_stat_text(text: &str) -> String {
    text.trim()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn normalize_stat_sign(normalized: &str) -> String {
    normalized.replace("+#", "#").replace("-#", "#")
}

fn normalize_stat_plural(normalized: &str) -> String {
    normalized
        .split_whitespace()
        .map(|word| {
            if word.len() > 3 && word.ends_with('s') && !word.ends_with("ss") {
                &word[..word.len() - 1]
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_stat_scope(normalized: &str) -> String {
    let trimmed = normalized
        .strip_suffix(" (local)")
        .or_else(|| normalized.strip_suffix(" (global)"))
        .unwrap_or(normalized);
    trimmed.trim_end().to_string()
}

fn invert_stat_polarity(template: &str) -> Option<String> {
    let mut changed = false;
    let swapped: Vec<&str> = template
        .split_whitespace()
        .map(|word| {
            let replacement = match word.to_ascii_lowercase().as_str() {
                "reduced" => Some("increased"),
                "increased" => Some("reduced"),
                "less" => Some("more"),
                "more" => Some("less"),
                "slower" => Some("faster"),
                "faster" => Some("slower"),
                "shorter" => Some("longer"),
                "longer" => Some("shorter"),
                _ => None,
            };
            if let Some(alt) = replacement {
                changed = true;
                alt
            } else {
                word
            }
        })
        .collect();

    if changed {
        Some(swapped.join(" "))
    } else {
        None
    }
}

pub fn trade_website_url(league: &str, query_id: &str) -> String {
    format!(
        "{TRADE2_WEB_BASE_URL}/{}/{}",
        encode_url_segment(league.trim()),
        encode_url_segment(query_id.trim())
    )
}

pub fn poe_ninja_item_url(league: &str, overview_type: &str, details_id: &str) -> String {
    let league_slug = static_icon_slug(league);
    let type_slug = overview_type.trim().to_ascii_lowercase();
    format!(
        "{POE_NINJA_WEB_BASE_URL}/{}/{}/{}",
        encode_url_segment(&league_slug),
        encode_url_segment(&type_slug),
        encode_url_segment(details_id.trim())
    )
}

pub fn encode_url_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

pub fn item_class_to_trade_category(item_class: &str) -> Option<&'static str> {
    match item_class.trim().to_ascii_lowercase().as_str() {
        "body armours" => Some("armour.chest"),
        "helmets" => Some("armour.helmet"),
        "gloves" => Some("armour.gloves"),
        "boots" => Some("armour.boots"),
        "shields" => Some("armour.shield"),
        "foci" => Some("armour.focus"),
        "bucklers" => Some("armour.buckler"),
        "quivers" => Some("armour.quiver"),
        "rings" => Some("accessory.ring"),
        "amulets" => Some("accessory.amulet"),
        "belts" => Some("accessory.belt"),
        "bows" => Some("weapon.bow"),
        "crossbows" => Some("weapon.crossbow"),
        "quarterstaves" => Some("weapon.warstaff"),
        "staves" => Some("weapon.staff"),
        "wands" => Some("weapon.wand"),
        "sceptres" => Some("weapon.sceptre"),
        "one hand maces" => Some("weapon.onemace"),
        "two hand maces" => Some("weapon.twomace"),
        "one hand swords" => Some("weapon.onesword"),
        "two hand swords" => Some("weapon.twosword"),
        "one hand axes" => Some("weapon.oneaxe"),
        "two hand axes" => Some("weapon.twoaxe"),
        "daggers" => Some("weapon.dagger"),
        "claws" => Some("weapon.claw"),
        "spears" => Some("weapon.spear"),
        "flails" => Some("weapon.flail"),
        "talismans" => Some("weapon.talisman"),
        "life flasks" => Some("flask.life"),
        "mana flasks" => Some("flask.mana"),
        "charms" => Some("flask.charm"),
        "jewels" => Some("jewel"),
        "skill gems" => Some("gem.activegem"),
        "support gems" => Some("gem.supportgem"),
        "meta gems" => Some("gem.metagem"),
        "waystones" => Some("map.waystone"),
        "tablets" => Some("map.tablet"),
        "relics" => Some("sanctum.relic"),
        _ => None,
    }
}

pub fn build_search_payload(
    item: &ParsedItem,
    filters: &[AffixFilter],
    base_filters: &BaseSearchFilters,
    stat_index: &StatIndex,
    status: TradeStatus,
) -> (Value, Vec<String>) {
    let mut query = serde_json::Map::new();
    query.insert(
        "status".to_string(),
        json!({ "option": status.api_option() }),
    );

    if item.rarity == ItemRarity::Unique
        && let Some(name) = &item.name
        && !name.is_empty()
    {
        query.insert("name".to_string(), json!(name));
    }

    let mut type_filter_entries = serde_json::Map::new();
    if base_filters.match_base || matches!(item.rarity, ItemRarity::Unique | ItemRarity::Gem) {
        if !item.base_type.is_empty() {
            query.insert("type".to_string(), json!(item.base_type));
        }
    } else if let Some(category) = item_class_to_trade_category(&item.item_class) {
        type_filter_entries.insert("category".to_string(), json!({ "option": category }));
    } else if !item.base_type.is_empty() {
        query.insert("type".to_string(), json!(item.base_type));
    }

    if let Some(rarity_opt) = base_filters.rarity_option {
        type_filter_entries.insert("rarity".to_string(), json!({ "option": rarity_opt }));
    } else if base_filters.non_unique_only {
        type_filter_entries.insert("rarity".to_string(), json!({ "option": "nonunique" }));
    }
    if let Some(bounds) = base_filters.item_level
        && !bounds.is_empty()
    {
        type_filter_entries.insert("ilvl".to_string(), numeric_bounds_json(bounds));
    }
    if let Some(bounds) = base_filters.quality
        && !bounds.is_empty()
    {
        type_filter_entries.insert("quality".to_string(), numeric_bounds_json(bounds));
    }

    let mut equip_entries = serde_json::Map::new();
    insert_u32_filter(&mut equip_entries, "ar", base_filters.armour);
    insert_u32_filter(&mut equip_entries, "ev", base_filters.evasion);
    insert_u32_filter(&mut equip_entries, "es", base_filters.energy_shield);
    insert_u32_filter(&mut equip_entries, "block", base_filters.block_chance);
    insert_u32_filter(&mut equip_entries, "spirit", base_filters.spirit);
    if item.rarity != ItemRarity::Gem {
        insert_u32_filter(&mut equip_entries, "rune_sockets", base_filters.sockets);
    }
    insert_f64_filter(&mut equip_entries, "pdps", base_filters.physical_dps);
    insert_f64_filter(&mut equip_entries, "edps", base_filters.elemental_dps);
    insert_f64_filter(&mut equip_entries, "dps", base_filters.total_dps);
    insert_f64_filter(&mut equip_entries, "aps", base_filters.attacks_per_second);
    insert_f64_filter(&mut equip_entries, "crit", base_filters.crit_chance);

    let mut req_entries = serde_json::Map::new();
    insert_u32_filter(&mut req_entries, "lvl", base_filters.required_level);

    let mut misc_entries = serde_json::Map::new();
    insert_u32_filter(&mut misc_entries, "gem_level", base_filters.gem_level);
    if item.rarity == ItemRarity::Gem {
        insert_u32_filter(&mut misc_entries, "gem_sockets", base_filters.sockets);
    }
    insert_bool_option(&mut misc_entries, "corrupted", base_filters.corrupted);
    insert_bool_option(&mut misc_entries, "mirrored", base_filters.mirrored);
    insert_bool_option(&mut misc_entries, "identified", base_filters.identified);

    let mut map_entries = serde_json::Map::new();
    insert_u32_filter(&mut map_entries, "map_tier", base_filters.waystone_tier);

    let mut query_filters = serde_json::Map::new();
    if !type_filter_entries.is_empty() {
        query_filters.insert(
            "type_filters".to_string(),
            json!({ "filters": Value::Object(type_filter_entries) }),
        );
    }
    if !equip_entries.is_empty() {
        query_filters.insert(
            "equipment_filters".to_string(),
            json!({ "filters": Value::Object(equip_entries) }),
        );
    }
    if !req_entries.is_empty() {
        query_filters.insert(
            "req_filters".to_string(),
            json!({ "filters": Value::Object(req_entries) }),
        );
    }
    if !misc_entries.is_empty() {
        query_filters.insert(
            "misc_filters".to_string(),
            json!({ "filters": Value::Object(misc_entries) }),
        );
    }
    if !map_entries.is_empty() {
        query_filters.insert(
            "map_filters".to_string(),
            json!({ "filters": Value::Object(map_entries) }),
        );
    }
    if !query_filters.is_empty() {
        query.insert("filters".to_string(), Value::Object(query_filters));
    }

    let mut merged_filters: Vec<(String, Option<f64>, Option<f64>)> = Vec::new();
    let mut unmatched_templates = Vec::new();

    for filter in filters {
        let Some(matched) = stat_index.lookup(filter.kind, &filter.stat_template) else {
            warn!(
                kind = ?filter.kind,
                stat_template = %filter.stat_template,
                "checked affix did not match any PoE 2 trade stat"
            );
            unmatched_templates.push(filter.stat_template.clone());
            continue;
        };

        let (api_min, api_max) = if matched.negated {
            (filter.max.map(|v| -v), filter.min.map(|v| -v))
        } else {
            (filter.min, filter.max)
        };

        debug!(
            kind = ?filter.kind,
            stat_template = %filter.stat_template,
            stat_id = %matched.id,
            negated = matched.negated,
            min = ?api_min,
            max = ?api_max,
            "matched affix to PoE 2 trade stat"
        );

        // Trade 2 indexes identical stat IDs on an item as a single summed value (e.g. prefix + suffix
        // Rarity or hybrid Armour/Life), so duplicate checked stat IDs must sum their bounds.
        if let Some((_, existing_min, existing_max)) =
            merged_filters.iter_mut().find(|(id, _, _)| id == matched.id)
        {
            *existing_min = match (*existing_min, api_min) {
                (Some(a), Some(b)) => Some(a + b),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            *existing_max = match (*existing_max, api_max) {
                (Some(a), Some(b)) => Some(a + b),
                _ => None,
            };
        } else {
            merged_filters.push((matched.id.to_string(), api_min, api_max));
        }
    }

    let stat_filters: Vec<Value> = merged_filters
        .into_iter()
        .map(|(id, api_min, api_max)| {
            let mut value_obj = serde_json::Map::new();
            if let Some(min) = api_min {
                value_obj.insert("min".to_string(), json!(min));
            }
            if let Some(max) = api_max {
                value_obj.insert("max".to_string(), json!(max));
            }
            json!({
                "id": id,
                "value": Value::Object(value_obj),
                "disabled": false
            })
        })
        .collect();

    query.insert(
        "stats".to_string(),
        json!([{
            "type": "and",
            "filters": stat_filters
        }]),
    );

    (
        json!({
            "query": Value::Object(query),
            "sort": { "price": "asc" }
        }),
        unmatched_templates,
    )
}

fn insert_bool_option(
    map: &mut serde_json::Map<String, Value>,
    key: &str,
    value: Option<bool>,
) {
    if let Some(flag) = value {
        map.insert(
            key.to_string(),
            json!({ "option": if flag { "true" } else { "false" } }),
        );
    }
}

fn insert_u32_filter(
    map: &mut serde_json::Map<String, Value>,
    key: &str,
    bounds: Option<NumericBounds>,
) {
    if let Some(b) = bounds
        && !b.is_empty()
    {
        map.insert(key.to_string(), numeric_bounds_json(b));
    }
}

fn insert_f64_filter(
    map: &mut serde_json::Map<String, Value>,
    key: &str,
    bounds: Option<FloatBounds>,
) {
    if let Some(b) = bounds
        && !b.is_empty()
    {
        let mut obj = serde_json::Map::new();
        if let Some(min) = b.min {
            obj.insert("min".to_string(), json!(min));
        }
        if let Some(max) = b.max {
            obj.insert("max".to_string(), json!(max));
        }
        map.insert(key.to_string(), Value::Object(obj));
    }
}

fn numeric_bounds_json(bounds: NumericBounds) -> Value {
    let mut obj = serde_json::Map::new();
    if let Some(min) = bounds.min {
        obj.insert("min".to_string(), json!(min));
    }
    if let Some(max) = bounds.max {
        obj.insert("max".to_string(), json!(max));
    }
    Value::Object(obj)
}

fn build_stat_index(groups: Vec<StatGroup>) -> StatIndex {
    let mut index = StatIndex::default();
    for group in groups {
        let group_kind = match group.id.to_ascii_lowercase().as_str() {
            "implicit" => Some(AffixKind::Implicit),
            "explicit" => Some(AffixKind::Explicit),
            "enchant" => Some(AffixKind::Enchant),
            "rune" => Some(AffixKind::Rune),
            "fractured" => Some(AffixKind::Fractured),
            "crafted" => Some(AffixKind::Crafted),
            "desecrated" => Some(AffixKind::Desecrated),
            "sanctum" => Some(AffixKind::Sanctum),
            "pseudo" => Some(AffixKind::Pseudo),
            _ => None,
        };

        for entry in group.entries {
            index.insert(group_kind, &entry.text, &entry.id);
        }
    }
    index
}

pub fn resolve_poecdn_url(image_path: &str) -> Option<String> {
    let trimmed = image_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        Some(trimmed.to_string())
    } else if trimmed.starts_with('/') {
        Some(format!("{POECDN_ORIGIN}{trimmed}"))
    } else {
        Some(format!("{POECDN_ORIGIN}/{trimmed}"))
    }
}

fn build_static_maps(
    groups: Vec<StaticGroup>,
) -> (HashMap<String, String>, HashMap<String, String>) {
    let mut icons = HashMap::new();
    let mut names = HashMap::new();
    for group in groups {
        for entry in group.entries {
            let id_lower = entry.id.to_ascii_lowercase();
            if let Some(image) = entry.image.as_deref().and_then(resolve_poecdn_url) {
                icons.entry(id_lower.clone()).or_insert(image);
            }
            if let Some(text) = entry.text {
                let text_key = text.trim().to_ascii_lowercase();
                if !text_key.is_empty() {
                    names.entry(text_key).or_insert(id_lower);
                }
            }
        }
    }
    (icons, names)
}

#[derive(Deserialize)]
struct StaticDataResponse {
    #[serde(default)]
    result: Vec<StaticGroup>,
}

#[derive(Deserialize)]
struct StaticGroup {
    #[serde(default)]
    entries: Vec<StaticEntry>,
}

#[derive(Deserialize)]
struct StaticEntry {
    id: String,
    text: Option<String>,
    image: Option<String>,
}

#[derive(Deserialize)]
struct NinjaOverviewResponse {
    #[serde(default)]
    core: NinjaCore,
    #[serde(default)]
    lines: Vec<NinjaLine>,
    #[serde(default)]
    items: Vec<NinjaItemMeta>,
}

#[derive(Default, Deserialize)]
struct NinjaCore {
    #[serde(default)]
    primary: String,
    #[serde(default)]
    rates: HashMap<String, f64>,
    #[serde(default)]
    items: Vec<NinjaItemMeta>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NinjaItemMeta {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    details_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NinjaLine {
    id: String,
    #[serde(default)]
    primary_value: f64,
    #[serde(default)]
    volume_primary_value: Option<f64>,
    #[serde(default)]
    sparkline: Option<NinjaSparkline>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NinjaSparkline {
    #[serde(default)]
    total_change: Option<f64>,
}

#[derive(Deserialize)]
struct LeaguesResponse {
    #[serde(default)]
    result: Vec<LeagueInfo>,
}

#[derive(Deserialize)]
struct StatsResponse {
    #[serde(default)]
    result: Vec<StatGroup>,
}

#[derive(Deserialize)]
struct StatGroup {
    #[serde(default)]
    id: String,
    #[serde(default)]
    entries: Vec<StatEntry>,
}

#[derive(Deserialize)]
struct StatEntry {
    id: String,
    text: String,
}

#[derive(Deserialize)]
struct SearchResponse {
    id: String,
    #[serde(default)]
    result: Vec<String>,
    #[serde(default)]
    total: u64,
}

#[derive(Deserialize)]
struct FetchResponse {
    #[serde(default)]
    result: Vec<Option<FetchEntry>>,
}

#[derive(Deserialize)]
struct FetchEntry {
    listing: FetchListing,
    item: FetchItem,
}

#[derive(Deserialize)]
struct FetchListing {
    #[serde(default)]
    indexed: String,
    #[serde(default)]
    account: FetchAccount,
    price: Option<FetchPrice>,
    #[serde(default)]
    fee: Option<u64>,
    #[serde(default)]
    hideout_token: Option<String>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    whisper: Option<Value>,
}

impl FetchListing {
    fn is_instant_buyout(&self) -> bool {
        self.fee.is_some()
            || self.hideout_token.as_deref().is_some_and(|t| !t.is_empty())
            || self.method.as_deref().is_some_and(|m| {
                m.eq_ignore_ascii_case("merchant") || m.eq_ignore_ascii_case("securable")
            })
    }
}

#[derive(Default, Deserialize)]
struct FetchAccount {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct FetchPrice {
    amount: f64,
    currency: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FetchItem {
    #[serde(default)]
    name: String,
    #[serde(default)]
    type_line: String,
    icon: Option<String>,
    ilvl: Option<u32>,
    #[serde(default)]
    enchant_mods: Vec<Value>,
    #[serde(default)]
    implicit_mods: Vec<Value>,
    #[serde(default)]
    rune_mods: Vec<Value>,
    #[serde(default)]
    fractured_mods: Vec<Value>,
    #[serde(default)]
    explicit_mods: Vec<Value>,
    #[serde(default)]
    desecrated_mods: Vec<Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_poe2_item;

    #[test]
    fn encodes_league_names_with_spaces() {
        assert_eq!(
            encode_url_segment("Dawn of the Hunt"),
            "Dawn%20of%20the%20Hunt"
        );
        assert_eq!(encode_url_segment("Standard"), "Standard");
    }

    #[test]
    fn builds_trade2_search_payload_from_checked_affixes() {
        let item = parse_poe2_item(
            "Item Class: Rings\nRarity: Rare\nDoom Band\nRuby Ring\n--------\n+90(85-95) to maximum Life\n",
        );
        let mut index = StatIndex::default();
        index.insert(
            Some(AffixKind::Explicit),
            "# to maximum Life",
            "explicit.stat_3299347043",
        );

        let filters = vec![AffixFilter {
            kind: AffixKind::Explicit,
            stat_template: "+# to maximum Life".to_string(),
            min: Some(85.0),
            max: Some(105.0),
        }];

        let base_filters = BaseSearchFilters {
            match_base: true,
            item_level: Some(NumericBounds {
                min: Some(75),
                max: None,
            }),
            required_level: Some(NumericBounds {
                min: Some(50),
                max: Some(65),
            }),
            ..BaseSearchFilters::default()
        };

        let (payload, unmatched) = build_search_payload(
            &item,
            &filters,
            &base_filters,
            &index,
            TradeStatus::Securable,
        );
        assert!(unmatched.is_empty());
        assert_eq!(payload["query"]["status"]["option"], "securable");
        assert_eq!(
            payload["query"]["filters"]["type_filters"]["filters"]["ilvl"]["min"],
            75
        );
        assert_eq!(
            payload["query"]["filters"]["req_filters"]["filters"]["lvl"]["min"],
            50
        );
        assert_eq!(
            payload["query"]["filters"]["req_filters"]["filters"]["lvl"]["max"],
            65
        );
        assert_eq!(payload["query"]["type"], "Ruby Ring");
        assert!(payload["query"].get("name").is_none());
        assert_eq!(
            payload["query"]["stats"][0]["filters"][0]["id"],
            "explicit.stat_3299347043"
        );
        assert_eq!(
            payload["query"]["stats"][0]["filters"][0]["value"]["min"],
            85.0
        );
        assert_eq!(
            payload["query"]["stats"][0]["filters"][0]["value"]["max"],
            105.0
        );
    }

    #[test]
    fn resolves_poecdn_relative_and_absolute_icon_urls() {
        assert_eq!(
            resolve_poecdn_url("/gen/image/divine.png").as_deref(),
            Some("https://web.poecdn.com/gen/image/divine.png")
        );
        assert_eq!(
            resolve_poecdn_url("https://web.poecdn.com/gen/image/exalt.png").as_deref(),
            Some("https://web.poecdn.com/gen/image/exalt.png")
        );
        assert_eq!(resolve_poecdn_url(""), None);
    }

    #[test]
    fn builds_poe2_trade_website_url() {
        assert_eq!(
            trade_website_url("Dawn of the Hunt", "AbCd1234"),
            "https://www.pathofexile.com/trade2/search/poe2/Dawn%20of%20the%20Hunt/AbCd1234"
        );
    }

    #[test]
    fn matches_stats_across_sign_plural_scope_and_kind_variants() {
        let mut index = StatIndex::default();
        index.insert(
            Some(AffixKind::Explicit),
            "#% to Fire Resistance",
            "explicit.stat_3372524247",
        );
        index.insert(
            Some(AffixKind::Fractured),
            "#% to Fire Resistance",
            "fractured.stat_3372524247",
        );
        index.insert(
            Some(AffixKind::Explicit),
            "Has # Charm Slot",
            "explicit.stat_1416292992",
        );
        index.insert(
            Some(AffixKind::Explicit),
            "#% increased Armour (Local)",
            "explicit.stat_1062208444",
        );
        index.insert(
            Some(AffixKind::Explicit),
            "Legacy of Sulphur",
            "explicit.stat_264262054|13",
        );

        assert_eq!(
            index.lookup(AffixKind::Explicit, "+#% to Fire Resistance"),
            Some(StatMatch {
                id: "explicit.stat_3372524247",
                negated: false,
            })
        );
        assert_eq!(
            index.lookup(AffixKind::Fractured, "+#% to Fire Resistance"),
            Some(StatMatch {
                id: "fractured.stat_3372524247",
                negated: false,
            })
        );
        assert_eq!(
            index.lookup(AffixKind::Explicit, "Has # Charm Slots"),
            Some(StatMatch {
                id: "explicit.stat_1416292992",
                negated: false,
            })
        );
        assert_eq!(
            index.lookup(AffixKind::Explicit, "#% increased Armour"),
            Some(StatMatch {
                id: "explicit.stat_1062208444",
                negated: false,
            })
        );
        assert_eq!(
            index.lookup(AffixKind::Explicit, "Legacy of Sulphur"),
            Some(StatMatch {
                id: "explicit.stat_264262054|13",
                negated: false,
            })
        );
    }

    #[test]
    fn matches_inverse_polarity_stats_and_negates_swaps_bounds() {
        let mut index = StatIndex::default();
        index.insert(
            Some(AffixKind::Explicit),
            "#% increased Mana Recovery from Flasks",
            "explicit.stat_2222186378",
        );
        index.insert(
            Some(AffixKind::Explicit),
            "#% reduced Attribute Requirements",
            "explicit.stat_3639275092",
        );

        // Direct "reduced" stat in API stays non-negated.
        assert_eq!(
            index.lookup(AffixKind::Explicit, "#% reduced Attribute Requirements"),
            Some(StatMatch {
                id: "explicit.stat_3639275092",
                negated: false,
            })
        );

        // Inverted "reduced" stat maps to the canonical "increased" ID with negated = true.
        assert_eq!(
            index.lookup(
                AffixKind::Explicit,
                "#% reduced Mana Recovery from Flasks"
            ),
            Some(StatMatch {
                id: "explicit.stat_2222186378",
                negated: true,
            })
        );

        // Substring words like "useless" are not rewritten.
        assert_eq!(invert_stat_polarity("useless flask"), None);

        let item = parse_poe2_item(
            "Item Class: Mana Flasks\nRarity: Unique\nLavianga's Spirits\nUltimate Mana Flask\n",
        );
        let filters = vec![AffixFilter {
            kind: AffixKind::Explicit,
            stat_template: "#% reduced Mana Recovery from Flasks".to_string(),
            min: Some(30.0),
            max: Some(50.0),
        }];

        let (payload, unmatched) = build_search_payload(
            &item,
            &filters,
            &BaseSearchFilters::default(),
            &index,
            TradeStatus::Available,
        );
        assert!(unmatched.is_empty());
        assert_eq!(
            payload["query"]["stats"][0]["filters"][0]["id"],
            "explicit.stat_2222186378"
        );
        assert_eq!(
            payload["query"]["stats"][0]["filters"][0]["value"]["min"],
            -50.0
        );
        assert_eq!(
            payload["query"]["stats"][0]["filters"][0]["value"]["max"],
            -30.0
        );
    }

    #[test]
    fn rejects_search_when_all_checked_filters_are_unmatched() {
        let limiter = Arc::new(RateLimiter::new());
        let client = TradeClient::new(&TradeConfig::default(), limiter);
        let item = parse_poe2_item(
            "Item Class: Belts\nRarity: Unique\nExample Belt\nUtility Belt\n",
        );
        let filters = vec![AffixFilter {
            kind: AffixKind::Explicit,
            stat_template: "Nonexistent Stat Line".to_string(),
            min: None,
            max: None,
        }];
        let err = client
            .search_and_fetch(
                "Standard",
                &item,
                &filters,
                &BaseSearchFilters::default(),
                &StatIndex::default(),
                10,
                TradeStatus::Available,
            )
            .expect_err("expected unmatched filters error");
        assert!(matches!(err, TradeError::UnmatchedFilters { .. }));
    }

    #[test]
    fn formats_icon_cache_filenames_and_static_slugs() {
        assert_eq!(
            sanitize_icon_cache_filename("unique:kalandra's touch"),
            "unique_kalandra_s_touch"
        );
        assert_eq!(static_icon_slug("Desert Rune"), "desert-rune");
        assert_eq!(
            static_icon_slug("Hedgewitch Assandra's Rune of Wisdom"),
            "hedgewitch-assandras-rune-of-wisdom"
        );
    }

    #[test]
    fn uses_category_and_equipment_filters_when_match_base_is_unchecked() {
        let item = parse_poe2_item(
            "Item Class: Body Armours\nRarity: Rare\nDoom Coat\nExpert Hexer's Robe\n--------\nEnergy Shield: 350\n",
        );
        let base_filters = BaseSearchFilters {
            match_base: false,
            energy_shield: Some(NumericBounds {
                min: Some(300),
                max: None,
            }),
            quality: Some(NumericBounds {
                min: Some(20),
                max: None,
            }),
            ..BaseSearchFilters::default()
        };

        let (payload, unmatched) = build_search_payload(
            &item,
            &[],
            &base_filters,
            &StatIndex::default(),
            TradeStatus::Available,
        );
        assert!(unmatched.is_empty());
        assert!(payload["query"].get("type").is_none());
        assert_eq!(
            payload["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "armour.chest"
        );
        assert_eq!(
            payload["query"]["filters"]["type_filters"]["filters"]["quality"]["min"],
            20
        );
        assert_eq!(
            payload["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
            300
        );
    }

    #[test]
    fn resolves_currency_exchange_ids_and_builds_exchange_url() {
        let mut names = HashMap::new();
        names.insert("divine orb".to_string(), "divine".to_string());
        let mut icons = HashMap::new();
        icons.insert("divine".to_string(), "https://web.poecdn.com/div.png".to_string());

        let item = parse_poe2_item(
            "Item Class: Stackable Currency\nRarity: Currency\nDivine Orb\n--------\nStack Size: 5/20\n",
        );
        assert_eq!(
            resolve_exchange_id(&item, &names, &icons).as_deref(),
            Some("divine")
        );
        assert_eq!(
            poe_ninja_item_url("Dawn of the Hunt", "Currency", "divine-orb"),
            "https://poe.ninja/poe2/economy/dawn-of-the-hunt/currency/divine-orb"
        );
    }

    #[test]
    fn detects_instant_buyout_vs_in_person_listings() {
        let instant: FetchListing = serde_json::from_str(
            r#"{"indexed":"","account":{"name":"a"},"fee":1500,"hideout_token":"tok"}"#,
        )
        .expect("parse instant listing");
        assert!(instant.is_instant_buyout());

        let in_person: FetchListing =
            serde_json::from_str(r#"{"indexed":"","account":{"name":"b"},"method":"psapi"}"#)
                .expect("parse in-person listing");
        assert!(!in_person.is_instant_buyout());
    }

    #[test]
    fn summarizes_html_and_json_api_errors_concisely() {
        let html = "<!DOCTYPE html><html><head><title>Error 1001 | DNS resolution error</title></head><body>huge body</body></html>";
        assert_eq!(
            summarize_error_body(html),
            "Error 1001 | DNS resolution error"
        );

        let json_err = r#"{"error":{"code":2,"message":"Invalid query"}}"#;
        assert_eq!(summarize_error_body(json_err), "Invalid query");

        let long_text = "x".repeat(300);
        assert!(summarize_error_body(&long_text).len() <= 180);
    }

    #[test]
    fn builds_gem_payload_with_gem_sockets_and_status_filters() {
        let gem = parse_poe2_item(
            "Item Class: Skill Gems\nRarity: Gem\nBlood Hunt\n--------\nLevel: 21\nQuality: +23%\nSockets: G G G G G\n--------\nCorrupted\n",
        );
        let base_filters = BaseSearchFilters {
            match_base: false,
            sockets: Some(NumericBounds {
                min: Some(5),
                max: None,
            }),
            gem_level: Some(NumericBounds {
                min: Some(21),
                max: None,
            }),
            corrupted: Some(true),
            mirrored: Some(false),
            identified: Some(false),
            rarity_option: Some("unique"),
            ..BaseSearchFilters::default()
        };

        let (payload, unmatched) = build_search_payload(
            &gem,
            &[],
            &base_filters,
            &StatIndex::default(),
            TradeStatus::Available,
        );
        assert!(unmatched.is_empty());
        assert_eq!(payload["query"]["type"], "Blood Hunt");
        assert_eq!(
            payload["query"]["filters"]["misc_filters"]["filters"]["gem_sockets"]["min"],
            5
        );
        assert!(payload["query"]["filters"]["equipment_filters"].is_null());
        assert_eq!(
            payload["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
            "true"
        );
        assert_eq!(
            payload["query"]["filters"]["misc_filters"]["filters"]["mirrored"]["option"],
            "false"
        );
        assert_eq!(
            payload["query"]["filters"]["misc_filters"]["filters"]["identified"]["option"],
            "false"
        );
        assert_eq!(
            payload["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
            "unique"
        );
    }

    #[test]
    fn maps_pseudo_group_and_resolves_ninja_reference_queries() {
        let index = build_stat_index(vec![StatGroup {
            id: "pseudo".to_string(),
            entries: vec![StatEntry {
                id: "pseudo.pseudo_total_elemental_resistance".to_string(),
                text: "+#% total Elemental Resistance".to_string(),
            }],
        }]);
        assert_eq!(
            index
                .lookup(AffixKind::Pseudo, "+#% total Elemental Resistance")
                .map(|m| m.id),
            Some("pseudo.pseudo_total_elemental_resistance")
        );

        let uncut = parse_poe2_item(
            "Item Class: Uncut Skill Gems\nRarity: Gem\nUncut Skill Gem\n--------\nLevel: 19\n",
        );
        assert_eq!(
            ninja_reference_query(&uncut),
            Some((
                "uncut-skill-gem-19".to_string(),
                "Uncut Skill Gem (Level 19)".to_string()
            ))
        );
    }

    #[test]
    fn tolerates_non_string_whisper_or_mod_entries_in_fetch_response() {
        let raw = r#"{
            "result": [{
                "listing": {
                    "indexed": "2026-12-10T22:00:00Z",
                    "account": { "name": "seller" },
                    "price": { "amount": 5.0, "currency": "divine" },
                    "whisper": { "unexpected": true }
                },
                "item": {
                    "name": "Foe Gnarl",
                    "typeLine": "Siphoning Wand",
                    "explicitMods": ["+5 to Level of all Fire Spell Skills", { "nested": 1 }],
                    "runeMods": [{ "id": "rune" }]
                }
            }]
        }"#;
        let parsed: FetchResponse = serde_json::from_str(raw).expect("parse tolerant fetch");
        assert_eq!(parsed.result.len(), 1);
    }

    #[test]
    fn sums_bounds_when_multiple_checked_affixes_resolve_to_same_stat_id() {
        let item = parse_poe2_item(
            "Item Class: Rings\nRarity: Rare\nBrood Twirl\nRuby Ring\n--------\n21(20-24)% increased Rarity of Items found\n19(19-23)% increased Rarity of Items found\n",
        );
        let mut index = StatIndex::default();
        index.insert(
            Some(AffixKind::Explicit),
            "#% increased Rarity of Items found",
            "explicit.stat_3917489142",
        );

        let filters = vec![
            AffixFilter {
                kind: AffixKind::Explicit,
                stat_template: "#% increased Rarity of Items found".to_string(),
                min: Some(20.0),
                max: Some(24.0),
            },
            AffixFilter {
                kind: AffixKind::Explicit,
                stat_template: "#% increased Rarity of Items found".to_string(),
                min: Some(19.0),
                max: Some(23.0),
            },
        ];

        let (payload, unmatched) = build_search_payload(
            &item,
            &filters,
            &BaseSearchFilters::default(),
            &index,
            TradeStatus::Available,
        );
        assert!(unmatched.is_empty());
        let stat_filters = payload["query"]["stats"][0]["filters"]
            .as_array()
            .expect("filters array");
        assert_eq!(stat_filters.len(), 1);
        assert_eq!(stat_filters[0]["id"], "explicit.stat_3917489142");
        assert_eq!(stat_filters[0]["value"]["min"], 39.0);
        assert_eq!(stat_filters[0]["value"]["max"], 47.0);
    }
}
