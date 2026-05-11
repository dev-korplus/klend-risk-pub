//! Fetch Kamino KVault (Earn) vaults from the public API and persist those with AUM ≥ $500k (USD)
//! into SQLite table `vaults`, plus per-reserve **allocation rows** in `vault_allocations` with
//! **KLend market** context (name + lending-market pubkey + reserve token symbol).
//!
//! **Run:** `cargo run -p kvaults` (no subcommands or flags).
//!
//! **DB path:** `data/klend.sqlite` searched upward from cwd, or env **`RISK_DB_PATH`**.
//! **`KAMINO_API_BASE`:** override API host (default `https://api.kamino.finance`) if needed.
//! Kamino HTTP 503/502/429 etc. trigger **exponential backoff retries** on GETs.
//! **Reserve → KLend market:** load from **`kvaults_reserve_venue.cache.json`** next to the DB (optional),
//! then SQLite **`reserve_pool`** (see `positions` ingest). Kamino’s bulk **`GET /v2/kamino-market`**
//! ([market list](https://kamino.com/docs/build/kamino-lend-markets/get-all-kamino-markets-config)) is
//! **not called by default** — it often fails with 503. Set **`KVAULTS_RESERVE_VENUE_HTTP=1`** only if
//! you want that legacy bulk step when cache and `reserve_pool` are empty.
//! **`KVAULTS_SKIP_KAMINO_MARKET_FETCH=1`:** forces bulk HTTP off (redundant with the new default).
//!
//! **Storage:** each run replaces **`vaults`** and **`vault_allocations`** (latest snapshot only).
//!
//! APIs: [Kamino docs](https://api.kamino.finance/documentation/) — `GET /kvaults/vaults`,
//! [`GET /kvaults/vaults/{pubkey}`](https://kamino.com/docs/build/api-reference/earn/vault-data/vault-detail)
//! (full vault state + `vaultAllocationStrategy`),
//! `GET /kvaults/vaults/{pubkey}/metrics`; optional legacy `GET /v2/kamino-market` (see above).
//! AUM (USD) = `tokensAvailableUsd` + `tokensInvestedUsd`.
//! Share holder distribution: Helius DAS **`getTokenAccounts`** (or SPL Token **`getProgramAccounts(V2)`**
//! when **`KVAULTS_SPL_HOLDERS_SOURCE=gpa`**) on the same RPC as **`positions`**; on DAS failure falls back
//! to **`getTokenLargestAccounts`**. When **`vaultFarm`** is set on mainnet, merges **KFarms**
//! [`UserState`](https://github.com/Kamino-Finance/kfarms) stake into per‑owner share totals
//! ( **`KVAULTS_MERGE_KFARMS_STAKE=0`** disables). KVault has no per‑depositor protocol accounts — economic
//! attribution is SPL + farm (see `kamino_onchain.rs`).

mod kamino_onchain;
mod solana_depositors;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::env;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use db::{open_db, DEFAULT_DB_PATH};
use reqwest::blocking::Client;
use reqwest::Url;
use rusqlite::params;
use serde_json::{json, Map, Value};

const KAMINO_API_BASE_DEFAULT: &str = "https://api.kamino.finance";
const KLEND_PROGRAM_ID: &str = "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD";
const MIN_AUM_USD: f64 = 500_000.0;

struct KeptVault {
    vault_address: String,
    program_id: String,
    name: String,
    token_mint: String,
    aum_usd: f64,
    tokens_available_usd: f64,
    tokens_invested_usd: f64,
    share_price: f64,
    apy: Option<f64>,
    number_of_holders: i64,
    shares_mint: String,
    /// SPL decimals for `shares_mint` (Helius raw `amount` → UI float).
    shares_mint_decimals: u8,
    shares_issued_ui: f64,
    /// KFarms `FarmState` (vault staking); may be default system pubkey when unstaked APR only.
    vault_farm: String,
}

#[derive(Clone)]
struct ReserveVenue {
    market_name: String,
    market_pubkey: String,
    liquidity_token: String,
}

