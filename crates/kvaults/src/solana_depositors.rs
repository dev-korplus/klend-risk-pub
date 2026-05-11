//! Share mint holder distribution: **`getTokenAccounts`** (Helius, full enumeration via cursor) when it
//! succeeds; otherwise **`getTokenLargestAccounts`** (~20 accounts) on the same endpoint.
//!
//! **RPC:** hardcoded Helius mainnet URL below (mirror in `positions` if you change it).
//! **`HELIUS_GET_TOKEN_ACCOUNTS_LIMIT`** — page size (default `1000`).

use std::collections::HashMap;
use std::env;

use anyhow::Context as _;
use reqwest::blocking::Client;
use serde_json::{json, Map, Value};

/// Free-tier Helius JSON-RPC (`positions` uses the same literal — search the repo).
const HELIUS_JSON_RPC_URL: &str =
    "https://mainnet.helius-rpc.com/?api-key=YOUR_API_KEY";

pub(crate) fn default_rpc_url() -> String {
    HELIUS_JSON_RPC_URL.to_string()
}

/// One-line RPC label for logs (masks `api-key=` query value).
pub(crate) fn default_rpc_label_for_log() -> String {
    rpc_url_mask_api_key(HELIUS_JSON_RPC_URL)
}

fn rpc_url_mask_api_key(url: &str) -> String {
    if let Some(i) = url.find("api-key=") {
        let end = url[i + 8..]
            .find('&')
            .map(|j| i + 8 + j)
            .unwrap_or(url.len());
        let mut s = String::with_capacity(url.len());
        s.push_str(&url[..i + 8]);
        s.push_str("***");
        s.push_str(&url[end..]);
        return s;
    }
    if let Some((base, _)) = url.split_once('?') {
        return format!("{base}?…");
    }
    url.to_string()
}

fn helius_page_limit() -> u64 {
    env::var("HELIUS_GET_TOKEN_ACCOUNTS_LIMIT")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&n: &u64| n >= 1 && n <= 10_000)
        .unwrap_or(1000)
}

pub(crate) fn rpc_result(client: &Client, rpc_url: &str, body: Value) -> anyhow::Result<Value> {
    let res = client
        .post(rpc_url)
        .json(&body)
        .send()
        .context("solana rpc http")?
        .error_for_status()
        .context("solana rpc status")?;
    let v: Value = res.json().context("solana rpc json")?;
    if let Some(err) = v.get("error") {
        anyhow::bail!("solana rpc error: {err}");
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("solana rpc missing result"))
}

fn helius_post_result(client: &Client, url: &str, body: Value) -> anyhow::Result<Value> {
    let res = client.post(url).json(&body).send().context("helius http")?;
    let v: Value = res.json().context("helius json")?;
    if let Some(err) = v.get("error") {
        anyhow::bail!("helius rpc error: {err}");
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("helius missing result"))
}

fn parse_raw_token_amount(v: &Value) -> u128 {
    match v {
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                u as u128
            } else if let Some(i) = n.as_i64() {
                i.max(0) as u128
            } else {
                0
            }
        }
        Value::String(s) => s.trim().parse::<u128>().unwrap_or(0),
        _ => 0,
    }
}

/// Whether we can assign a USD value to a depositor row (NAV from `sharePrice` and/or AUM `sharesIssued` split).
pub(crate) fn depositor_can_value_usd(
    share_price_usd: f64,
    shares_issued_ui: f64,
    vault_aum_usd: f64,
) -> bool {
    let nav = share_price_usd.is_finite() && share_price_usd > 0.0;
    let frac = shares_issued_ui.is_finite()
        && shares_issued_ui > 0.0
        && vault_aum_usd.is_finite()
        && vault_aum_usd > 0.0;
    nav || frac
}

