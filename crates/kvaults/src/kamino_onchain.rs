//! On-chain augmentation for Earn depositors — **KFarms staked shares** merged with liquid SPL holdings.
//!
//! KVault [`VaultState`] has [`vault_farm`](https://github.com/Kamino-Finance/kvault/blob/master/programs/kvault/src/state.rs);
//! staking uses [`kfarms`](https://github.com/Kamino-Finance/kfarms) [`UserState`](https://github.com/Kamino-Finance/kfarms/blob/master/programs/kfarms/src/state.rs).
//! Offsets `7248`, `7408` (farm) and owner / `active_stake_scaled` (`48`, `408`) matched on mainnet.
//!
//! **`KVAULTS_MERGE_KFARMS_STAKE=0`** disables farm merge for debugging.
//! **`KVAULTS_GPA_LIMIT`**, **`KVAULTS_GPA_SLEEP_MS`** tune Helius GPA V2 pagination.
//! **`KVAULTS_SPL_HOLDERS_SOURCE=gpa`** switches liquid holders to SPL `getProgramAccounts(V2)`
//! (`Tokenkeg…`, mint memcmp offset 0) instead of Helius DAS [`getTokenAccounts`](https://www.helius.dev/docs/api-reference/das/gettokenaccounts).

use std::collections::HashMap;
use std::env;

use anyhow::Context as _;
use base64::engine::general_purpose::STANDARD as B64_STANDARD;
use base64::Engine as _;
use reqwest::blocking::Client;
use serde_json::{json, Value};

use crate::solana_depositors;

const FARMS_PROGRAM: &str = "FarmsPZpWu9i7Kky8tPN37rs2TpmMrAZrC7S7vJa91Hr";

const SPL_TOKEN_PROGRAM: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";

const SYSTEM_PROGRAM: &str = "11111111111111111111111111111111";

const OFFSET_FARM_TOTAL_STAKED_RAW: usize = 7248;
const OFFSET_FARM_TOTAL_ACTIVE_WAD: usize = 7408;

const OFFSET_USER_OWNER: usize = 48;
const OFFSET_USER_ACTIVE_STAKE_WAD: usize = 408;

const USER_STATE_DATA_LEN: usize = 920;

const SPL_TOKEN_ACCOUNT_LEN: usize = 165;

fn decode_b64(s: &str) -> anyhow::Result<Vec<u8>> {
    B64_STANDARD
        .decode(s)
        .map_err(|e| anyhow::anyhow!("base64: {e}"))
}

fn gpa_limit() -> usize {
    env::var("KVAULTS_GPA_LIMIT")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&n: &usize| n >= 50 && n <= 10_000)
        .unwrap_or(2500usize)
}