fn resolve_db_path() -> anyhow::Result<PathBuf> {
    let cwd = env::current_dir().context("current_dir")?;
    if let Ok(raw) = env::var("RISK_DB_PATH") {
        let p = PathBuf::from(raw.trim());
        let p = if p.is_absolute() {
            p
        } else {
            cwd.join(p)
        };
        return if p.exists() {
            Ok(p)
        } else {
            anyhow::bail!("RISK_DB_PATH points to a missing file: {}", p.display());
        };
    }

    let tail = PathBuf::from(DEFAULT_DB_PATH);
    let mut dir = cwd.clone();
    for _ in 0..10 {
        let candidate = dir.join(&tail);
        if candidate.exists() {
            return Ok(candidate);
        }
        if !dir.pop() {
            break;
        }
    }

    anyhow::bail!(
        "database not found — expected {} starting from {}, or set RISK_DB_PATH.",
        DEFAULT_DB_PATH,
        cwd.display()
    )
}

fn parse_decimal(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn join_api(base: &str, path: &str) -> anyhow::Result<Url> {
    let base = base.trim_end_matches('/');
    Url::parse(base)
        .and_then(|b| b.join(path.trim_start_matches('/')))
        .with_context(|| format!("invalid API base URL: {base}"))
}

fn kamino_api_base() -> String {
    match env::var("KAMINO_API_BASE") {
        Ok(s) => {
            let t = s.trim().trim_end_matches('/').to_string();
            if t.is_empty() {
                KAMINO_API_BASE_DEFAULT.to_string()
            } else {
                t
            }
        }
        Err(_) => KAMINO_API_BASE_DEFAULT.to_string(),
    }
}

/// HTTP GET JSON with retries on rate limits and 5xx (Kamino occasionally returns 503).
fn http_get_json_with_retry(client: &Client, url: &Url, label: &str) -> anyhow::Result<Value> {
    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 0u32..6 {
        match client.get(url.clone()).send() {
            Ok(r) => {
                let status = r.status();
                if status.is_success() {
                    return r.json().with_context(|| format!("{label} json"));
                }
                let code = status.as_u16();
                let transient =
                    matches!(code, 408 | 425 | 429 | 500 | 502 | 503 | 504);
                if transient && attempt < 5 {
                    let ms = 500u64.saturating_mul(2u64.saturating_pow(attempt));
                    eprintln!("{label} HTTP {code}, retry in {ms}ms…");
                    thread::sleep(Duration::from_millis(ms));
                    continue;
                }
                let body = r.text().unwrap_or_default();
                anyhow::bail!("{label} HTTP {code}: {}", body.chars().take(400).collect::<String>());
            }
            Err(e) => {
                last_err = Some(anyhow::Error::new(e));
                if attempt < 5 {
                    let ms = 500u64.saturating_mul(2u64.saturating_pow(attempt));
                    eprintln!("{label} request error {:?}, retry in {ms}ms…", last_err);
                    thread::sleep(Duration::from_millis(ms));
                    continue;
                }
                return Err(last_err.unwrap());
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("{label}: exhausted retries")))
}

fn reserve_venue_cache_path(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("kvaults_reserve_venue.cache.json")
}

fn save_reserve_venue_cache(path: &Path, map: &HashMap<String, ReserveVenue>) -> anyhow::Result<()> {
    if map.is_empty() {
        return Ok(());
    }
    let arr: Vec<Value> = map
        .iter()
        .map(|(reserve, v)| {
            json!({
                "reserve": reserve,
                "market_name": v.market_name,
                "market_pubkey": v.market_pubkey,
                "liquidity_token": v.liquidity_token,
            })
        })
        .collect();
    let text = serde_json::to_string_pretty(&arr)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("create_dir {}", dir.display()))?;
    }
    fs::write(path, text).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

fn load_reserve_venue_cache(path: &Path) -> anyhow::Result<HashMap<String, ReserveVenue>> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let arr: Value = serde_json::from_str(&text).context("cache json")?;
    let rows = arr.as_array().context("cache: expected array")?;
    let mut map = HashMap::new();
    for row in rows {
        let reserve = row
            .get("reserve")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        if reserve.is_empty() {
            continue;
        }
        map.insert(
            reserve.to_string(),
            ReserveVenue {
                market_name: row
                    .get("market_name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                market_pubkey: row
                    .get("market_pubkey")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                liquidity_token: row
                    .get("liquidity_token")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
            },
        );
    }
    Ok(map)
}

fn sqlite_table_exists(conn: &rusqlite::Connection, name: &str) -> rusqlite::Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        rusqlite::params![name],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

/// `reserve_pool` is filled by other ingests (e.g. positions) — same reserve pubkeys as KV uses.
fn load_reserve_map_from_reserve_pool(db_path: &Path) -> anyhow::Result<HashMap<String, ReserveVenue>> {
    let conn = db::open_db(db_path).context("open db for reserve_pool")?;
    if !sqlite_table_exists(&conn, "reserve_pool")? {
        return Ok(HashMap::new());
    }
    let mut stmt = conn.prepare(
        "SELECT market_name, market, reserve, token FROM reserve_pool",
    )?;
    let mut map = HashMap::new();
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        let (market_name, market_pubkey, reserve, token) = row?;
        map.insert(
            reserve,
            ReserveVenue {
                market_name,
                market_pubkey,
                liquidity_token: token,
            },
        );
    }
    Ok(map)
}