/// USD per depositor row: **`shares_ui * share_price_usd`** from Kamino metrics when `sharePrice > 0`
/// (NAV-aligned). Otherwise **`(shares_ui / shares_issued) * vault_aum_usd`** — the latter breaks if
/// `state.sharesIssued` units disagree with on-chain balances, hence NAV is preferred.
pub(crate) fn depositor_position_usd(
    shares_ui: f64,
    share_price_usd: f64,
    shares_issued_ui: f64,
    vault_aum_usd: f64,
) -> f64 {
    if share_price_usd.is_finite() && share_price_usd > 0.0 && shares_ui.is_finite() && shares_ui > 0.0 {
        return (shares_ui * share_price_usd).max(0.0);
    }
    if shares_issued_ui.is_finite()
        && shares_issued_ui > 0.0
        && vault_aum_usd.is_finite()
        && vault_aum_usd > 0.0
        && shares_ui.is_finite()
    {
        let frac = (shares_ui / shares_issued_ui).clamp(0.0, 1.0);
        return (frac * vault_aum_usd).max(0.0);
    }
    0.0
}

/// Full holder set via [Helius DAS `getTokenAccounts`](https://www.helius.dev/docs/api-reference/das/gettokenaccounts):
/// paginate by `mint`, sum raw `amount` per `owner` (multiple ATAs per wallet).
fn helius_shares_holder_pairs(
    client: &Client,
    helius_url: &str,
    shares_mint: &str,
    shares_mint_decimals: u8,
    share_price_usd: f64,
    shares_issued_ui: f64,
    vault_aum_usd: f64,
) -> anyhow::Result<Vec<(String, f64)>> {
    if shares_mint.is_empty()
        || !depositor_can_value_usd(share_price_usd, shares_issued_ui, vault_aum_usd)
    {
        return Ok(Vec::new());
    }

    let limit = helius_page_limit();
    let scale = 10_f64.powi(i32::from(shares_mint_decimals));

    let mut by_owner_raw: HashMap<String, u128> = HashMap::new();
    let mut cursor: Option<String> = None;
    for _page in 0usize..10_000 {
        let mut params = Map::new();
        params.insert("mint".to_string(), json!(shares_mint));
        params.insert("limit".to_string(), json!(limit));
        if let Some(ref c) = cursor {
            params.insert("cursor".to_string(), json!(c));
        }

        let body = json!({
            "jsonrpc": "2.0",
            "id": 1u64,
            "method": "getTokenAccounts",
            "params": params,
        });

        let result = helius_post_result(client, helius_url, body)?;
        let accounts = result
            .get("token_accounts")
            .and_then(|x| x.as_array())
            .cloned()
            .unwrap_or_default();

        for acc in &accounts {
            let owner = acc
                .get("owner")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if owner.is_empty() {
                continue;
            }
            let amt = parse_raw_token_amount(acc.get("amount").unwrap_or(&Value::Null));
            if amt == 0 {
                continue;
            }
            *by_owner_raw.entry(owner).or_insert(0) += amt;
        }

        let new_cursor = result
            .get("cursor")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from);

        if accounts.is_empty() {
            break;
        }

        let page_full = accounts.len() >= usize::try_from(limit).unwrap_or(usize::MAX);
        let cursor_stalls = match (&cursor, &new_cursor) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
        // Match common Helius DAS pagination scripts: stop when there's no usable cursor or the page
        // isn't full — avoids relying on stray `cursor` on the trailing partial page.
        if new_cursor.is_none() || !page_full || cursor_stalls {
            break;
        }
        cursor = new_cursor;
    }

    let mut merged: Vec<(String, f64)> = by_owner_raw
        .into_iter()
        .map(|(owner, raw)| {
            let shares_ui = (raw as f64) / scale;
            (owner, shares_ui)
        })
        .filter(|(_, s)| *s > 0.0 && s.is_finite())
        .collect();

    merged.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    Ok(merged)
}