fn gpa_sleep_ms() -> u64 {
    env::var("KVAULTS_GPA_SLEEP_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(40u64)
}

/// Merge when `vault_farm` is set and env is not `KVAULTS_MERGE_KFARMS_STAKE=0`.
pub(crate) fn merge_kfarms_enabled(vault_farm: &str) -> bool {
    let t = vault_farm.trim();
    if t.is_empty() || t == SYSTEM_PROGRAM {
        return false;
    }
    !matches!(env::var("KVAULTS_MERGE_KFARMS_STAKE").as_deref(), Ok("0"))
}

pub(crate) fn liquid_holders_via_spl_token_gpa() -> bool {
    matches!(
        env::var("KVAULTS_SPL_HOLDERS_SOURCE").as_deref(),
        Ok("gpa") | Ok("token_gpa")
    )
}

fn decode_farm_stake_totals(data: &[u8]) -> Option<(u64, u128)> {
    let end = OFFSET_FARM_TOTAL_ACTIVE_WAD + 16;
    if data.len() < end {
        return None;
    }
    let total_raw = u64::from_le_bytes(
        data[OFFSET_FARM_TOTAL_STAKED_RAW..OFFSET_FARM_TOTAL_STAKED_RAW + 8]
            .try_into()
            .ok()?,
    );
    let wad = u128::from_le_bytes(
        data[OFFSET_FARM_TOTAL_ACTIVE_WAD..OFFSET_FARM_TOTAL_ACTIVE_WAD + 16]
            .try_into()
            .ok()?,
    );
    Some((total_raw, wad))
}

fn user_wad_to_raw_shares(user_wad: u128, farm_total_wad: u128, farm_total_raw: u64) -> u64 {
    if user_wad == 0 || farm_total_wad == 0 {
        return 0;
    }
    // NOTE: `user_wad * farm_total_raw` can overflow u128 for large farms.
    // Compute in float space to preserve ratio without saturation artifacts.
    let frac = (user_wad as f64) / (farm_total_wad as f64);
    if !frac.is_finite() || frac <= 0.0 {
        return 0;
    }
    let raw = frac * (farm_total_raw as f64);
    if !raw.is_finite() || raw <= 0.0 {
        return 0;
    }
    raw.round().clamp(0.0, u64::MAX as f64) as u64
}

fn owner_b58(slice: &[u8]) -> Option<String> {
    if slice.len() != 32 {
        return None;
    }
    Some(bs58::encode(slice).into_string())
}

pub(crate) fn fetch_farm_stake_totals(
    client: &Client,
    rpc_url: &str,
    farm_pubkey: &str,
) -> anyhow::Result<(u64, u128)> {
    let res = solana_depositors::rpc_result(
        client,
        rpc_url,
        json!({
            "jsonrpc": "2.0",
            "id": 1u64,
            "method": "getAccountInfo",
            "params": [farm_pubkey, { "encoding": "base64" }],
        }),
    )
    .context("getAccountInfo farm")?;
    let b64 = res["value"]["data"][0]
        .as_str()
        .context("farm account data base64")?;
    let data = decode_b64(b64).context("farm b64 decode")?;
    decode_farm_stake_totals(&data).with_context(|| format!("farm buffer len {}", data.len()))
}

/// `owner -> stake in native share-token units` for all [`UserState`] rows on `farm_pubkey`.
pub(crate) fn farm_staked_shares_raw_by_owner(
    client: &Client,
    rpc_url: &str,
    farm_pubkey: &str,
    farm_total_raw: u64,
    farm_total_wad: u128,
) -> anyhow::Result<HashMap<String, u128>> {
    let mut sums: HashMap<String, u128> = HashMap::new();
    let limit = gpa_limit();
    let mut page_key: Option<Value> = None;
    let mut use_v2 = true;

    for _attempt in 0..10_000 {
        let mut cfg = serde_json::Map::from_iter([
            ("encoding".into(), json!("base64")),
            (
                "filters".into(),
                json!([
                    { "dataSize": USER_STATE_DATA_LEN },
                    { "memcmp": { "offset": 16u64, "bytes": farm_pubkey } }
                ]),
            ),
            ("limit".into(), json!(limit)),
        ]);
        if let Some(ref k) = page_key {
            cfg.insert("paginationKey".into(), k.clone());
        }
        let opts = Value::Object(cfg);

        let res = if use_v2 {
            solana_depositors::rpc_result(
                client,
                rpc_url,
                json!({
                    "jsonrpc": "2.0",
                    "id": 2u64,
                    "method": "getProgramAccountsV2",
                    "params": [FARMS_PROGRAM, opts],
                }),
            )
        } else {
            solana_depositors::rpc_result(
                client,
                rpc_url,
                json!({
                    "jsonrpc": "2.0",
                    "id": 3u64,
                    "method": "getProgramAccounts",
                    "params": [FARMS_PROGRAM, opts],
                }),
            )
        };

        let (accounts, pagination_key_opt) = match res {
            Ok(r) => {
                if use_v2 {
                    let pg = r.get("paginationKey").cloned();
                    let accs = r["accounts"].as_array().cloned().unwrap_or_default();
                    (accs, pg)
                } else {
                    let accs = r.as_array().cloned().unwrap_or_default();
                    let mapped: Vec<Value> = accs
                        .into_iter()
                        .filter_map(|row| {
                            Some(json!({
                                "pubkey": row.get("pubkey")?.as_str()?,
                                "account": row.get("account")?
                            }))
                        })
                        .collect();
                    (mapped, None)
                }
            }
            Err(e) if use_v2 && page_key.is_none() => {
                eprintln!(
                    "getProgramAccountsV2 farms users failed ({e:#}) — falling back to getProgramAccounts"
                );
                use_v2 = false;
                page_key = None;
                continue;
            }
            Err(e) => return Err(e),
        };

        for ent in &accounts {
            let data_b64 = ent["account"]["data"]
                .get(0)
                .and_then(|x| x.as_str())
                .context("kfarms gpa missing data")?;
            let data = decode_b64(data_b64).context("kfarms gpa decode")?;
            if data.len() != USER_STATE_DATA_LEN {
                continue;
            }
            let user_wad = u128::from_le_bytes(
                data[OFFSET_USER_ACTIVE_STAKE_WAD..OFFSET_USER_ACTIVE_STAKE_WAD + 16]
                    .try_into()
                    .unwrap(),
            );
            if user_wad == 0 {
                continue;
            }
            let raw = user_wad_to_raw_shares(user_wad, farm_total_wad, farm_total_raw) as u128;
            let owner = owner_b58(&data[OFFSET_USER_OWNER..OFFSET_USER_OWNER + 32])
                .context("user owner pubkey")?;
            *sums.entry(owner).or_insert(0) += raw;
        }

        if !use_v2 {
            break;
        }

        match pagination_key_opt {
            None => break,
            Some(ref k) if k.is_null() => break,
            Some(k) => {
                page_key = Some(k);
                std::thread::sleep(std::time::Duration::from_millis(gpa_sleep_ms()));
            }
        }
    }

    Ok(sums)
}

/// Spl legacy token accounts (`dataSize == 165`) filtered by mint at offset 0 → `owner -> amount` raw.
pub(crate) fn spl_token_accounts_raw_by_owner(
    client: &Client,
    rpc_url: &str,
    mint: &str,
) -> anyhow::Result<HashMap<String, u128>> {
    let mut sums: HashMap<String, u128> = HashMap::new();
    let limit = gpa_limit();
    let mint = mint.trim();
    let mut page_key: Option<Value> = None;
    let mut use_v2 = true;

    for _ in 0..20_000 {
        let mut cfg = serde_json::Map::from_iter([
            ("encoding".into(), json!("base64")),
            (
                "filters".into(),
                json!([
                    { "dataSize": SPL_TOKEN_ACCOUNT_LEN },
                    { "memcmp": { "offset": 0u64, "bytes": mint } }
                ]),
            ),
            ("limit".into(), json!(limit)),
        ]);
        if let Some(ref k) = page_key {
            cfg.insert("paginationKey".into(), k.clone());
        }
        let opts = Value::Object(cfg);

        let res = if use_v2 {
            solana_depositors::rpc_result(
                client,
                rpc_url,
                json!({
                    "jsonrpc": "2.0",
                    "id": 20u64,
                    "method": "getProgramAccountsV2",
                    "params": [SPL_TOKEN_PROGRAM, opts],
                }),
            )
        } else {
            solana_depositors::rpc_result(
                client,
                rpc_url,
                json!({
                    "jsonrpc": "2.0",
                    "id": 21u64,
                    "method": "getProgramAccounts",
                    "params": [SPL_TOKEN_PROGRAM, opts],
                }),
            )
        };

        let (accounts, pagination_key_opt) = match res {
            Ok(r) => {
                if use_v2 {
                    let pg = r.get("paginationKey").cloned();
                    let accs = r["accounts"].as_array().cloned().unwrap_or_default();
                    (accs, pg)
                } else {
                    let accs = r.as_array().cloned().unwrap_or_default();
                    let mapped: Vec<Value> = accs
                        .into_iter()
                        .filter_map(|row| {
                            Some(json!({
                                "pubkey": row.get("pubkey")?.as_str()?,
                                "account": row.get("account")?
                            }))
                        })
                        .collect();
                    (mapped, None)
                }
            }
            Err(e) if use_v2 && page_key.is_none() => {
                eprintln!(
                    "getProgramAccountsV2 SPL mint {mint}: {e:#} — falling back to getProgramAccounts"
                );
                use_v2 = false;
                page_key = None;
                continue;
            }
            Err(e) => return Err(e),
        };

        for ent in accounts {
            let data_b64 = ent["account"]["data"]
                .get(0)
                .and_then(|x| x.as_str())
                .context("spl gpa data")?;
            let raw = decode_b64(data_b64)?;
            if raw.len() != SPL_TOKEN_ACCOUNT_LEN {
                continue;
            }
            let owner =
                owner_b58(&raw[32..64]).with_context(|| format!("spl owner ({mint})"))?;
            let amt = u64::from_le_bytes(raw[64..72].try_into().unwrap()) as u128;
            if amt == 0 {
                continue;
            }
            *sums.entry(owner).or_insert(0) += amt;
        }

        if !use_v2 {
            break;
        }

        match pagination_key_opt {
            None => break,
            Some(ref k) if k.is_null() => break,
            Some(k) => {
                page_key = Some(k);
                std::thread::sleep(std::time::Duration::from_millis(gpa_sleep_ms()));
            }
        }
    }

    Ok(sums)
}

#[cfg(test)]
mod farm_probe_tests {
    use super::*;
    use reqwest::blocking::Client;

    /// Sentora PYUSD — Kamino API shows large *staked* balances per wallet; SPL alone is misleading.
    #[test]
    fn farm_stake_includes_known_jupiter_leader_wallet() {
        let rpc = crate::solana_depositors::default_rpc_url();
        let farm = "8hznHD38esVyPps3hUcFahynwekYUfjn43PRz9n5PDZN";
        let expect_owner = "9iT8WYTNEkFnEN8yqG9DBFHp7uyrLQ1yyomvou5yERSz";
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(180))
            .build()
            .unwrap();
        let (tr, wad) = fetch_farm_stake_totals(&client, &rpc, farm).expect("farm totals");
        let m =
            farm_staked_shares_raw_by_owner(&client, &rpc, farm, tr, wad).expect("gpa stakes");
        let raw = *m.get(expect_owner).unwrap_or(&0);
        assert!(
            raw >= 41_500_000_000_000u128,
            "expected ~42e12 raw atoms for {}, got {}",
            expect_owner,
            raw
        );
    }
}