/// Opt-in legacy bulk fetch (same URLs as `positions` crate). Often 503 — prefer `reserve_pool` + cache.
fn reserve_venue_http_enabled() -> bool {
    if matches!(env::var("KVAULTS_SKIP_KAMINO_MARKET_FETCH").as_deref(), Ok("1")) {
        return false;
    }
    matches!(env::var("KVAULTS_RESERVE_VENUE_HTTP").as_deref(), Ok("1"))
}

/// Map KLend reserve pubkey → lending market + reserve token via Kamino HTTP (optional).
fn fetch_reserve_venue_map_via_http(client: &Client) -> anyhow::Result<HashMap<String, ReserveVenue>> {
    let base = kamino_api_base();
    let mut url = Url::parse(base.trim_end_matches('/'))?;
    url.set_path("/v2/kamino-market");
    url.query_pairs_mut()
        .append_pair("programId", KLEND_PROGRAM_ID);

    let markets: Value = http_get_json_with_retry(client, &url, "GET /v2/kamino-market")?;

    let market_rows = markets
        .as_array()
        .context("kamino-market: expected JSON array")?;

    let mut map: HashMap<String, ReserveVenue> = HashMap::new();

    for market in market_rows {
        let m_name = market
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let m_pubkey = market
            .get("lendingMarket")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        if m_pubkey.is_empty() {
            continue;
        }

        let rm_url = join_api(
            &base,
            &format!("/kamino-market/{m_pubkey}/reserves/metrics"),
        )?;
        let res_metrics: Value = match http_get_json_with_retry(
            client,
            &rm_url,
            &format!("GET reserves/metrics {m_name}"),
        ) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("skip reserves for market {m_name}: {e}");
                continue;
            }
        };

        let Some(res_rows) = res_metrics.as_array() else {
            continue;
        };

        for r in res_rows {
            let Some(reserve) = r.get("reserve").and_then(|x| x.as_str()) else {
                continue;
            };
            if reserve.is_empty() {
                continue;
            }
            let token = r
                .get("liquidityToken")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            map.insert(
                reserve.to_string(),
                ReserveVenue {
                    market_name: m_name.clone(),
                    market_pubkey: m_pubkey.to_string(),
                    liquidity_token: token,
                },
            );
        }
    }

    Ok(map)
}