/// Largest accounts path (fallback when DAS pagination fails): merged by wallet owner `(owner, shares_ui)`.
fn top_shares_holder_pairs(
    client: &Client,
    rpc_url: &str,
    shares_mint: &str,
    share_price_usd: f64,
    shares_issued_ui: f64,
    vault_aum_usd: f64,
) -> anyhow::Result<Vec<(String, f64)>> {
    if shares_mint.is_empty()
        || !depositor_can_value_usd(share_price_usd, shares_issued_ui, vault_aum_usd)
    {
        return Ok(Vec::new());
    }

    let result = rpc_result(
        client,
        rpc_url,
        json!({
            "jsonrpc": "2.0",
            "id": 1u64,
            "method": "getTokenLargestAccounts",
            "params": [shares_mint, { "commitment": "confirmed" }],
        }),
    )?;

    let entries = result
        .get("value")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut token_accounts: Vec<(String, f64)> = Vec::new();
    for e in &entries {
        let token_acc = e.get("address").and_then(|x| x.as_str()).unwrap_or("");
        if token_acc.is_empty() {
            continue;
        }
        let ui = e
            .get("uiAmount")
            .and_then(|x| x.as_f64())
            .or_else(|| {
                e.get("uiAmountString")
                    .and_then(|x| x.as_str())
                    .and_then(|s| s.parse().ok())
            })
            .unwrap_or(0.0);
        if ui > 0.0 && ui.is_finite() {
            token_accounts.push((token_acc.to_string(), ui));
        }
    }

    if token_accounts.is_empty() {
        return Ok(Vec::new());
    }

    let addrs: Vec<String> = token_accounts.iter().map(|(a, _)| a.clone()).collect();
    let result_ma = rpc_result(
        client,
        rpc_url,
        json!({
            "jsonrpc": "2.0",
            "id": 2u64,
            "method": "getMultipleAccounts",
            "params": [addrs, { "encoding": "jsonParsed", "commitment": "confirmed" }],
        }),
    )?;

    let acc_vals = result_ma
        .get("value")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut by_owner: HashMap<String, f64> = HashMap::new();
    for (i, (token_acc, ui)) in token_accounts.iter().enumerate() {
        let owner = acc_vals
            .get(i)
            .and_then(|slot| {
                if slot.is_null() {
                    return None;
                }
                slot.get("data").and_then(|d| {
                    d.get("parsed")
                        .and_then(|p| p.get("info"))
                        .and_then(|info| info.get("owner"))
                        .and_then(|o| o.as_str())
                })
            })
            .unwrap_or(token_acc.as_str())
            .to_string();
        *by_owner.entry(owner).or_insert(0.0) += ui;
    }

    let mut merged: Vec<(String, f64)> = by_owner.into_iter().collect();
    merged.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    Ok(merged)
}

/// Liquid holders only `(owner, shares_ui)` descending; DAS [`getTokenAccounts`] then SPL largest-accounts fallback.
pub(crate) fn liquid_share_holder_pairs(
    client: &Client,
    shares_mint: &str,
    shares_mint_decimals: u8,
    shares_issued_ui: f64,
    vault_aum_usd: f64,
    share_price_usd: f64,
) -> anyhow::Result<Vec<(String, f64)>> {
    let rpc = default_rpc_url();
    match helius_shares_holder_pairs(
        client,
        &rpc,
        shares_mint,
        shares_mint_decimals,
        share_price_usd,
        shares_issued_ui,
        vault_aum_usd,
    ) {
        Ok(rows) => return Ok(rows),
        Err(e) => {
            eprintln!(
                "getTokenAccounts failed for mint {shares_mint}: {e:#} — falling back to getTokenLargestAccounts"
            );
        }
    }
    top_shares_holder_pairs(
        client,
        &rpc,
        shares_mint,
        share_price_usd,
        shares_issued_ui,
        vault_aum_usd,
    )
}

/// Attach USD notions to sorted `(owner, shares_ui)` pairs.
pub(crate) fn finalize_holder_positions_usd(
    pairs_in_shares_ui_desc: Vec<(String, f64)>,
    share_price_usd: f64,
    shares_issued_ui: f64,
    vault_aum_usd: f64,
) -> Vec<(String, f64, f64)> {
    pairs_in_shares_ui_desc
        .into_iter()
        .map(|(owner, shares_ui)| {
            let usd = depositor_position_usd(shares_ui, share_price_usd, shares_issued_ui, vault_aum_usd);
            (owner, shares_ui, usd)
        })
        .collect()
}

