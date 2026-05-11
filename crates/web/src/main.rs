use std::collections::HashMap;
use std::{env, path::PathBuf, sync::Arc};

use anyhow::Context as _;
use axum::{
    extract::{Path, Query, State},
    http::Method,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use rusqlite::OptionalExtension as _;
use serde::Deserialize;
use serde_json::json;
use tower_http::cors::CorsLayer;

#[derive(Clone)]
struct AppState {
    db_path: PathBuf,
}

/// Optional `market` / `token` query scope (overview, HF buckets, etc.).
#[derive(Debug, Deserialize, Default)]
struct ScopeFilter {
    market: Option<String>,
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenTvlParams {
    market: Option<String>,
    #[serde(default = "default_limit")]
    limit: usize,
    /// When set, tiles are venues (markets) where this asset appears — cross-venue mosaic.
    token: Option<String>,
}

fn default_limit() -> usize {
    24
}

#[derive(Debug, Deserialize)]
struct PopularTokensParams {
    #[serde(default = "default_popular_limit")]
    limit: usize,
    market: Option<String>,
}

fn default_popular_limit() -> usize {
    64
}

/// Treat empty / whitespace-only strings like missing scope (avoids `?market=` → `Some("")` matching nothing).
/// Leading/trailing whitespace is stripped so query values match DB `TEXT` rows.
fn opt_nonempty(s: Option<String>) -> Option<String> {
    s.and_then(|t| {
        let t = t.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    })
}

#[derive(Debug, Deserialize)]
struct ExposureDonutParams {
    #[serde(default = "default_exposure_leg")]
    leg: String,
    market: Option<String>,
    token: Option<String>,
}

fn default_exposure_leg() -> String {
    "supply".to_string()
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
            anyhow::bail!(
                "RISK_DB_PATH points to a missing file: {}",
                p.display()
            )
        };
    }

    let tail = PathBuf::from(db::DEFAULT_DB_PATH);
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
        db::DEFAULT_DB_PATH,
        cwd.display()
    )
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let orphans: Vec<String> = env::args().skip(1).collect();
    if !orphans.is_empty() {
        eprintln!(
            "warning: ignoring stray argv {:?}; set RISK_DB_PATH / RISK_WEB_ADDR via env if needed.",
            orphans
        );
    }

    let db_path = resolve_db_path()?;
    eprintln!("sqlite: {}", db_path.display());

    let state = Arc::new(AppState { db_path });
    let app = Router::new()
        .route("/health", get(health))
        .route("/api/overview", get(overview))
        .route("/api/markets", get(markets))
        .route("/api/tokens/popular", get(tokens_popular))
        .route("/api/charts/exposure-donut", get(exposure_donut))
        .route("/api/charts/hf-buckets", get(hf_buckets))
        .route("/api/charts/token-tvl", get(token_tvl))
        .route("/api/charts/market-obligation-bars", get(market_obligation_bars))
        .route("/api/vaults/:address/depositors", get(vault_depositors))
        .route(
            "/api/vaults/:address/allocation",
            get(vault_allocation_detail),
        )
        .route(
            "/api/vaults/:address/collateral-donut",
            get(vault_collateral_donut),
        )
        .route(
            "/api/vaults/:address/top-debt-positions",
            get(vault_top_debt_positions),
        )
        .route("/api/vaults", get(vaults_list))
        .with_state(state)
        .layer(
            CorsLayer::new()
                .allow_origin(tower_http::cors::Any)
                .allow_methods([Method::GET]),
        );

    let addr = env::var("RISK_WEB_ADDR").unwrap_or_else(|_| "127.0.0.1:3030".to_string());
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| {
            format!(
                "bind {} failed — port in use. Stop other `web` process or \
                 try RISK_WEB_ADDR=127.0.0.1:3031 and match VITE_API_PORT in vite.config.",
                addr
            )
        })?;
    eprintln!("web listening on http://{}", addr);
    axum::serve(listener, app).await?;
    Ok(())
}

async fn health(State(state): State<Arc<AppState>>) -> Result<Json<serde_json::Value>, ApiError> {
    let path = state.db_path.clone();
    let ok = tokio::task::spawn_blocking(move || {
        let conn = db::open_db(path)?;
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM positions", [], |r| r.get(0))?;
        Ok::<_, rusqlite::Error>(n)
    })
    .await
    .context("join")??;
    Ok(Json(json!({ "ok": true, "positions_rows": ok })))
}