fn resolve_reserve_venue_map(
    client: &Client,
    db_path: &Path,
) -> anyhow::Result<HashMap<String, ReserveVenue>> {
    let cache_path = reserve_venue_cache_path(db_path);

    eprintln!(
        "Reserve→market: trying cache {}, then reserve_pool (no Kamino bulk HTTP unless KVAULTS_RESERVE_VENUE_HTTP=1).",
        cache_path.display()
    );

    if let Ok(m) = load_reserve_venue_cache(&cache_path) {
        if !m.is_empty() {
            eprintln!(
                "→ using {} reserve→venue entries from cache file",
                m.len(),
            );
            return Ok(m);
        }
    }

    let m = load_reserve_map_from_reserve_pool(db_path)?;
    if !m.is_empty() {
        eprintln!(
            "→ using {} reserve→venue rows from reserve_pool (from positions or other ingest)",
            m.len()
        );
        return Ok(m);
    }

    if !reserve_venue_http_enabled() {
        eprintln!(
            "warning: no reserve→market map (empty cache and empty `reserve_pool`). \
             Ingest continues — allocation `market_name` will be \"unknown\" until you run \
             `cargo run -p positions` (or fill {}), or set KVAULTS_RESERVE_VENUE_HTTP=1 for the legacy Kamino bulk call.",
            cache_path.display()
        );
        return Ok(HashMap::new());
    }

    eprintln!(
        "KVAULTS_RESERVE_VENUE_HTTP=1 — attempting legacy Kamino GET /v2/kamino-market + reserves/metrics…"
    );
    match fetch_reserve_venue_map_via_http(client) {
        Ok(map) => {
            if !map.is_empty() {
                if let Err(e) = save_reserve_venue_cache(&cache_path, &map) {
                    eprintln!("warning: could not write reserve cache: {e:#}");
                } else {
                    eprintln!(
                        "wrote reserve cache ({} entries) → {}",
                        map.len(),
                        cache_path.display()
                    );
                }
            }
            Ok(map)
        }
        Err(e) => {
            eprintln!("{:#}", e);
            anyhow::bail!(
                "Kamino bulk reserve map failed. Use `reserve_pool` in SQLite, cache file {}, or retry later.",
                cache_path.display()
            );
        }
    }
}

fn allocation_rows_for_vault(
    vault_address: &str,
    state: Option<&Map<String, Value>>,
    reserve_map: &HashMap<String, ReserveVenue>,
    collected_at: i64,
) -> Vec<(String, i64, String, String, String, String, Option<i64>, f64, String, i64)> {
    let Some(st) = state else {
        return Vec::new();
    };
    let Some(arr) = st.get("vaultAllocationStrategy").and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (strategy_index, slot) in arr.iter().enumerate() {
        let Some(obj) = slot.as_object() else {
            continue;
        };
        let Some(reserve) = obj.get("reserve").and_then(|v| v.as_str()) else {
            continue;
        };
        if reserve.is_empty() {
            continue;
        }

        let (market_name, market_pubkey, liq_tok) = match reserve_map.get(reserve) {
            Some(v) => (
                v.market_name.clone(),
                v.market_pubkey.clone(),
                v.liquidity_token.clone(),
            ),
            None => (
                "unknown".to_string(),
                String::new(),
                String::new(),
            ),
        };

        let target_allocation_weight = obj
            .get("targetAllocationWeight")
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)));
        let token_target_allocation =
            parse_decimal(obj.get("tokenTargetAllocation").unwrap_or(&Value::Null));
        let ctoken_allocation = obj
            .get("ctokenAllocation")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        out.push((
            vault_address.to_string(),
            strategy_index as i64,
            reserve.to_string(),
            market_name,
            market_pubkey,
            liq_tok,
            target_allocation_weight,
            token_target_allocation,
            ctoken_allocation,
            collected_at,
        ));
    }
    out
}

/// Stamp for the web UI: how `vault_depositors` was built this run (liquid path + farm merge).
fn depositors_pipeline_tag(v: &KeptVault) -> String {
    let liquid = match env::var("KVAULTS_SPL_HOLDERS_SOURCE").as_deref() {
        Ok("gpa") | Ok("token_gpa") => "spl_gpa",
        _ => "helius_das",
    };
    let farm = if kamino_onchain::merge_kfarms_enabled(&v.vault_farm) {
        "+kfarms"
    } else {
        ""
    };
    format!("{liquid}{farm}")
}

