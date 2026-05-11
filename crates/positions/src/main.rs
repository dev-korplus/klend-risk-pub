use std::{
    collections::{HashMap, HashSet},
    error::Error,
    fs::File,
    path::Path,
    str::FromStr,
    thread::sleep,
    time::Duration,
};

use base64::{engine::general_purpose, Engine as _};
use csv::Writer;
use db::{open_db, DEFAULT_DB_PATH};
use reqwest::blocking::Client;
use rusqlite::{params, Transaction};
use serde_json::{json, Value};

use klend_interface::{
    state::{Obligation, Reserve},
    Fraction,
};
use solana_pubkey::Pubkey;

const DATA_DIR: &str = "data";
const HTTP_TIMEOUT_SECS: u64 = 45;
const HTTP_CONNECT_TIMEOUT_SECS: u64 = 15;
const HTTP_MAX_ATTEMPTS: usize = 4;
const HTTP_RETRY_BASE_DELAY_MS: u64 = 750;

/// Free-tier Helius JSON-RPC (`kvaults` mirrors this in `solana_depositors.rs`).
const HELIUS_JSON_RPC_URL: &str =
    "https://mainnet.helius-rpc.com/?api-key=YOUR_API_KEY";

fn rpc_url_label_for_log(url: &str) -> String {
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

fn get_json_with_retries(client: &Client, url: &str, context: &str) -> Result<Value, Box<dyn Error>> {
    let mut last_error: Option<reqwest::Error> = None;
    for attempt in 1..=HTTP_MAX_ATTEMPTS {
        match client.get(url).send() {
            Ok(response) => match response.error_for_status() {
                Ok(ok_response) => match ok_response.json::<Value>() {
                    Ok(json_value) => return Ok(json_value),
                    Err(error) => last_error = Some(error),
                },
                Err(error) => last_error = Some(error),
            },
            Err(error) => last_error = Some(error),
        }
        if attempt < HTTP_MAX_ATTEMPTS {
            let delay = HTTP_RETRY_BASE_DELAY_MS * (1 << (attempt - 1)) as u64;
            eprintln!(
                "[retry {}/{}] {} failed for {}. Sleeping {}ms",
                attempt, HTTP_MAX_ATTEMPTS, context, url, delay
            );
            sleep(Duration::from_millis(delay));
        }
    }
    match last_error {
        Some(error) => Err(format!(
            "{} failed after {} attempts for {}: {}",
            context, HTTP_MAX_ATTEMPTS, url, error
        )
        .into()),
        None => Err(format!(
            "{} failed after {} attempts for {}",
            context, HTTP_MAX_ATTEMPTS, url
        )
        .into()),
    }
}

fn post_json_with_retries(
    client: &Client,
    url: &str,
    payload: &Value,
    context: &str,
) -> Result<Value, Box<dyn Error>> {
    let mut last_error: Option<reqwest::Error> = None;
    for attempt in 1..=HTTP_MAX_ATTEMPTS {
        match client.post(url).json(payload).send() {
            Ok(response) => match response.error_for_status() {
                Ok(ok_response) => match ok_response.json::<Value>() {
                    Ok(json_value) => return Ok(json_value),
                    Err(error) => last_error = Some(error),
                },
                Err(error) => last_error = Some(error),
            },
            Err(error) => last_error = Some(error),
        }
        if attempt < HTTP_MAX_ATTEMPTS {
            let delay = HTTP_RETRY_BASE_DELAY_MS * (1 << (attempt - 1)) as u64;
            eprintln!(
                "[retry {}/{}] {} failed for {}. Sleeping {}ms",
                attempt, HTTP_MAX_ATTEMPTS, context, url, delay
            );
            sleep(Duration::from_millis(delay));
        }
    }
    match last_error {
        Some(error) => Err(format!(
            "{} failed after {} attempts for {}: {}",
            context, HTTP_MAX_ATTEMPTS, url, error
        )
        .into()),
        None => Err(format!(
            "{} failed after {} attempts for {}",
            context, HTTP_MAX_ATTEMPTS, url
        )
        .into()),
    }
}

#[derive(Debug)]
struct MarketConfig {
    name: String,
    lending_market: Pubkey,
}

#[derive(Debug)]
struct ReserveMeta {
    symbol: String,
    token_address: String,
    decimals: u8,
    price: f64,
    liquidation_threshold: f64,
}

/// One row per on-chain reserve: pool supply USD = idle liquidity + borrowed (oracle-priced).
#[derive(Clone)]
struct ReservePoolRow {
    market_name: String,
    market_pubkey: String,
    reserve: String,
    token: String,
    token_address: String,
    decimals: u8,
    price: f64,
    available_usd: f64,
    borrowed_usd: f64,
    pool_supply_usd: f64,
}

fn main() -> Result<(), Box<dyn Error>> {
    // ------------------------------------------------------------------------
    // CONFIG
    // ------------------------------------------------------------------------

    eprintln!("Solana RPC: {}", rpc_url_label_for_log(HELIUS_JSON_RPC_URL));

    // Kamino / KLend program
    let program_id = "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD";

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(HTTP_CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
        .build()?;
    let markets_url = format!(
        "https://api.kamino.finance/v2/kamino-market?programId={}",
        program_id
    );
    // Get Markets
    let markets_resp: Value = get_json_with_retries(&client, &markets_url, "kamino markets request")?;
    let market_rows = markets_resp
        .as_array()
        .ok_or("invalid market list response: expected array")?;
    let mut markets: Vec<MarketConfig> = Vec::new();
    for market in market_rows {
        let name = match market.get("name").and_then(|v| v.as_str()) {
            Some(value) => value.to_string(),
            None => continue,
        };
        let lending_market = match market.get("lendingMarket").and_then(|v| v.as_str()) {
            Some(value) => Pubkey::from_str(value)?,
            None => continue,
        };
        markets.push(MarketConfig {
            name,
            lending_market,
        });
    }
    println!("Loaded {} markets from Kamino API", markets.len());

    let target_markets: HashSet<Pubkey> = markets.iter().map(|m| m.lending_market).collect();
    let market_name_by_pubkey: HashMap<String, String> = markets
        .iter()
        .map(|m| (m.lending_market.to_string(), m.name.to_string()))
        .collect();

    // Get Reserves Per Market
    let mut reserves_by_market: HashMap<String, HashMap<String, ReserveMeta>> = HashMap::new();
    let mut reserve_pool_rows: Vec<ReservePoolRow> = Vec::new();
    for market in &markets {
        let reserve_metrics_url = format!(
            "https://api.kamino.finance/kamino-market/{}/reserves/metrics",
            market.lending_market
        );
        let reserve_metrics: Value =
            get_json_with_retries(&client, &reserve_metrics_url, "kamino reserve metrics request")?;
        let reserve_rows = match reserve_metrics.as_array() {
            Some(rows) => rows,
            None => continue,
        };

        let reserve_addresses: Vec<String> = reserve_rows
            .iter()
            .filter_map(|r| {
                r.get("reserve")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .collect();
        let mint_addresses: Vec<String> = reserve_rows
            .iter()
            .filter_map(|r| {
                r.get("liquidityTokenMint")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .collect();

        let reserve_payload = json!({
            "jsonrpc": "2.0",
            "id": "reserves",
            "method": "getMultipleAccounts",
            "params": [reserve_addresses, {"encoding": "base64"}]
        });
        let reserve_resp: Value = post_json_with_retries(
            &client,
            HELIUS_JSON_RPC_URL,
            &reserve_payload,
            "helius reserves getMultipleAccounts",
        )?;
        let mut onchain_reserves: HashMap<String, Reserve> = HashMap::new();
        if let (Some(addresses), Some(values)) = (
            reserve_payload["params"][0].as_array(),
            reserve_resp["result"]["value"].as_array(),
        ) {
            for (idx, account) in values.iter().enumerate() {
                let reserve_address = match addresses.get(idx).and_then(|v| v.as_str()) {
                    Some(value) => value.to_string(),
                    None => continue,
                };
                let encoded = match account["data"][0].as_str() {
                    Some(value) => value,
                    None => continue,
                };
                let data = match general_purpose::STANDARD.decode(encoded) {
                    Ok(value) => value,
                    Err(_) => continue,
                };
                if let Ok(reserve) = klend_interface::from_account_data::<Reserve>(&data) {
                    onchain_reserves.insert(reserve_address, *reserve);
                }
            }
        }
        // Get Mint Decimals
        let mint_payload = json!({
            "jsonrpc": "2.0",
            "id": "mints",
            "method": "getMultipleAccounts",
            "params": [mint_addresses, {"encoding": "base64"}]
        });
        let mint_resp: Value = post_json_with_retries(
            &client,
            HELIUS_JSON_RPC_URL,
            &mint_payload,
            "helius mints getMultipleAccounts",
        )?;
        let mut mint_decimals: HashMap<String, u8> = HashMap::new();
        if let (Some(mints), Some(values)) = (
            mint_payload["params"][0].as_array(),
            mint_resp["result"]["value"].as_array(),
        ) {
            for (idx, account) in values.iter().enumerate() {
                let mint = match mints.get(idx).and_then(|v| v.as_str()) {
                    Some(value) => value.to_string(),
                    None => continue,
                };
                let encoded = match account["data"][0].as_str() {
                    Some(value) => value,
                    None => continue,
                };
                let data = match general_purpose::STANDARD.decode(encoded) {
                    Ok(value) => value,
                    Err(_) => continue,
                };
                if data.len() > 44 {
                    mint_decimals.insert(mint, data[44]);
                }
            }
        }

        // Construct Reserve Meta
        let mut market_reserves: HashMap<String, ReserveMeta> = HashMap::new();
        for r in reserve_rows {
            let address = match r.get("reserve").and_then(|v| v.as_str()) {
                Some(value) => value.to_string(),
                None => continue,
            };
            let symbol = match r.get("liquidityToken").and_then(|v| v.as_str()) {
                Some(value) => value.to_string(),
                None => continue,
            };
            let mint = match r.get("liquidityTokenMint").and_then(|v| v.as_str()) {
                Some(value) => value.to_string(),
                None => continue,
            };
            let reserve = onchain_reserves.get(&address);
            let price = reserve
                .map(|v| Fraction::from_bits(v.market_price()).to_num::<f64>())
                .unwrap_or(0.0);
            let liquidation_threshold = reserve
                .map(|v| v.liquidation_threshold_pct() as f64 / 100.0)
                .unwrap_or(0.0);
            let decimals = reserve
                .map(|v| v.mint_decimals() as u8)
                .or_else(|| mint_decimals.get(&mint).copied())
                .unwrap_or(0);

            market_reserves.insert(
                address,
                ReserveMeta {
                    symbol,
                    token_address: mint,
                    decimals,
                    price,
                    liquidation_threshold,
                },
            );
        }
        println!(
            "Loaded {} reserves for {}",
            market_reserves.len(),
            market.name
        );
        for (reserve_addr, meta) in &market_reserves {
            let Some(reserve) = onchain_reserves.get(reserve_addr) else {
                continue;
            };
            let scale = 10f64.powi(meta.decimals as i32);
            // Same scaling as obligation borrow legs: _sf → float, then ÷ 10^decimals for token units.
            let borrowed_tokens = Fraction::from_bits(reserve.borrowed_amount()).to_num::<f64>()
                / scale;
            let borrowed_usd = borrowed_tokens * meta.price;
            let available_tokens = reserve.available_liquidity() as f64 / scale;
            let available_usd = available_tokens * meta.price;
            reserve_pool_rows.push(ReservePoolRow {
                market_name: market.name.clone(),
                market_pubkey: market.lending_market.to_string(),
                reserve: reserve_addr.clone(),
                token: meta.symbol.clone(),
                token_address: meta.token_address.clone(),
                decimals: meta.decimals,
                price: meta.price,
                available_usd,
                borrowed_usd,
                pool_supply_usd: borrowed_usd + available_usd,
            });
        }
        reserves_by_market.insert(market.lending_market.to_string(), market_reserves);
    }

    // ------------------------------------------------------------------------
    // RPC: getProgramAccounts with memcmp filter
    // ------------------------------------------------------------------------
    //
    // Fetch all program accounts and filter by decoded obligation.lending_market.
    let payload = json!({
        "jsonrpc": "2.0",
        "id": "1",
        "method": "getProgramAccounts",
        "params": [
            program_id,
            {
                "encoding": "base64",
                "filters": [
                    {
                        "dataSize": 3344
                    }
                ]
            }
        ]
    });

    let resp: serde_json::Value = post_json_with_retries(
        &client,
        HELIUS_JSON_RPC_URL,
        &payload,
        "helius getProgramAccounts",
    )?;

    if let Some(err) = resp.get("error") {
        return Err(format!("RPC error: {}", err).into());
    }

    let accounts = resp["result"]
        .as_array()
        .ok_or("invalid RPC response: missing result array")?;

    println!("Found {} obligation accounts", accounts.len());

    // ------------------------------------------------------------------------
    // CSV setup
    // ------------------------------------------------------------------------

    let output_path = Path::new(DATA_DIR).join("kamino_market.csv");
    let file = File::create(&output_path)?;
    let mut wtr = Writer::from_writer(file);
    let mut conn = open_db(DEFAULT_DB_PATH)?;
    conn.execute("DELETE FROM positions", [])?;
    conn.execute("DELETE FROM reserve_pool", [])?;
    let tx = conn.transaction()?;
    for row in &reserve_pool_rows {
        tx.execute(
            "
            INSERT INTO reserve_pool (
                market_name, market, reserve, token, token_address,
                decimals, price, available_usd, borrowed_usd, pool_supply_usd
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ",
            params![
                row.market_name,
                row.market_pubkey,
                row.reserve,
                row.token,
                row.token_address,
                i64::from(row.decimals),
                row.price,
                row.available_usd,
                row.borrowed_usd,
                row.pool_supply_usd,
            ],
        )?;
    }

    wtr.write_record(&[
        "market_name",
        "market",
        "user",
        "obligation",
        "last_updated_slot",
        "last_update_stale",
        "token",
        "type",
        "amount",
        "usd_value",
        "hf",
        "ltv",
        "lltv",
    ])?;

    // ------------------------------------------------------------------------
    // Parse each obligation
    // ------------------------------------------------------------------------

    let mut skipped_accounts = 0usize;
    let mut written_obligations = 0usize;
    for acc in accounts {
        let obligation_pubkey = acc["pubkey"].as_str().unwrap_or_default().to_string();
        let data_base64 = acc["account"]["data"][0]
            .as_str()
            .ok_or("missing account data")?;

        let data = general_purpose::STANDARD.decode(data_base64)?;

        let obligation: Obligation = match klend_interface::from_account_data::<Obligation>(&data) {
            Ok(obligation) => obligation.clone(),
            Err(_) => {
                skipped_accounts += 1;
                continue;
            }
        };
        if !target_markets.contains(&obligation.lending_market) {
            continue;
        }

        let owner = obligation.owner.to_string();
        let market = obligation.lending_market.to_string();
        let market_name = market_name_by_pubkey
            .get(&market)
            .cloned()
            .unwrap_or_else(|| "Unknown".to_string());
        let market_reserves = match reserves_by_market.get(&market) {
            Some(value) => value,
            None => continue,
        };
        let mut rows: Vec<(&'static str, String, String, f64, u8, f64, f64, f64)> = Vec::new();

        // ---------------- Deposits ----------------

        for d in &obligation.deposits {
            if d.deposit_reserve == Pubkey::default() {
                continue;
            }
            if let Some(meta) = market_reserves.get(&d.deposit_reserve.to_string()) {
                let usd_value = Fraction::from_bits(d.market_value()).to_num::<f64>();
                let amount = if meta.price > 0.0 {
                    usd_value / meta.price
                } else {
                    0.0
                };
                rows.push((
                    "supply",
                    meta.symbol.clone(),
                    meta.token_address.clone(),
                    meta.price,
                    meta.decimals,
                    amount,
                    usd_value,
                    meta.liquidation_threshold,
                ));
            }
        }

        // ---------------- Borrows ----------------

        for b in &obligation.borrows {
            if b.borrow_reserve == Pubkey::default() {
                continue;
            }

            if let Some(meta) = market_reserves.get(&b.borrow_reserve.to_string()) {
                // Same as deposits: priced leg from obligation (`market_value_sf`), not amount * meta.price.
                let usd_value = Fraction::from_bits(b.market_value()).to_num::<f64>();
                let amount = if meta.price > 0.0 {
                    usd_value / meta.price
                } else {
                    0.0
                };
                rows.push((
                    "borrow",
                    meta.symbol.clone(),
                    meta.token_address.clone(),
                    meta.price,
                    meta.decimals,
                    amount,
                    usd_value,
                    meta.liquidation_threshold,
                ));
            }
        }

        // Kamino-aligned risk scalars from obligation aggregates (matches `is_liquidatable`:
        // liquidatable iff borrow-factor-adjusted debt > unhealthy borrow value).
        let deposited = Fraction::from_bits(obligation.deposited_value()).to_num::<f64>();
        let unhealthy = Fraction::from_bits(obligation.unhealthy_borrow_value()).to_num::<f64>();
        let debt_bf = Fraction::from_bits(obligation.borrow_factor_adjusted_debt_value())
            .to_num::<f64>();
        let hf = if debt_bf > 0.0 {
            unhealthy / debt_bf
        } else {
            f64::INFINITY
        };
        let ltv = if deposited > 0.0 {
            debt_bf / deposited
        } else {
            0.0
        };

        if rows.is_empty() {
            continue;
        }
        written_obligations += 1;

        for (position_type, token, token_address, price, decimals, amount, usd_value, lltv) in rows {
            insert_position_row(
                &tx,
                &market_name,
                &market,
                &owner,
                &obligation_pubkey,
                obligation.last_update.slot as i64,
                obligation.last_update.stale,
                &token,
                &token_address,
                price,
                i64::from(decimals),
                position_type,
                amount,
                usd_value,
                hf,
                ltv,
                lltv,
            )?;
            wtr.write_record(&[
                &market_name,
                &market,
                &owner,
                &obligation_pubkey,
                &obligation.last_update.slot.to_string(),
                &obligation.last_update.stale.to_string(),
                &token,
                position_type,
                &format!("{:.6}", amount),
                &format!("{:.2}", usd_value),
                &format!("{:.3}", hf),
                &format!("{:.3}", ltv),
                &format!("{:.3}", lltv),
            ])?;
        }
    }

    wtr.flush()?;
    tx.commit()?;

    println!(
        "Saved {} obligations to {} (skipped {})",
        written_obligations,
        output_path.display(),
        skipped_accounts
    );

    Ok(())
}

fn insert_position_row(
    tx: &Transaction<'_>,
    market_name: &str,
    market: &str,
    user: &str,
    obligation: &str,
    last_updated_slot: i64,
    last_update_stale: u8,
    token: &str,
    token_address: &str,
    price: f64,
    decimals: i64,
    position_type: &str,
    amount: f64,
    usd_value: f64,
    hf: f64,
    ltv: f64,
    lltv: f64,
) -> rusqlite::Result<()> {
    tx.execute(
        "
        INSERT INTO positions (
            market_name,
            market,
            user,
            obligation,
            last_updated_slot,
            last_update_stale,
            token,
            token_address,
            price,
            decimals,
            position_type,
            amount,
            usd_value,
            hf,
            ltv,
            lltv
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ",
        params![
            market_name,
            market,
            user,
            obligation,
            last_updated_slot,
            last_update_stale,
            token,
            token_address,
            price,
            decimals,
            position_type,
            amount,
            usd_value,
            hf,
            ltv,
            lltv,
        ],
    )?;
    Ok(())
}