async fn markets(State(state): State<Arc<AppState>>) -> Result<Json<serde_json::Value>, ApiError> {
    let path = state.db_path.clone();
    let rows = tokio::task::spawn_blocking(move || {
        let conn = db::open_db(path)?;
        let mut stmt = conn.prepare(
            "
            SELECT
              market_name,
              SUM(CASE WHEN position_type = 'borrow' THEN usd_value ELSE 0 END) AS borrow_usd,
              SUM(CASE WHEN position_type = 'supply' THEN usd_value ELSE 0 END) AS supply_usd,
              COUNT(DISTINCT obligation) AS obligations
            FROM positions
            GROUP BY market_name
            ORDER BY borrow_usd DESC
            ",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "name": r.get::<_, String>(0)?,
                    "borrow_usd": r.get::<_, f64>(1)?,
                    "supply_usd": r.get::<_, f64>(2)?,
                    "obligations": r.get::<_, i64>(3)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok::<_, rusqlite::Error>(rows)
    })
    .await
    .context("join")??;
    Ok(Json(json!(rows)))
}

async fn overview(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ScopeFilter>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = state.db_path.clone();
    let market_query = opt_nonempty(q.market.clone());
    let token_query = opt_nonempty(q.token.clone());
    let market_echo = market_query.clone();
    let token_echo = token_query.clone();
    let row = tokio::task::spawn_blocking(move || -> anyhow::Result<(f64, f64, i64, i64, i64, i64)> {
        let conn = db::open_db(path)?;
        let mut sql = String::from(
            "
            SELECT
              COALESCE(SUM(CASE WHEN position_type = 'borrow' THEN usd_value ELSE 0 END), 0),
              COALESCE(SUM(CASE WHEN position_type = 'supply' THEN usd_value ELSE 0 END), 0),
              COUNT(DISTINCT obligation),
              COUNT(DISTINCT CASE WHEN position_type = 'borrow' THEN obligation END),
              COUNT(DISTINCT market_name),
              COUNT(DISTINCT user)
            FROM positions
            WHERE 1=1
            ",
        );
        let tup = match (&market_query, &token_query) {
            (Some(m), _) => {
                sql.push_str(" AND market_name = ? ");
                conn.query_row(&sql, rusqlite::params![m], |r| {
                    Ok((
                        r.get::<_, f64>(0)?,
                        r.get::<_, f64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })?
            }
            (None, Some(t)) => {
                sql.push_str(" AND token = ? ");
                let (
                    borrow_usd,
                    obligation_supply_usd,
                    obligations,
                    obligations_with_borrow,
                    markets,
                    distinct_wallets,
                ) = conn.query_row(&sql, rusqlite::params![t], |r| {
                    Ok((
                        r.get::<_, f64>(0)?,
                        r.get::<_, f64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })?;
                let pool_supply_usd: f64 = conn
                    .query_row(
                        "SELECT COALESCE(SUM(pool_supply_usd), 0) FROM reserve_pool WHERE token = ?1",
                        rusqlite::params![t],
                        |r| r.get(0),
                    )
                    .unwrap_or(0.0);
                let supply_usd = if pool_supply_usd > 0.0 {
                    pool_supply_usd
                } else {
                    obligation_supply_usd
                };
                (
                    borrow_usd,
                    supply_usd,
                    obligations,
                    obligations_with_borrow,
                    markets,
                    distinct_wallets,
                )
            }
            (None, None) => conn.query_row(&sql, [], |r| {
                Ok((
                    r.get::<_, f64>(0)?,
                    r.get::<_, f64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })?,
        };
        Ok(tup)
    })
    .await
    .context("join")??;

    let (
        borrow_usd,
        supply_usd,
        obligations,
        obligations_with_borrow,
        markets,
        distinct_wallets,
    ) = row;
    let utilization = if supply_usd > 0.0 {
        Some(borrow_usd / supply_usd)
    } else {
        None
    };

    Ok(Json(json!({
        "borrow_usd": borrow_usd,
        "supply_usd": supply_usd,
        "utilization": utilization,
        "obligations": obligations,
        "obligations_with_borrow": obligations_with_borrow,
        "markets": markets,
        "distinct_wallets": distinct_wallets,
        "market_filter": market_echo,
        "token_filter": token_echo,
    })))
}

async fn tokens_popular(
    State(state): State<Arc<AppState>>,
    Query(q): Query<PopularTokensParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = state.db_path.clone();
    let limit = q.limit.clamp(1, 200);
    let market_q = opt_nonempty(q.market.clone());
    let rows = tokio::task::spawn_blocking(move || {
        let conn = db::open_db(path)?;
        let mut sql = String::from(
            "
            SELECT token, SUM(ABS(usd_value)) AS vol
            FROM positions
            WHERE 1=1
            ",
        );
        if market_q.is_some() {
            sql.push_str(" AND market_name = ? ");
        }
        sql.push_str(
            "
            GROUP BY token
            ORDER BY vol DESC
            LIMIT ?
            ",
        );

        let rows: Vec<serde_json::Value> = if let Some(ref m) = market_q {
            let mut stmt = conn.prepare(&sql)?;
            let mapped = stmt.query_map(rusqlite::params![m, limit], |r| {
                Ok(json!({
                    "token": r.get::<_, String>(0)?,
                    "volume_usd": r.get::<_, f64>(1)?,
                }))
            })?;
            mapped.collect::<Result<Vec<_>, _>>()?
        } else {
            let mut stmt = conn.prepare(&sql)?;
            let mapped = stmt.query_map(rusqlite::params![limit], |r| {
                Ok(json!({
                    "token": r.get::<_, String>(0)?,
                    "volume_usd": r.get::<_, f64>(1)?,
                }))
            })?;
            mapped.collect::<Result<Vec<_>, _>>()?
        };

        Ok::<_, rusqlite::Error>(rows)
    })
    .await
    .context("join")??;

    Ok(Json(json!(rows)))
}

async fn exposure_donut(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ExposureDonutParams>,
) -> Result<Response, ApiError> {
    let leg = q.leg.to_lowercase();
    if !matches!(leg.as_str(), "borrow" | "supply" | "all") {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "leg must be borrow, supply, or all" })),
        )
            .into_response());
    }

    let market_q = opt_nonempty(q.market.clone());
    let token_q = opt_nonempty(q.token.clone());
    let group_by_token = market_q.is_some();
    let path = state.db_path.clone();
    let leg_c = leg.clone();

    let payload = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let conn = db::open_db(path)?;

        let group_col = if group_by_token {
            "token"
        } else {
            "market_name"
        };

        let mut sql = format!(
            "
            SELECT {gc} AS name, SUM(usd_value) AS usd
            FROM positions
            WHERE 1=1
            ",
            gc = group_col
        );

        match leg_c.as_str() {
            "borrow" => sql.push_str(" AND position_type = 'borrow' "),
            "supply" => sql.push_str(" AND position_type = 'supply' "),
            _ => {}
        }

        if market_q.is_some() {
            sql.push_str(" AND market_name = ? ");
        }
        if token_q.is_some() {
            sql.push_str(" AND token = ? ");
        }

        sql.push_str(" GROUP BY ");
        sql.push_str(group_col);
        sql.push_str(
            "
            HAVING SUM(usd_value) != 0
            ORDER BY ABS(SUM(usd_value)) DESC
            ",
        );

        fn row_slice(r: &rusqlite::Row<'_>) -> rusqlite::Result<serde_json::Value> {
            Ok(json!({
                "name": r.get::<_, String>(0)?,
                "usd": r.get::<_, f64>(1)?,
            }))
        }

        let rows: Vec<serde_json::Value> = match (&market_q, &token_q) {
            (Some(m), Some(t)) => {
                let mut stmt = conn.prepare(&sql)?;
                let mapped = stmt.query_map(rusqlite::params![m, t], row_slice)?;
                mapped.collect::<Result<Vec<_>, _>>()?
            }
            (Some(m), None) => {
                let mut stmt = conn.prepare(&sql)?;
                let mapped = stmt.query_map(rusqlite::params![m], row_slice)?;
                mapped.collect::<Result<Vec<_>, _>>()?
            }
            (None, Some(t)) => {
                let mut stmt = conn.prepare(&sql)?;
                let mapped = stmt.query_map(rusqlite::params![t], row_slice)?;
                mapped.collect::<Result<Vec<_>, _>>()?
            }
            (None, None) => {
                let mut stmt = conn.prepare(&sql)?;
                let mapped = stmt.query_map([], row_slice)?;
                mapped.collect::<Result<Vec<_>, _>>()?
            }
        };

        let total: f64 = rows
            .iter()
            .filter_map(|v| v.get("usd").and_then(|x| x.as_f64()))
            .sum();

        Ok(json!({
            "group_by": if group_by_token { "token" } else { "venue" },
            "leg": leg_c,
            "market": market_q,
            "token_filter": token_q,
            "total_usd": total,
            "slices": rows,
        }))
    })
    .await
    .context("join")??;

    Ok(Json(payload).into_response())
}