/// Liquid SPL + optional KFarms staked shares → `(owner, shares_total, position_usd, liquid_ui, farm_ui)`
/// sorted by total shares desc. Keeping liquid vs farm separate avoids hiding custody-heavy SPL rows.
fn vault_share_holders_augmented_for_db(
    client: &reqwest::blocking::Client,
    v: &KeptVault,
) -> anyhow::Result<Vec<(String, f64, f64, f64, f64)>> {
    let rpc = solana_depositors::default_rpc_url();
    let scale = 10_f64.powi(i32::from(v.shares_mint_decimals));

    let liquid_by_owner: HashMap<String, f64> = if kamino_onchain::liquid_holders_via_spl_token_gpa()
    {
        let raw_map =
            kamino_onchain::spl_token_accounts_raw_by_owner(client, &rpc, &v.shares_mint)?;
        raw_map
            .into_iter()
            .map(|(owner, raw)| (owner, (raw as f64) / scale))
            .collect()
    } else {
        solana_depositors::liquid_share_holder_pairs(
            client,
            &v.shares_mint,
            v.shares_mint_decimals,
            v.shares_issued_ui,
            v.aum_usd,
            v.share_price,
        )?
        .into_iter()
        .collect()
    };

    let mut farm_by_owner: HashMap<String, f64> = HashMap::new();

    if kamino_onchain::merge_kfarms_enabled(&v.vault_farm) {
        let res: anyhow::Result<HashMap<String, u128>> = (|| {
            let (tr, wad) = kamino_onchain::fetch_farm_stake_totals(client, &rpc, &v.vault_farm)?;
            kamino_onchain::farm_staked_shares_raw_by_owner(
                client,
                &rpc,
                &v.vault_farm.trim(),
                tr,
                wad,
            )
        })();
        match res {
            Ok(farm_raw) => {
                for (owner, raw) in farm_raw {
                    let ui = (raw as f64) / scale;
                    if ui > 0.0 && ui.is_finite() {
                        *farm_by_owner.entry(owner).or_insert(0.0) += ui;
                    }
                }
            }
            Err(e) => eprintln!(
                "merge KFarms stake skipped for `{}` `{}` (farm `{}`): {e:#}",
                v.vault_address, v.name, v.vault_farm
            ),
        }
    }

    let mut union_keys: HashSet<String> = HashSet::new();
    for k in liquid_by_owner.keys().chain(farm_by_owner.keys()) {
        union_keys.insert(k.clone());
    }

    let mut merged: Vec<(String, f64, f64, f64)> = Vec::with_capacity(union_keys.len());
    for owner in union_keys {
        let liq = liquid_by_owner.get(&owner).copied().unwrap_or(0.0);
        let farm = farm_by_owner.get(&owner).copied().unwrap_or(0.0);
        let total = liq + farm;
        if total > 0.0 && total.is_finite() {
            merged.push((owner, total, liq, farm));
        }
    }
    merged.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let totals_only: Vec<(String, f64)> = merged
        .iter()
        .map(|(owner, total, _, _)| (owner.clone(), *total))
        .collect();
    let finalized = solana_depositors::finalize_holder_positions_usd(
        totals_only,
        v.share_price,
        v.shares_issued_ui,
        v.aum_usd,
    );

    Ok(merged
        .into_iter()
        .zip(finalized.into_iter())
        .map(|((owner, total, liq, farm), (_o2, _shares_chk, position_usd))| {
            (owner, total, position_usd, liq, farm)
        })
        .collect())
}

