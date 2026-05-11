use std::{collections::HashSet, path::Path};

use rusqlite::Connection;

pub const DEFAULT_DB_PATH: &str = "data/klend.sqlite";

pub fn open_db(path: impl AsRef<Path>) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    init_schema(&conn)?;
    Ok(conn)
}

fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS positions (
            market_name TEXT NOT NULL,
            market TEXT NOT NULL,
            user TEXT NOT NULL,
            obligation TEXT NOT NULL,
            last_updated_slot INTEGER NOT NULL,
            last_update_stale INTEGER NOT NULL,
            token TEXT NOT NULL,
            token_address TEXT NOT NULL DEFAULT '',
            price REAL NOT NULL DEFAULT 0,
            decimals INTEGER NOT NULL DEFAULT 0,
            position_type TEXT NOT NULL,
            amount REAL NOT NULL,
            usd_value REAL NOT NULL,
            hf REAL NOT NULL,
            ltv REAL NOT NULL,
            lltv REAL NOT NULL
        );

        CREATE TABLE IF NOT EXISTS reserve_pool (
            market_name TEXT NOT NULL,
            market TEXT NOT NULL,
            reserve TEXT NOT NULL,
            token TEXT NOT NULL,
            token_address TEXT NOT NULL,
            decimals INTEGER NOT NULL,
            price REAL NOT NULL,
            available_usd REAL NOT NULL,
            borrowed_usd REAL NOT NULL,
            pool_supply_usd REAL NOT NULL,
            PRIMARY KEY (market, reserve)
        );

        CREATE INDEX IF NOT EXISTS ix_reserve_pool_token
        ON reserve_pool (token);

        CREATE TABLE IF NOT EXISTS vaults (
            vault_address TEXT NOT NULL PRIMARY KEY,
            program_id TEXT NOT NULL,
            name TEXT NOT NULL,
            token_mint TEXT NOT NULL,
            aum_usd REAL NOT NULL,
            tokens_available_usd REAL NOT NULL,
            tokens_invested_usd REAL NOT NULL,
            share_price REAL NOT NULL DEFAULT 0,
            apy REAL,
            number_of_holders INTEGER NOT NULL DEFAULT 0,
            collected_at_unix INTEGER NOT NULL,
            depositors_pipeline TEXT NOT NULL DEFAULT ''
        );

        CREATE INDEX IF NOT EXISTS ix_vaults_collected
        ON vaults (collected_at_unix DESC);

        CREATE TABLE IF NOT EXISTS vault_allocations (
            vault_address TEXT NOT NULL,
            strategy_index INTEGER NOT NULL,
            reserve_pubkey TEXT NOT NULL,
            market_name TEXT NOT NULL,
            market_pubkey TEXT NOT NULL,
            reserve_liquidity_token TEXT NOT NULL DEFAULT '',
            target_allocation_weight INTEGER,
            token_target_allocation REAL,
            ctoken_allocation TEXT,
            collected_at_unix INTEGER NOT NULL,
            PRIMARY KEY (vault_address, strategy_index)
        );

        CREATE INDEX IF NOT EXISTS ix_vault_alloc_reserve
        ON vault_allocations (reserve_pubkey);

        CREATE INDEX IF NOT EXISTS ix_vault_alloc_market
        ON vault_allocations (market_name);

        CREATE TABLE IF NOT EXISTS vault_depositors (
            vault_address TEXT NOT NULL,
            rank INTEGER NOT NULL,
            owner_pubkey TEXT NOT NULL,
            shares_ui REAL NOT NULL,
            position_usd REAL NOT NULL,
            shares_liquid_ui REAL NOT NULL DEFAULT 0,
            shares_staked_farm_ui REAL NOT NULL DEFAULT 0,
            collected_at_unix INTEGER NOT NULL,
            PRIMARY KEY (vault_address, rank)
        );

        CREATE INDEX IF NOT EXISTS ix_vault_depositors_vault
        ON vault_depositors (vault_address);
        ",
    )?;
    ensure_positions_migrations(conn)?;
    ensure_vault_schema_migrations(conn)?;
    Ok(())
}

fn ensure_vault_schema_migrations(conn: &Connection) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(vaults)")?;
    let mut rows = stmt.query([])?;
    let mut cols = HashSet::new();
    while let Some(row) = rows.next()? {
        cols.insert(row.get::<_, String>(1)?);
    }
    if !cols.contains("depositors_pipeline") {
        conn.execute(
            "ALTER TABLE vaults ADD COLUMN depositors_pipeline TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }

    let mut stmt_dep = conn.prepare("PRAGMA table_info(vault_depositors)")?;
    let mut dep_cols = stmt_dep.query([])?;
    let mut vdep = HashSet::new();
    while let Some(row) = dep_cols.next()? {
        vdep.insert(row.get::<_, String>(1)?);
    }
    if !vdep.contains("shares_liquid_ui") {
        conn.execute(
            "ALTER TABLE vault_depositors ADD COLUMN shares_liquid_ui REAL NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !vdep.contains("shares_staked_farm_ui") {
        conn.execute(
            "ALTER TABLE vault_depositors ADD COLUMN shares_staked_farm_ui REAL NOT NULL DEFAULT 0",
            [],
        )?;
    }
    Ok(())
}

fn ensure_positions_migrations(conn: &Connection) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(positions)")?;
    let mut rows = stmt.query([])?;
    let mut cols = HashSet::new();
    while let Some(row) = rows.next()? {
        cols.insert(row.get::<_, String>(1)?);
    }
    if !cols.contains("token_address") {
        conn.execute(
            "ALTER TABLE positions ADD COLUMN token_address TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    if !cols.contains("price") {
        conn.execute(
            "ALTER TABLE positions ADD COLUMN price REAL NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !cols.contains("decimals") {
        conn.execute(
            "ALTER TABLE positions ADD COLUMN decimals INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    Ok(())
}