async fn hf_buckets(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ScopeFilter>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = state.db_path.clone();
    let market = opt_nonempty(q.market.clone());
    let token = opt_nonempty(q.token.clone());
    let payload = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let conn = db::open_db(path)?;
        let mut sql = String::from(
            "
            SELECT MAX(hf) AS hf,
                   COALESCE(SUM(usd_value), 0) AS borrow_usd
            FROM positions
            WHERE position_type = 'borrow'
            ",
        );
        if market.is_some() {
            sql.push_str(" AND market_name = ? ");
        }
        if token.is_some() {
            sql.push_str(" AND token = ? ");
        }
        sql.push_str(
            "
            GROUP BY obligation
            ",
        );
        let obligs: Vec<(f64, f64)> = match (&market, &token) {
            (Some(m), Some(t)) => {
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(rusqlite::params![m, t], |r| {
                    Ok((r.get::<_, f64>(0)?, r.get::<_, f64>(1)?))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            }
            (Some(m), None) => {
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(rusqlite::params![m], |r| {
                    Ok((r.get::<_, f64>(0)?, r.get::<_, f64>(1)?))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            }
            (None, Some(t)) => {
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(rusqlite::params![t], |r| {
                    Ok((r.get::<_, f64>(0)?, r.get::<_, f64>(1)?))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            }
            (None, None) => {
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map([], |r| {
                    Ok((r.get::<_, f64>(0)?, r.get::<_, f64>(1)?))
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            }
        };

        let buckets = bucket_health_factor_debt(&obligs);
        let total_borrow: f64 = obligs.iter().map(|(_, d)| d).sum();
        Ok(json!({
            "buckets": buckets,
            "obligations_with_borrow": obligs.len(),
            "total_borrow_usd_in_scope": total_borrow,
            "market": market,
            "token_filter": token,
        }))
    })
    .await
    .context("join")??;

    Ok(Json(payload))
}

fn hf_bucket_specs() -> &'static [(Option<f64>, Option<f64>, &'static str)] {
    &[
        (None, Some(1.0), "< 1"),
        (Some(1.0), Some(1.05), "1.00–1.05"),
        (Some(1.05), Some(1.10), "1.05–1.10"),
        (Some(1.10), Some(1.20), "1.10–1.20"),
        (Some(1.20), Some(1.50), "1.20–1.50"),
        (Some(1.50), Some(2.00), "1.50–2.00"),
        (Some(2.00), Some(5.00), "2.00–5.00"),
        (Some(5.00), Some(50.00), "5.00–50"),
        (Some(50.0), Some(500.0), "50–500"),
        (Some(500.0), None, "≥ 500 / spotless"),
    ]
}

fn in_hf_bucket(hf: f64, lo_inc: Option<f64>, hi_ex: Option<f64>) -> bool {
    let ok_lo = match lo_inc {
        None => hf < hi_ex.unwrap(),
        Some(lo) => hf >= lo,
    };
    let ok_hi = match hi_ex {
        None => true,
        Some(hi) => hf < hi,
    };
    ok_lo && ok_hi
}

/// Per HF band: cumulative borrow USD for obligations whose max HF falls in that band.
/// HF is Kamino-aligned: unhealthy_borrow_value / borrow_factor_adjusted_debt (from `positions` rows).
fn bucket_health_factor_debt(obligs: &[(f64, f64)]) -> Vec<serde_json::Value> {
    hf_bucket_specs()
        .iter()
        .map(|(lo, hi, label)| {
            let debt: f64 = obligs
                .iter()
                .filter(|(hf, _)| {
                    if hf.is_nan() {
                        return false;
                    }
                    in_hf_bucket(*hf, *lo, *hi)
                })
                .map(|(_, d)| d)
                .sum();
            json!({ "label": label, "debt_usd": debt })
        })
        .collect()
}

async fn token_tvl(
    State(state): State<Arc<AppState>>,
    Query(q): Query<TokenTvlParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = state.db_path.clone();
    let market_query = opt_nonempty(q.market.clone());
    let token_query = opt_nonempty(q.token.clone());
    let market_echo = market_query.clone();
    let token_echo = token_query.clone();
    let limit = q.limit.clamp(1, 128);

    // Cross-venue mosaic: group by lending market_name for one asset.
    let (group_by, rows) = tokio::task::spawn_blocking(move || {
        let conn = db::open_db(path)?;
        if let Some(ref t) = token_query {
            let mut rows: Vec<serde_json::Value> = if sqlite_table_exists(&conn, "reserve_pool")? {
                let sql = "
            SELECT name, supply_usd, borrow_usd
            FROM (
                SELECT
                    r.market_name AS name,
                    COALESCE(SUM(r.pool_supply_usd), 0) AS supply_usd,
                    COALESCE((
                        SELECT SUM(p.usd_value)
                        FROM positions p
                        WHERE p.market_name = r.market_name
                          AND p.token = ?1
                          AND p.position_type = 'borrow'
                    ), 0) AS borrow_usd
                FROM reserve_pool r
                WHERE r.token = ?1
                GROUP BY r.market_name
            ) AS per_venue
            WHERE supply_usd != 0 OR borrow_usd != 0
            ORDER BY ABS(supply_usd) + ABS(borrow_usd) DESC
            ";
                let mut stmt = conn.prepare(sql)?;
                let mapped = stmt.query_map(rusqlite::params![t], |r| row_tvl_tile(r))?;
                mapped.collect::<Result<Vec<_>, _>>()?
            } else {
                // Older snapshots without `reserve_pool`: per-venue notionals from obligations only.
                let sql = "
            SELECT market_name AS name,
                   SUM(CASE WHEN position_type = 'supply' THEN usd_value ELSE 0 END) AS supply_usd,
                   SUM(CASE WHEN position_type = 'borrow' THEN usd_value ELSE 0 END) AS borrow_usd
            FROM positions
            WHERE token = ?1
            GROUP BY market_name
            HAVING SUM(CASE WHEN position_type = 'supply' THEN usd_value ELSE 0 END) != 0
                OR SUM(CASE WHEN position_type = 'borrow' THEN usd_value ELSE 0 END) != 0
            ORDER BY ABS(SUM(CASE WHEN position_type = 'supply' THEN usd_value ELSE 0 END))
                   + ABS(SUM(CASE WHEN position_type = 'borrow' THEN usd_value ELSE 0 END)) DESC
            ";
                let mut stmt = conn.prepare(sql)?;
                let mapped = stmt.query_map(rusqlite::params![t], |r| row_tvl_tile(r))?;
                mapped.collect::<Result<Vec<_>, _>>()?
            };
            rows.truncate(limit as usize);
            return Ok::<_, rusqlite::Error>(("venue", rows));
        }

        let (group_by, mut sql): (&'static str, String) = (
            "token",
            {
                let mut s = String::from(
                    "
            SELECT token AS name,
                   SUM(CASE WHEN position_type = 'supply' THEN usd_value ELSE 0 END) AS supply_usd,
                   SUM(CASE WHEN position_type = 'borrow' THEN usd_value ELSE 0 END) AS borrow_usd
            FROM positions
            WHERE 1=1
            ",
                );
                if market_query.is_some() {
                    s.push_str(" AND market_name = ? ");
                }
                s
            },
        );

        sql.push_str(
            "
            GROUP BY token
            HAVING SUM(CASE WHEN position_type = 'supply' THEN usd_value ELSE 0 END) != 0
                OR SUM(CASE WHEN position_type = 'borrow' THEN usd_value ELSE 0 END) != 0
            ORDER BY ABS(SUM(CASE WHEN position_type = 'supply' THEN usd_value ELSE 0 END))
                   + ABS(SUM(CASE WHEN position_type = 'borrow' THEN usd_value ELSE 0 END)) DESC
            ",
        );

        let mut rows: Vec<serde_json::Value> = match &market_query {
            Some(m) => {
                let mut stmt = conn.prepare(&sql)?;
                let mapped = stmt.query_map(rusqlite::params![m], |r| row_tvl_tile(r))?;
                mapped.collect::<Result<Vec<_>, _>>()?
            }
            None => {
                let mut stmt = conn.prepare(&sql)?;
                let mapped = stmt.query_map([], |r| row_tvl_tile(r))?;
                mapped.collect::<Result<Vec<_>, _>>()?
            }
        };
        rows.truncate(limit as usize);

        Ok::<_, rusqlite::Error>((group_by, rows))
    })
    .await
    .context("join")??;

    Ok(Json(json!({
        "group_by": group_by,
        "tiles": rows,
        "limit": limit,
        "market": market_echo,
        "token_filter": token_echo,
    })))
}

fn row_tvl_tile(r: &rusqlite::Row<'_>) -> rusqlite::Result<serde_json::Value> {
    Ok(json!({
        "name": r.get::<_, String>(0)?,
        "supply_usd": r.get::<_, f64>(1)?,
        "borrow_usd": r.get::<_, f64>(2)?,
    }))
}

fn depositors_pipeline_human(tag: &str) -> String {
    let t = tag.trim();
    if t.is_empty() {
        return "Pipeline not recorded (legacy DB or pre–kvaults refresh).".to_string();
    }
    match t {
        "helius_das+kfarms" => "Liquid: Helius `getTokenAccounts` (DAS) on the shares mint + KFarms `UserState` stake merged per wallet.".to_string(),
        "helius_das" => "Liquid: Helius `getTokenAccounts` (DAS) on the shares mint; KFarms merge off (no farm or `KVAULTS_MERGE_KFARMS_STAKE=0`).".to_string(),
        "spl_gpa+kfarms" => "Liquid: SPL legacy token `getProgramAccounts(V2)` (`KVAULTS_SPL_HOLDERS_SOURCE=gpa`) + KFarms stake merged per wallet.".to_string(),
        "spl_gpa" => "Liquid: SPL token program GPA only; KFarms merge off.".to_string(),
        _ => format!("Pipeline tag `{t}` (see `KVAULTS_*` env and `kvaults` source)."),
    }
}

fn depositor_panel_source_note(
    pipeline_tag: &str,
    pipeline_caption: &str,
    enumerated_wallets: i64,
    kamino_number_of_holders: i64,
    custody_concentration_hint: bool,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(pipeline_caption.to_string());
    parts.push(format!(
        "USD per row = Kamino sharePrice × merged shares (vault metrics snapshot). Enumerated wallets this run: {}; Kamino `numberOfHolders`: {}.",
        enumerated_wallets, kamino_number_of_holders
    ));
    if pipeline_tag.contains("kfarms") {
        parts.push(
            "Attributed end-user keys should line up with Jupiter / Kamino `/kvaults/users/{wallet}/positions` (share amounts and ~0.01% USD rounding). A program or custody wallet can still hold most of the SPL supply and rank first even while farm state attributes the same economics to many users."
                .to_string(),
        );
    }
    if pipeline_tag.trim().is_empty() {
        parts.push("Re-run `cargo run -p kvaults` on a current build to persist `depositors_pipeline` on each vault row.".to_string());
    }
    if custody_concentration_hint {
        parts.push(format!(
            "Heuristic: enumerated rows ({enumerated_wallets}) are far below Kamino’s holder count ({kamino_number_of_holders}) — expect heavy routing/custody; prefer per-wallet tools for economic concentration."
        ));
    }
    parts.join(" ")
}

/// Explains why rank order can diverge from app “portfolio” views: SPL custody vs KFarms stake.
fn depositor_distribution_analysis(rows: &[serde_json::Value]) -> serde_json::Value {
    if rows.is_empty() {
        return serde_json::Value::Null;
    }
    let sum_l: f64 = rows
        .iter()
        .filter_map(|v| v.get("shares_liquid_ui").and_then(|x| x.as_f64()))
        .sum();
    let sum_f: f64 = rows
        .iter()
        .filter_map(|v| v.get("shares_staked_farm_ui").and_then(|x| x.as_f64()))
        .sum();
    let sum_t = sum_l + sum_f;
    let liq_frac = if sum_t > f64::EPSILON {
        sum_l / sum_t
    } else {
        0.0
    };
    let rank1 = rows.first();
    let rank1_pct_liquid_row = rank1.and_then(|r| {
        let total = r.get("shares_ui").and_then(|x| x.as_f64()).unwrap_or(0.0);
        let liq = r.get("shares_liquid_ui").and_then(|x| x.as_f64()).unwrap_or(0.0);
        if total > f64::EPSILON {
            Some(liq / total)
        } else {
            None
        }
    });
    json!({
        "table_sum_liquid_shares_ui": sum_l,
        "table_sum_staked_kfarms_shares_ui": sum_f,
        "table_liquid_shares_frac": liq_frac,
        "rank_1_owner_pubkey": rank1.and_then(|v| v.get("owner_pubkey")).cloned(),
        "rank_1_liquid_frac_of_own_row": rank1_pct_liquid_row,
        "why_portfolios_differ_note": concat!(
            "On-chain SPL ‘owners’ are token-account authorities; one wallet can custody most liquid supply. ",
            "KFarms stake is attributed by UserState per user and usually matches Kamino API / Jupiter share rows. ",
            "Portfolio UIs rank end-user exposure; this table ranks merged chain truth (liquid + farm) per pubkey."
        ),
    })
}

fn sqlite_table_exists(conn: &rusqlite::Connection, name: &str) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
    )?;
    stmt.exists(rusqlite::params![name])
}

#[derive(Debug, Deserialize)]
struct MarketObligationBarsParams {
    /// When omitted or empty, aggregate across all markets (obligations keyed as `market|obligation`).
    #[serde(default)]
    market: Option<String>,
    /// When set, rank obligations by this symbol on the borrow or supply leg (`sort`), optionally scoped by `market`.
    #[serde(default)]
    token: Option<String>,
    #[serde(default = "default_market_bars_limit")]
    limit: usize,
    /// `supply` = largest supply notionals first (default); `borrow` = largest borrow notionals first.
    #[serde(default = "default_ob_sort")]
    sort: String,
}

fn default_ob_sort() -> String {
    "supply".to_string()
}

fn default_market_bars_limit() -> usize {
    25
}

fn clamp_market_bars_limit(n: usize) -> usize {
    match n {
        10 => 10,
        25 => 25,
        50 => 50,
        n if n < 18 => 10,
        n if n < 40 => 25,
        _ => 50,
    }
}

fn wallet_prefix4(s: &str) -> String {
    let t = s.trim();
    t.chars().take(4).collect()
}

fn token_series_key(leg: &str, token: &str) -> String {
    let safe: String = token
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{}_{}", leg, safe)
}

const MAX_SUPPLY_SEGMENTS: usize = 12;
const MAX_BORROW_SEGMENTS: usize = 12;

/// Diverging stacked bar payload (supply positive / borrow negative) for a fixed obligation order —
/// identical shape to `GET /api/charts/market-obligation-bars` → `chart`.
fn obligation_stacked_chart_from_top_ids(
    conn: &rusqlite::Connection,
    top_ids: &[String],
) -> anyhow::Result<serde_json::Value> {
    use std::collections::{BTreeMap, HashMap};

    if top_ids.is_empty() {
        return Ok(json!({
            "supply_series": [],
            "borrow_series": [],
            "rows": [],
        }));
    }

    let legs_sql = "
            WITH top_ob AS (
              SELECT value AS ob_key FROM json_each(?1)
            )
            SELECT
              p.market_name,
              p.obligation,
              MAX(p.user) AS user,
              p.token,
              p.position_type,
              SUM(p.usd_value) AS usd
            FROM positions p
            INNER JOIN top_ob ON (p.market_name || '|' || p.obligation) = top_ob.ob_key
            GROUP BY p.market_name, p.obligation, p.token, p.position_type
        ";
    let ids_json = serde_json::to_string(
        &top_ids
            .iter()
            .map(|s| json!(s))
            .collect::<Vec<_>>(),
    )?;
    let mut legs_stmt = conn.prepare(legs_sql)?;
    let leg_rows = legs_stmt.query_map(rusqlite::params![ids_json], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, f64>(5)?,
        ))
    })?;
    let legs: Vec<(String, String, String, String, String, f64)> =
        leg_rows.collect::<Result<Vec<_>, _>>()?;

    let hf_sql = "
            WITH top_ob AS (
              SELECT value AS ob_key FROM json_each(?1)
            )
            SELECT
              p.market_name || '|' || p.obligation AS ob_key,
              SUM(CASE WHEN p.position_type = 'borrow' THEN p.hf * p.usd_value ELSE 0 END)
                / NULLIF(SUM(CASE WHEN p.position_type = 'borrow' THEN p.usd_value ELSE 0 END), 0) AS hf_w
            FROM positions p
            INNER JOIN top_ob ON (p.market_name || '|' || p.obligation) = top_ob.ob_key
            GROUP BY p.market_name, p.obligation
        ";
    let mut hf_stmt = conn.prepare(hf_sql)?;
    let hf_rows = hf_stmt.query_map(rusqlite::params![ids_json], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<f64>>(1)?))
    })?;
    let hf_by_ob: HashMap<String, Option<f64>> =
        hf_rows.collect::<Result<Vec<_>, _>>()?.into_iter().collect();

    #[derive(Default)]
    struct Ob {
        user: String,
        market_name: String,
        supply: HashMap<String, f64>,
        borrow: HashMap<String, f64>,
    }
    let mut by_ob: HashMap<String, Ob> = HashMap::new();
    for (mkt, obligation, user, token, position_type, usd) in legs {
        let ob_key = format!("{mkt}|{obligation}");
        let e = by_ob.entry(ob_key).or_default();
        if e.user.is_empty() {
            e.user = user;
        }
        if e.market_name.is_empty() {
            e.market_name = mkt;
        }
        match position_type.as_str() {
            "supply" => {
                *e.supply.entry(token).or_insert(0.0) += usd;
            }
            "borrow" => {
                *e.borrow.entry(token).or_insert(0.0) += usd;
            }
            _ => {}
        }
    }

    let mut supply_totals: HashMap<String, f64> = HashMap::new();
    let mut borrow_totals: HashMap<String, f64> = HashMap::new();
    for ob in by_ob.values() {
        for (t, v) in &ob.supply {
            *supply_totals.entry(t.clone()).or_insert(0.0) += *v;
        }
        for (t, v) in &ob.borrow {
            *borrow_totals.entry(t.clone()).or_insert(0.0) += *v;
        }
    }
    let mut supply_rank: Vec<(String, f64)> = supply_totals.into_iter().collect();
    supply_rank.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut borrow_rank: Vec<(String, f64)> = borrow_totals.into_iter().collect();
    borrow_rank.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let supply_keep: std::collections::HashSet<String> = supply_rank
        .iter()
        .take(MAX_SUPPLY_SEGMENTS)
        .map(|(t, _)| t.clone())
        .collect();
    let borrow_keep: std::collections::HashSet<String> = borrow_rank
        .iter()
        .take(MAX_BORROW_SEGMENTS)
        .map(|(t, _)| t.clone())
        .collect();

    fn fold_other(m: &mut HashMap<String, f64>, keep: &std::collections::HashSet<String>) {
        let mut other = 0.0_f64;
        let keys: Vec<String> = m.keys().cloned().collect();
        for k in keys {
            if !keep.contains(&k) {
                other += m.remove(&k).unwrap_or(0.0);
            }
        }
        if other > 0.0 {
            m.insert("Other".to_string(), other);
        }
    }

    let mut chart_rows: Vec<serde_json::Value> = Vec::new();
    for ob_key in top_ids {
        let Some(mut ob) = by_ob.remove(ob_key) else {
            continue;
        };
        fold_other(&mut ob.supply, &supply_keep);
        fold_other(&mut ob.borrow, &borrow_keep);

        let hf = hf_by_ob.get(ob_key).copied().flatten();
        let label = wallet_prefix4(&ob.user);
        let mut row_map: BTreeMap<String, serde_json::Value> = BTreeMap::new();
        row_map.insert("obligation".to_string(), json!(ob_key));
        row_map.insert("market_name".to_string(), json!(ob.market_name));
        row_map.insert("user".to_string(), json!(ob.user));
        row_map.insert("label".to_string(), json!(label));
        row_map.insert(
            "hf".to_string(),
            json!(hf.filter(|h| h.is_finite())),
        );
        for (tok, v) in &ob.supply {
            if *v > 0.0 {
                row_map.insert(token_series_key("s", tok), json!(v));
            }
        }
        for (tok, v) in &ob.borrow {
            if *v > 0.0 {
                row_map.insert(token_series_key("b", tok), json!(-v));
            }
        }
        chart_rows.push(serde_json::Value::Object(row_map.into_iter().collect()));
    }

    let supply_series: Vec<serde_json::Value> = supply_rank
        .iter()
        .take(MAX_SUPPLY_SEGMENTS)
        .map(|(t, _)| {
            json!({
                "key": token_series_key("s", t),
                "token": t,
                "leg": "supply",
            })
        })
        .collect();
    let mut supply_series_json = supply_series;
    if supply_rank.len() > MAX_SUPPLY_SEGMENTS {
        supply_series_json.push(json!({
            "key": token_series_key("s", "Other"),
            "token": "Other",
            "leg": "supply",
        }));
    }

    let borrow_series: Vec<serde_json::Value> = borrow_rank
        .iter()
        .take(MAX_BORROW_SEGMENTS)
        .map(|(t, _)| {
            json!({
                "key": token_series_key("b", t),
                "token": t,
                "leg": "borrow",
            })
        })
        .collect();
    let mut borrow_series_json = borrow_series;
    if borrow_rank.len() > MAX_BORROW_SEGMENTS {
        borrow_series_json.push(json!({
            "key": token_series_key("b", "Other"),
            "token": "Other",
            "leg": "borrow",
        }));
    }

    Ok(json!({
        "supply_series": supply_series_json,
        "borrow_series": borrow_series_json,
        "rows": chart_rows,
    }))
}