fn main() -> anyhow::Result<()> {
    let orphans: Vec<String> = env::args().skip(1).collect();
    if !orphans.is_empty() {
        eprintln!(
            "warning: ignoring argv {:?}; this binary has no CLI flags — use env RISK_DB_PATH if needed.",
            orphans
        );
    }

    let db_path = resolve_db_path()?;
    eprintln!("sqlite: {}", db_path.display());

    let client = Client::builder()
        .user_agent(concat!(
            "Mozilla/5.0 (compatible; risk-platform-kvaults/0.1; +https://github.com/)"
        ))
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .context("http client")?;

    eprintln!("Loading KLend reserve → market map…");
    let reserve_map = resolve_reserve_venue_map(&client, &db_path)?;
    eprintln!("Mapped {} reserves across lending markets.", reserve_map.len());

    let base = kamino_api_base();
    let list_url = join_api(&base, "/kvaults/vaults")?;
    let list: Value = http_get_json_with_retry(&client, &list_url, "GET /kvaults/vaults")?;

    let rows = list
        .as_array()
        .context("expected array from /kvaults/vaults")?;

    let collected_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let mut kept: Vec<KeptVault> = Vec::new();
    let mut alloc_rows: Vec<(
        String,
        i64,
        String,
        String,
        String,
        String,
        Option<i64>,
        f64,
        String,
        i64,
    )> = Vec::new();

    println!("Fetched {} vault definitions; loading metrics…", rows.len());

    for (i, row) in rows.iter().enumerate() {
        let address = row
            .get("address")
            .and_then(|a| a.as_str())
            .with_context(|| format!("vault[{i}]: missing address"))?;

        let metrics_path = format!("/kvaults/vaults/{address}/metrics");
        let metrics_url = join_api(&base, &metrics_path)?;
        let metrics: Value = match http_get_json_with_retry(
            &client,
            &metrics_url,
            &format!("GET /kvaults/vaults/{address}/metrics"),
        ) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("skip {address} (metrics): {e}");
                continue;
            }
        };

        let avail_usd = parse_decimal(metrics.get("tokensAvailableUsd").unwrap_or(&Value::Null));
        let inv_usd = parse_decimal(metrics.get("tokensInvestedUsd").unwrap_or(&Value::Null));
        let aum = avail_usd + inv_usd;

        if aum < MIN_AUM_USD {
            if (i + 1) % 25 == 0 {
                println!("… processed {} / {}", i + 1, rows.len());
            }
            continue;
        }

        // Authoritative on-chain-shaped state (allocation strategies, shares mint, etc.): prefer
        // GET /kvaults/vaults/{pubkey} over the list payload. See Kamino vault detail API.
        let detail_path = format!("/kvaults/vaults/{address}");
        let detail_url = join_api(&base, &detail_path)?;
        let detail_opt = match http_get_json_with_retry(
            &client,
            &detail_url,
            &format!("GET /kvaults/vaults/{address}"),
        ) {
            Ok(v) => Some(v),
            Err(e) => {
                eprintln!(
                    "warning: GET /kvaults/vaults/{address} failed ({e:#}) — using list row state"
                );
                None
            }
        };
        let src = detail_opt.as_ref().unwrap_or(row);
        let state = src.get("state").and_then(|s| s.as_object());
        let program_id = src
            .get("programId")
            .and_then(|a| a.as_str())
            .unwrap_or("")
            .to_string();
        let name = state
            .and_then(|s| s.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .to_string();
        let token_mint = state
            .and_then(|s| s.get("tokenMint"))
            .and_then(|m| m.as_str())
            .unwrap_or("")
            .to_string();

        let share_price = parse_decimal(metrics.get("sharePrice").unwrap_or(&Value::Null));
        let apy = metrics.get("apy").map(parse_decimal);
        let holders = metrics
            .get("numberOfHolders")
            .and_then(|n| n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)))
            .unwrap_or(0);

        let shares_mint = state
            .and_then(|s| s.get("sharesMint"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let shares_mint_decimals = state
            .and_then(|s| s.get("sharesMintDecimals"))
            .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
            .map(|d| (d.min(18)) as u8)
            .unwrap_or(6);
        let shares_issued_ui = state
            .map(|st| parse_decimal(st.get("sharesIssued").unwrap_or(&Value::Null)))
            .unwrap_or(0.0);

        let vault_farm = state
            .and_then(|s| s.get("vaultFarm"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();

        for ar in allocation_rows_for_vault(address, state, &reserve_map, collected_at) {
            alloc_rows.push(ar);
        }

        kept.push(KeptVault {
            vault_address: address.to_string(),
            program_id,
            name,
            token_mint,
            aum_usd: aum,
            tokens_available_usd: avail_usd,
            tokens_invested_usd: inv_usd,
            share_price,
            apy,
            number_of_holders: holders,
            shares_mint,
            shares_mint_decimals,
            shares_issued_ui,
            vault_farm,
        });

        if (i + 1) % 25 == 0 {
            println!("… processed {} / {}", i + 1, rows.len());
        }
    }

    eprintln!("Solana RPC: {}", solana_depositors::default_rpc_label_for_log());
    eprintln!(
        "Fetching share holders (getTokenAccounts when supported, else largest accounts on same RPC)…",
    );
    let mut depositor_rows: Vec<(String, i64, String, f64, f64, f64, f64, i64)> = Vec::new();
    for v in &kept {
        if v.shares_mint.is_empty()
            || !solana_depositors::depositor_can_value_usd(
                v.share_price,
                v.shares_issued_ui,
                v.aum_usd,
            )
        {
            continue;
        }
        match vault_share_holders_augmented_for_db(&client, v) {
            Ok(list) => {
                for (ix, (owner, shares_ui, position_usd, liq, farm)) in list.into_iter().enumerate()
                {
                    depositor_rows.push((
                        v.vault_address.clone(),
                        ix as i64 + 1,
                        owner,
                        shares_ui,
                        position_usd,
                        liq,
                        farm,
                        collected_at,
                    ));
                }
            }
            Err(e) => eprintln!(
                "skip depositors for {} ({}): {e}",
                v.vault_address, v.shares_mint
            ),
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }

    let mut conn = open_db(&db_path).context("open_db")?;
    let tx = conn.transaction().context("transaction")?;
    tx.execute("DELETE FROM vault_depositors", [])
        .context("DELETE FROM vault_depositors")?;
    tx.execute("DELETE FROM vault_allocations", [])
        .context("DELETE FROM vault_allocations")?;
    tx.execute("DELETE FROM vaults", [])
        .context("DELETE FROM vaults")?;

    for v in &kept {
        tx.execute(
            "
            INSERT INTO vaults (
                vault_address, program_id, name, token_mint,
                aum_usd, tokens_available_usd, tokens_invested_usd,
                share_price, apy, number_of_holders, collected_at_unix,
                depositors_pipeline
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ",
            params![
                v.vault_address,
                v.program_id,
                v.name,
                v.token_mint,
                v.aum_usd,
                v.tokens_available_usd,
                v.tokens_invested_usd,
                v.share_price,
                v.apy,
                v.number_of_holders,
                collected_at,
                depositors_pipeline_tag(v),
            ],
        )
        .with_context(|| format!("insert vault {}", v.vault_address))?;
    }

    for (
        vault_address,
        strategy_index,
        reserve_pubkey,
        market_name,
        market_pubkey,
        reserve_liquidity_token,
        target_allocation_weight,
        token_target_allocation,
        ctoken_allocation,
        collected_at_unix,
    ) in &alloc_rows
    {
        tx.execute(
            "
            INSERT INTO vault_allocations (
                vault_address, strategy_index, reserve_pubkey,
                market_name, market_pubkey, reserve_liquidity_token,
                target_allocation_weight, token_target_allocation, ctoken_allocation,
                collected_at_unix
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ",
            params![
                vault_address,
                strategy_index,
                reserve_pubkey,
                market_name,
                market_pubkey,
                reserve_liquidity_token,
                target_allocation_weight,
                token_target_allocation,
                ctoken_allocation,
                collected_at_unix,
            ],
        )
        .with_context(|| {
            format!(
                "insert vault_allocations {} slot {}",
                vault_address, strategy_index
            )
        })?;
    }

    for (
        vault_address,
        rank,
        owner_pubkey,
        shares_ui,
        position_usd,
        shares_liquid_ui,
        shares_staked_farm_ui,
        collected_at_unix,
    ) in &depositor_rows
    {
        tx.execute(
            "
            INSERT INTO vault_depositors (
                vault_address, rank, owner_pubkey, shares_ui, position_usd,
                shares_liquid_ui, shares_staked_farm_ui, collected_at_unix
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            ",
            params![
                vault_address,
                rank,
                owner_pubkey,
                shares_ui,
                position_usd,
                shares_liquid_ui,
                shares_staked_farm_ui,
                collected_at_unix,
            ],
        )
        .with_context(|| format!("insert vault_depositors {vault_address} rank {rank}"))?;
    }

    tx.commit().context("commit")?;

    println!(
        "Replaced `vaults` ({}), `vault_allocations` ({} rows), `vault_depositors` ({} rows); AUM ≥ ${:.0}; db {}",
        kept.len(),
        alloc_rows.len(),
        depositor_rows.len(),
        MIN_AUM_USD,
        db_path.display()
    );

    Ok(())
}