async fn market_obligation_bars(
    State(state): State<Arc<AppState>>,
    Query(q): Query<MarketObligationBarsParams>,
) -> Result<Response, ApiError> {
    let market = opt_nonempty(q.market.clone());
    let token = opt_nonempty(q.token.clone());
    let limit = clamp_market_bars_limit(q.limit);
    let sort = q.sort.to_lowercase();
    if sort != "borrow" && sort != "supply" {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "sort must be borrow or supply" })),
        )
            .into_response());
    }
    let path = state.db_path.clone();
    let market_c = market.clone();
    let token_c = token.clone();
    let sort_c = sort.clone();

    let payload = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let conn = db::open_db(path)?;
        let empty = || {
            json!({
                "market": market_c,
                "token": token_c,
                "limit": limit,
                "sort": sort_c,
                "chart": {
                    "supply_series": [],
                    "borrow_series": [],
                    "rows": [],
                },
            })
        };

        let top_ids: Vec<String> = if let Some(ref tok) = token_c {
            let sql_tm_sup = "
                WITH top_ob AS (
                  SELECT market_name || '|' || obligation AS ob_key
                  FROM positions
                  WHERE token = ?1 AND market_name = ?2 AND position_type = 'supply'
                  GROUP BY market_name, obligation
                  ORDER BY SUM(usd_value) DESC
                  LIMIT ?3
                )
                SELECT ob_key FROM top_ob
            ";
            let sql_tm_bor = "
                WITH top_ob AS (
                  SELECT market_name || '|' || obligation AS ob_key
                  FROM positions
                  WHERE token = ?1 AND market_name = ?2 AND position_type = 'borrow'
                  GROUP BY market_name, obligation
                  ORDER BY SUM(usd_value) DESC
                  LIMIT ?3
                )
                SELECT ob_key FROM top_ob
            ";
            let sql_all_sup = "
                WITH top_ob AS (
                  SELECT market_name || '|' || obligation AS ob_key
                  FROM positions
                  WHERE token = ?1 AND position_type = 'supply'
                  GROUP BY market_name, obligation
                  ORDER BY SUM(usd_value) DESC
                  LIMIT ?2
                )
                SELECT ob_key FROM top_ob
            ";
            let sql_all_bor = "
                WITH top_ob AS (
                  SELECT market_name || '|' || obligation AS ob_key
                  FROM positions
                  WHERE token = ?1 AND position_type = 'borrow'
                  GROUP BY market_name, obligation
                  ORDER BY SUM(usd_value) DESC
                  LIMIT ?2
                )
                SELECT ob_key FROM top_ob
            ";
            match (market_c.as_ref(), sort_c.as_str()) {
                (Some(m), "supply") => {
                    let mut s = conn.prepare(sql_tm_sup)?;
                    let v = s
                        .query_map(rusqlite::params![tok, m, limit], |r| r.get(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    v
                }
                (Some(m), _) => {
                    let mut s = conn.prepare(sql_tm_bor)?;
                    let v = s
                        .query_map(rusqlite::params![tok, m, limit], |r| r.get(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    v
                }
                (None, "supply") => {
                    let mut s = conn.prepare(sql_all_sup)?;
                    let v = s
                        .query_map(rusqlite::params![tok, limit], |r| r.get(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    v
                }
                (None, _) => {
                    let mut s = conn.prepare(sql_all_bor)?;
                    let v = s
                        .query_map(rusqlite::params![tok, limit], |r| r.get(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    v
                }
            }
        } else {
            let all_markets = market_c.is_none();
            let top_sql: &str = if all_markets {
                if sort_c == "supply" {
                    "
                WITH top_ob AS (
                  SELECT market_name || '|' || obligation AS ob_key
                  FROM positions
                  WHERE position_type = 'supply'
                  GROUP BY market_name, obligation
                  ORDER BY SUM(usd_value) DESC
                  LIMIT ?1
                )
                SELECT ob_key FROM top_ob
                "
                } else {
                    "
                WITH top_ob AS (
                  SELECT market_name || '|' || obligation AS ob_key
                  FROM positions
                  WHERE position_type = 'borrow'
                  GROUP BY market_name, obligation
                  ORDER BY SUM(usd_value) DESC
                  LIMIT ?1
                )
                SELECT ob_key FROM top_ob
                "
                }
            } else if sort_c == "supply" {
                "
            WITH top_ob AS (
              SELECT market_name || '|' || obligation AS ob_key
              FROM positions
              WHERE market_name = ?1 AND position_type = 'supply'
              GROUP BY market_name, obligation
              ORDER BY SUM(usd_value) DESC
              LIMIT ?2
            )
            SELECT ob_key FROM top_ob
            "
            } else {
                "
            WITH top_ob AS (
              SELECT market_name || '|' || obligation AS ob_key
              FROM positions
              WHERE market_name = ?1 AND position_type = 'borrow'
              GROUP BY market_name, obligation
              ORDER BY SUM(usd_value) DESC
              LIMIT ?2
            )
            SELECT ob_key FROM top_ob
            "
            };
            let mut top_stmt = conn.prepare(top_sql)?;
            if all_markets {
                top_stmt
                    .query_map(rusqlite::params![limit], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                let m = market_c.as_ref().map(String::as_str).unwrap_or("");
                top_stmt
                    .query_map(rusqlite::params![m, limit], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            }
        };
        if top_ids.is_empty() {
            return Ok(empty());
        }

        let chart = obligation_stacked_chart_from_top_ids(&conn, &top_ids)?;
        Ok(json!({
            "market": market_c,
            "token": token_c,
            "limit": limit,
            "sort": sort_c,
            "chart": chart,
        }))
    })
    .await
    .context("join")??;

    Ok(Json(payload).into_response())
}

#[derive(Debug, Deserialize, Default)]
struct VaultsListParams {
    /// When set, only vaults with at least one allocation leg in this KLend `market_name`.
    /// Accept `market` or `market_name` (same value) for proxies/clients that rename the key.
    #[serde(default, alias = "market_name")]
    market: Option<String>,
}

/// KVault rows from the latest `kvaults` ingest; optional `?market=` filter by allocation market.
async fn vaults_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<VaultsListParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = state.db_path.clone();
    let market_filter = opt_nonempty(q.market.clone());
    let market_echo = market_filter.clone();
    let payload = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let conn = db::open_db(path)?;
        if !sqlite_table_exists(&conn, "vaults")? {
            return Ok(json!({
                "vaults": [],
                "stats": {
                    "count": 0,
                    "total_aum_usd": 0.0,
                    "collected_at_unix": null,
                    "top3_aum_share": 0.0,
                    "market_filter": market_echo,
                }
            }));
        }

        let select_cols = "
            SELECT v.vault_address, v.program_id, v.name, v.token_mint, v.aum_usd,
                   v.tokens_available_usd, v.tokens_invested_usd, v.share_price, v.apy,
                   v.number_of_holders, v.collected_at_unix
            FROM vaults v
        ";

        let rows: Vec<serde_json::Value> = if let Some(ref m) = market_filter {
            if !sqlite_table_exists(&conn, "vault_allocations")? {
                Vec::new()
            } else {
                let mut stmt = conn.prepare(&format!(
                    "{select_cols}
            WHERE EXISTS (
              SELECT 1 FROM vault_allocations a
              WHERE a.vault_address = v.vault_address AND a.market_name = ?1
            )
            ORDER BY v.aum_usd DESC
            "
                ))?;
                let mapped = stmt.query_map(rusqlite::params![m], |r| {
                    Ok(json!({
                        "vault_address": r.get::<_, String>(0)?,
                        "program_id": r.get::<_, String>(1)?,
                        "name": r.get::<_, String>(2)?,
                        "token_mint": r.get::<_, String>(3)?,
                        "aum_usd": r.get::<_, f64>(4)?,
                        "tokens_available_usd": r.get::<_, f64>(5)?,
                        "tokens_invested_usd": r.get::<_, f64>(6)?,
                        "share_price": r.get::<_, f64>(7)?,
                        "apy": r.get::<_, Option<f64>>(8)?,
                        "number_of_holders": r.get::<_, i64>(9)?,
                        "collected_at_unix": r.get::<_, i64>(10)?,
                    }))
                })?;
                mapped.collect::<Result<Vec<_>, _>>()?
            }
        } else {
            let mut stmt = conn.prepare(&format!(
                "{select_cols}
            ORDER BY v.aum_usd DESC
            "
            ))?;
            let mapped = stmt.query_map([], |r| {
                Ok(json!({
                    "vault_address": r.get::<_, String>(0)?,
                    "program_id": r.get::<_, String>(1)?,
                    "name": r.get::<_, String>(2)?,
                    "token_mint": r.get::<_, String>(3)?,
                    "aum_usd": r.get::<_, f64>(4)?,
                    "tokens_available_usd": r.get::<_, f64>(5)?,
                    "tokens_invested_usd": r.get::<_, f64>(6)?,
                    "share_price": r.get::<_, f64>(7)?,
                    "apy": r.get::<_, Option<f64>>(8)?,
                    "number_of_holders": r.get::<_, i64>(9)?,
                    "collected_at_unix": r.get::<_, i64>(10)?,
                }))
            })?;
            mapped.collect::<Result<Vec<_>, _>>()?
        };

        let (count, total_aum, collected): (i64, f64, Option<i64>) = if let Some(ref m) =
            market_filter
        {
            if !sqlite_table_exists(&conn, "vault_allocations")? {
                (0, 0.0, None)
            } else {
                conn.query_row(
                    "
                    SELECT COUNT(*), COALESCE(SUM(v.aum_usd), 0), MAX(v.collected_at_unix)
                    FROM vaults v
                    WHERE EXISTS (
                      SELECT 1 FROM vault_allocations a
                      WHERE a.vault_address = v.vault_address AND a.market_name = ?1
                    )
                    ",
                    rusqlite::params![m],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?
            }
        } else {
            conn.query_row(
                "
                SELECT COUNT(*), COALESCE(SUM(aum_usd), 0), MAX(collected_at_unix)
                FROM vaults
                ",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?
        };

        let mut aums: Vec<f64> = rows
            .iter()
            .filter_map(|v| v.get("aum_usd").and_then(|x| x.as_f64()))
            .collect();
        aums.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        let top3: f64 = aums.iter().take(3).copied().sum();
        let top3_aum_share = if total_aum > 0.0 {
            (top3 / total_aum).min(1.0)
        } else {
            0.0
        };

        Ok(json!({
            "vaults": rows,
            "stats": {
                "count": count,
                "total_aum_usd": total_aum,
                "collected_at_unix": collected,
                "top3_aum_share": top3_aum_share,
                "market_filter": market_echo,
            }
        }))
    })
    .await
    .context("join")??;

    Ok(Json(payload))
}

/// Top share holders for one vault (`vault_depositors` from latest `kvaults` ingest — SPL + optional KFarms).
async fn vault_depositors(
    State(state): State<Arc<AppState>>,
    Path(address): Path<String>,
) -> Result<Response, ApiError> {
    let path = state.db_path.clone();
    let address_c = address.clone();
    let inner = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let conn = db::open_db(path)?;
        if !sqlite_table_exists(&conn, "vaults")? {
            anyhow::bail!("vault not found");
        }
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM vaults WHERE vault_address = ?1 LIMIT 1",
                rusqlite::params![&address_c],
                |_| Ok(true),
            )
            .optional()?
            .is_some();
        if !exists {
            anyhow::bail!("vault not found");
        }
        let (total_aum, kamino_holders, depositors_pipeline): (f64, i64, String) = conn.query_row(
            "SELECT aum_usd, COALESCE(number_of_holders, 0), COALESCE(depositors_pipeline, '') FROM vaults WHERE vault_address = ?1",
            rusqlite::params![&address_c],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;

        let pipeline_caption = depositors_pipeline_human(&depositors_pipeline);

        if !sqlite_table_exists(&conn, "vault_depositors")? {
            let source_note = if depositors_pipeline.trim().is_empty() {
                "Run `cargo run -p kvaults` to create `vault_depositors` plus pipeline metadata; no depositor table yet."
                    .to_string()
            } else {
                format!(
                    "{} Depositor rows are missing — re-run `cargo run -p kvaults`.",
                    pipeline_caption
                )
            };
            return Ok(json!({
                "vault_address": address_c,
                "total_aum_usd": total_aum,
                "depositors": [],
                "source_note": source_note,
                "holder_context": {
                    "depositors_pipeline": depositors_pipeline,
                    "pipeline_caption": pipeline_caption,
                    "enumerated_wallets": 0_i64,
                    "kamino_number_of_holders": kamino_holders,
                    "custody_concentration_hint": false,
                    "distribution_analysis": serde_json::Value::Null,
                },
            }));
        }
        let mut stmt = conn.prepare(
            "
            SELECT rank, owner_pubkey, shares_ui, position_usd,
                   COALESCE(shares_liquid_ui, 0), COALESCE(shares_staked_farm_ui, 0)
            FROM vault_depositors
            WHERE vault_address = ?1
            ORDER BY rank ASC
            ",
        )?;
        let rows: Vec<serde_json::Value> = stmt
            .query_map(rusqlite::params![&address_c], |r| {
                Ok(json!({
                    "rank": r.get::<_, i64>(0)?,
                    "owner_pubkey": r.get::<_, String>(1)?,
                    "shares_ui": r.get::<_, f64>(2)?,
                    "position_usd": r.get::<_, f64>(3)?,
                    "shares_liquid_ui": r.get::<_, f64>(4)?,
                    "shares_staked_farm_ui": r.get::<_, f64>(5)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let spl_distinct = rows.len() as i64;
        let custody_concentration_hint =
            kamino_holders >= 100 && spl_distinct * 15 < kamino_holders;

        let distribution_analysis = depositor_distribution_analysis(&rows);

        let source_note = depositor_panel_source_note(
            &depositors_pipeline,
            &pipeline_caption,
            spl_distinct,
            kamino_holders,
            custody_concentration_hint,
        );

        Ok(json!({
            "vault_address": address_c,
            "total_aum_usd": total_aum,
            "depositors": rows,
            "source_note": source_note,
            "holder_context": {
                "depositors_pipeline": depositors_pipeline,
                "pipeline_caption": pipeline_caption,
                "enumerated_wallets": spl_distinct,
                "kamino_number_of_holders": kamino_holders,
                "custody_concentration_hint": custody_concentration_hint,
                "distribution_analysis": distribution_analysis,
            },
        }))
    })
    .await
    .context("join")?;

    match inner {
        Ok(v) => Ok(Json(v).into_response()),
        Err(e) => {
            if e.to_string().contains("vault not found") {
                Ok((
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "vault not found" })),
                )
                    .into_response())
            } else {
                Err(ApiError(e))
            }
        }
    }
}

/// Allocation legs for one vault (from `vault_allocations`).
async fn vault_allocation_detail(
    State(state): State<Arc<AppState>>,
    Path(address): Path<String>,
) -> Result<Response, ApiError> {
    let path = state.db_path.clone();
    let address_c = address.clone();
    let inner = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let conn = db::open_db(path)?;
        if !sqlite_table_exists(&conn, "vault_allocations")? {
            return Ok(json!({ "vault_address": address_c, "allocations": [] }));
        }
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM vaults WHERE vault_address = ?1 LIMIT 1",
                rusqlite::params![&address_c],
                |_| Ok(true),
            )
            .optional()?
            .is_some();
        if !exists {
            anyhow::bail!("vault not found");
        }

        let mut stmt = conn.prepare(
            "
            SELECT strategy_index, reserve_pubkey, market_name, market_pubkey,
                   reserve_liquidity_token, target_allocation_weight,
                   token_target_allocation, ctoken_allocation, collected_at_unix
            FROM vault_allocations
            WHERE vault_address = ?1
            ORDER BY strategy_index ASC
            ",
        )?;
        let rows: Vec<serde_json::Value> = stmt
            .query_map(rusqlite::params![&address_c], |r| {
                Ok(json!({
                    "strategy_index": r.get::<_, i64>(0)?,
                    "reserve_pubkey": r.get::<_, String>(1)?,
                    "market_name": r.get::<_, String>(2)?,
                    "market_pubkey": r.get::<_, String>(3)?,
                    "reserve_liquidity_token": r.get::<_, String>(4)?,
                    "target_allocation_weight": r.get::<_, Option<i64>>(5)?,
                    "token_target_allocation": r.get::<_, f64>(6)?,
                    "ctoken_allocation": r.get::<_, String>(7)?,
                    "collected_at_unix": r.get::<_, i64>(8)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(json!({
            "vault_address": address_c,
            "allocations": rows,
        }))
    })
    .await
    .context("join")?;

    match inner {
        Ok(v) => Ok(Json(v).into_response()),
        Err(e) => {
            if e.to_string().contains("vault not found") {
                Ok((
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "vault not found" })),
                )
                    .into_response())
            } else {
                Err(ApiError(e))
            }
        }
    }
}

#[derive(Clone)]
struct VaultAllocLeg {
    market_name: String,
    token_target_allocation: f64,
    target_allocation_weight: Option<i64>,
}

fn leg_usd_weight_vault(tt: f64, tw: Option<i64>) -> f64 {
    if tt.is_finite() && tt > 0.0 {
        return tt;
    }
    if let Some(w) = tw {
        let wf = w as f64;
        if wf.is_finite() && wf > 0.0 {
            return wf;
        }
    }
    0.0
}

fn market_key_trim(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        "unknown".to_string()
    } else {
        t.to_string()
    }
}

/// Same AUM attribution as `VaultsDashboard.tsx` (`vaultMarketAumRows`).
fn vault_attrib_by_market(aum_usd: f64, legs: &[VaultAllocLeg]) -> HashMap<String, f64> {
    let mut out: HashMap<String, f64> = HashMap::new();
    if !aum_usd.is_finite() || aum_usd <= 0.0 || legs.is_empty() {
        return out;
    }
    let weights: Vec<f64> = legs
        .iter()
        .map(|l| leg_usd_weight_vault(l.token_target_allocation, l.target_allocation_weight))
        .collect();
    let sum_w: f64 = weights.iter().sum();
    if sum_w.is_finite() && sum_w > 0.0 {
        for (i, leg) in legs.iter().enumerate() {
            let frac = weights[i] / sum_w;
            let assign = aum_usd * frac;
            let m = market_key_trim(&leg.market_name);
            *out.entry(m).or_insert(0.0) += assign;
        }
        return out;
    }
    // Equal per leg → merge duplicate markets like the TS fallback.
    let per_leg = aum_usd / legs.len() as f64;
    for leg in legs {
        let m = market_key_trim(&leg.market_name);
        *out.entry(m).or_insert(0.0) += per_leg;
    }
    out
}

#[derive(Debug, Deserialize)]
struct VaultTopDebtParams {
    #[serde(default)]
    limit: Option<u32>,
}

/// Top obligations by aggregate borrow USD of vault liquidity/debt token in KLend markets the vault allocates
/// to; response `chart` matches `GET /api/charts/market-obligation-bars` → `chart` (collateral/supply stacks
/// up, debts down — same rollup + legend rules).
async fn vault_top_debt_positions(
    State(state): State<Arc<AppState>>,
    Path(address): Path<String>,
    Query(params): Query<VaultTopDebtParams>,
) -> Result<Response, ApiError> {
    let path = state.db_path.clone();
    let address_c = address.clone();
    let limit_u = params.limit.unwrap_or(5).clamp(1, 50);
    let limit_i64 = limit_u as i64;

    let inner = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let conn = db::open_db(path)?;
        if !sqlite_table_exists(&conn, "vaults")? {
            anyhow::bail!("vault not found");
        }
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM vaults WHERE vault_address = ?1 LIMIT 1",
                rusqlite::params![&address_c],
                |_| Ok(true),
            )
            .optional()?
            .is_some();
        if !exists {
            anyhow::bail!("vault not found");
        }

        let token_mint: String = conn.query_row(
            "SELECT token_mint FROM vaults WHERE vault_address = ?1",
            rusqlite::params![&address_c],
            |r| r.get(0),
        )?;

        let alloc_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM vault_allocations WHERE vault_address = ?1",
            rusqlite::params![&address_c],
            |r| r.get(0),
        )?;

        let mut debt_symbol: Option<String> = conn
            .query_row(
                "SELECT token FROM reserve_pool WHERE token_address = ?1 LIMIT 1",
                rusqlite::params![token_mint.trim()],
                |r| r.get(0),
            )
            .optional()?;
        if debt_symbol.is_none() && alloc_count > 0 {
            debt_symbol = conn
                .query_row(
                    "SELECT reserve_liquidity_token FROM vault_allocations WHERE vault_address = ?1 LIMIT 1",
                    rusqlite::params![&address_c],
                    |r| r.get(0),
                )
                .optional()?;
        }

        let ds = match debt_symbol {
            Some(s) if !s.trim().is_empty() => s,
            _ => {
                return Ok(json!({
                    "vault_address": address_c,
                    "vault_token_mint": token_mint,
                    "debt_token_symbol": serde_json::Value::Null,
                    "limit": limit_u,
                    "chart": json!({"supply_series": [], "borrow_series": [], "rows": []}),
                    "scope_note": "Could not resolve debt token symbol (no reserve_pool row for mint and no vault_allocations).",
                }));
            }
        };

        if !sqlite_table_exists(&conn, "positions")? {
            return Ok(json!({
                "vault_address": address_c,
                "vault_token_mint": token_mint,
                "debt_token_symbol": ds,
                "limit": limit_u,
                "chart": json!({"supply_series": [], "borrow_series": [], "rows": []}),
                "scope_note": "positions table missing — run positions ingest.",
            }));
        }

        let mut stmt = conn.prepare(
            "
            SELECT p.market_name || '|' || p.obligation AS ob_key
            FROM positions p
            WHERE p.position_type = 'borrow'
              AND TRIM(p.token) = TRIM(?1)
              AND EXISTS (
                SELECT 1 FROM vault_allocations va
                WHERE va.vault_address = ?2
                  AND TRIM(va.market_name) = TRIM(p.market_name)
              )
            GROUP BY p.market_name, p.obligation
            ORDER BY SUM(ABS(p.usd_value)) DESC
            LIMIT ?3
            ",
        )?;
        let top_ids: Vec<String> = stmt
            .query_map(rusqlite::params![ds.trim(), &address_c, limit_i64], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let chart = obligation_stacked_chart_from_top_ids(&conn, &top_ids)?;

        let scope_note = format!(
            "Obligations ranked by total borrowed `{ds}` USD in KLend venues this vault allocates to (`vault_allocations`); each column uses the same collateral/debt stacking as Markets → Top obligations (weighted HF on borrow notionals)."
        );

        Ok(json!({
            "vault_address": address_c,
            "vault_token_mint": token_mint,
            "debt_token_symbol": ds,
            "limit": limit_u,
            "chart": chart,
            "scope_note": scope_note,
        }))
    })
    .await
    .context("join")?;

    match inner {
        Ok(v) => Ok(Json(v).into_response()),
        Err(e) => {
            if e.to_string().contains("vault not found") {
                Ok((
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "vault not found" })),
                )
                    .into_response())
            } else {
                Err(ApiError(e))
            }
        }
    }
}

async fn vault_collateral_donut(
    State(state): State<Arc<AppState>>,
    Path(address): Path<String>,
) -> Result<Response, ApiError> {
    let path = state.db_path.clone();
    let address_c = address.clone();
    let inner = tokio::task::spawn_blocking(move || -> anyhow::Result<serde_json::Value> {
        let conn = db::open_db(path)?;
        if !sqlite_table_exists(&conn, "vaults")? {
            anyhow::bail!("vault not found");
        }
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM vaults WHERE vault_address = ?1 LIMIT 1",
                rusqlite::params![&address_c],
                |_| Ok(true),
            )
            .optional()?
            .is_some();
        if !exists {
            anyhow::bail!("vault not found");
        }

        let (aum_usd, token_mint): (f64, String) = conn.query_row(
            "SELECT aum_usd, token_mint FROM vaults WHERE vault_address = ?1",
            rusqlite::params![&address_c],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;

        let mut stmt = conn.prepare(
            "
            SELECT market_name, token_target_allocation, COALESCE(target_allocation_weight, -1)
            FROM vault_allocations
            WHERE vault_address = ?1
            ORDER BY strategy_index ASC
            ",
        )?;
        let legs_vec: Vec<VaultAllocLeg> = stmt
            .query_map(rusqlite::params![&address_c], |r| {
                let tw_raw: i64 = r.get(2)?;
                Ok(VaultAllocLeg {
                    market_name: r.get(0)?,
                    token_target_allocation: r.get::<_, f64>(1)?,
                    target_allocation_weight: if tw_raw < 0 {
                        None
                    } else {
                        Some(tw_raw)
                    },
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut debt_symbol: Option<String> = conn
            .query_row(
                "SELECT token FROM reserve_pool WHERE token_address = ?1 LIMIT 1",
                rusqlite::params![token_mint.trim()],
                |r| r.get(0),
            )
            .optional()?;
        if debt_symbol.is_none() && !legs_vec.is_empty() {
            debt_symbol =
                conn.query_row(
                    "SELECT reserve_liquidity_token FROM vault_allocations WHERE vault_address = ?1 LIMIT 1",
                    rusqlite::params![&address_c],
                    |r| r.get(0),
                )
                .optional()?;
        }
        let ds = match debt_symbol {
            Some(s) if !s.trim().is_empty() => s,
            _ => {
                return Ok(json!({
                    "vault_address": address_c,
                    "vault_token_mint": token_mint,
                    "debt_token_symbol": serde_json::Value::Null,
                    "total_usd": 0.0,
                    "slices": [],
                    "proration_note": "Could not resolve debt token symbol (no reserve_pool row for mint and no vault_allocations)."
                }));
            }
        };

        let attr = vault_attrib_by_market(aum_usd, &legs_vec);

        let mut aggregated: HashMap<String, f64> = HashMap::new();

        if sqlite_table_exists(&conn, "positions")? {
            let mut coll_stmt = conn.prepare(
                "
                SELECT p1.market_name, p2.token AS collateral, SUM(p2.usd_value) AS u
                FROM positions p1
                INNER JOIN positions p2 ON p1.obligation = p2.obligation
                    AND p1.market_name = p2.market_name
                WHERE p1.position_type = 'borrow'
                  AND p1.token = ?1
                  AND p2.position_type = 'supply'
                GROUP BY p1.market_name, p2.token
                ",
            )?;
            let rows = coll_stmt.query_map(rusqlite::params![ds.trim()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?))
            })?;

            for row in rows {
                let (mkt_raw, collateral, gross) = row?;
                let mk = market_key_trim(&mkt_raw);
                let attrib_m = attr.get(&mk).copied().unwrap_or(0.0);

                let pool_supply: f64 = conn
                    .query_row(
                        "SELECT COALESCE(pool_supply_usd, 0)
                         FROM reserve_pool
                         WHERE market_name = ?1 AND token_address = ?2
                         LIMIT 1",
                        rusqlite::params![mkt_raw.trim(), token_mint.trim()],
                        |r| r.get(0),
                    )
                    .unwrap_or(0.0);

                let p_m = if pool_supply > 1e-9 {
                    (attrib_m / pool_supply).min(1.0)
                } else if attrib_m > 0.0 {
                    1.0
                } else {
                    0.0
                };

                let scaled = gross * p_m;
                if scaled.is_finite() && scaled.abs() > 1e-18 {
                    *aggregated.entry(collateral).or_insert(0.0) += scaled;
                }
            }
        }

        let mut slice_vec: Vec<serde_json::Value> = aggregated
            .into_iter()
            .filter(|(_, u)| u.is_finite() && *u != 0.0)
            .map(|(name, usd)| json!({ "name": name, "usd": usd }))
            .collect();
        slice_vec.sort_by(|a, b| {
            let ua = a.get("usd").and_then(|x| x.as_f64()).unwrap_or(0.0);
            let ub = b.get("usd").and_then(|x| x.as_f64()).unwrap_or(0.0);
            ub.partial_cmp(&ua).unwrap_or(std::cmp::Ordering::Equal)
        });

        let total: f64 = slice_vec
            .iter()
            .filter_map(|v| v.get("usd").and_then(|x| x.as_f64()))
            .sum();

        let note = format!(
            "Supply collateral on obligations borrowing `{ds}`, × min(1, vault AUM share in market / `reserve_pool.pool_supply_usd` for that mint’s reserve). Same AUM weights as the markets table."
        );

        Ok(json!({
            "vault_address": address_c,
            "vault_token_mint": token_mint,
            "debt_token_symbol": ds,
            "total_usd": total,
            "slices": slice_vec,
            "proration_note": note,
        }))
    })
    .await
    .context("join")?;

    match inner {
        Ok(v) => Ok(Json(v).into_response()),
        Err(e) => {
            if e.to_string().contains("vault not found") {
                Ok((
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "vault not found" })),
                )
                    .into_response())
            } else {
                Err(ApiError(e))
            }
        }
    }
}

struct ApiError(anyhow::Error);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": self.0.to_string()})),
        )
            .into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(err: E) -> Self {
        ApiError(err.into())
    }
}
