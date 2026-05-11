# klend-risk

Rust workspace for Kamino **lending positions**, **reserve pools**, and **vault** snapshots, plus a Vite + React dashboard that talks to a local Axum API backed by SQLite (`crates/web` + `frontend/`).

## Helius RPC API key

On-chain ingest talks to **Solana mainnet** through **Helius** (JSON-RPC and, for vault share holders, DAS-style methods). You need a valid **Helius API key** or those steps will not return the data the dashboards expect.

1. Create a key in the [Helius dashboard](https://www.helius.dev/).
2. Put it in the RPC URL in **both** places (they must stay in sync):
   - `crates/positions/src/main.rs` — constant `HELIUS_JSON_RPC_URL` (replace `YOUR_API_KEY` in the query string).
   - `crates/kvaults/src/solana_depositors.rs` — same `HELIUS_JSON_RPC_URL` literal.

`positions` uses this endpoint for reserve accounts, mint metadata, and KLend **`getProgramAccounts`**. `kvaults` uses the same URL for share-holder and related RPC reads (see module docs in `crates/kvaults/` for optional tuning such as `HELIUS_GET_TOKEN_ACCOUNTS_LIMIT`).

**Kamino HTTP:** vault list and metadata come from Kamino’s public API (`https://api.kamino.finance` by default). That does not use your Helius key; Helius is still required for the Solana portions above.

## Scripts used by the dashboards

Everything reads from the same SQLite file (`data/klend.sqlite` by default). Refresh order:

| Step | Command | What it fills | UI |
|------|---------|----------------|-----|
| 1 | `cargo run -p positions` | `positions`, `reserve_pool`, and related lending snapshot rows; writes `data/kamino_market.csv` | **Markets** and **Tokens** (`/markets`, `/tokens` — `RiskDashboard`) |
| 2 | `cargo run -p kvaults` | `vaults`, `vault_allocations`, `vault_depositors` (replaces vault tables each run) | **Vaults** (`/vaults` — `VaultsDashboard`) |
| 3 | `npm run dev` (repo root) | Starts `crates/web` (Axum) + Vite; API serves `/api/*` to the React app | All pages |

Run steps **1** and **2** from the **repository root** whenever you want up-to-date numbers. `kvaults` resolves reserve → KLend market context best when **`positions`** has already populated `reserve_pool` (see comments in `crates/kvaults/src/main.rs`).

Typical session:

```bash
# after configuring Helius in the two Rust files
cargo run -p positions
cargo run -p kvaults

npm install --prefix frontend   # once per clone
npm run dev
```

Then open the Vite URL in the browser (see below). Only **`npm run dev`** needs to stay running while you use the site; ingest commands exit when finished.

## Run the website locally

You need **Node.js 18+**, **npm**, and a **Rust** toolchain (`cargo`). The dev script starts the Rust API on a free port, waits until `/health` responds, then starts Vite with the matching API port in the proxy config.

### 1. SQLite database

The API looks for `data/klend.sqlite` (or set `RISK_DB_PATH` to an absolute or repo-relative path). If the file is missing, the first successful `cargo run -p positions` (or any tool that uses `db::open_db` on that path) creates it and the schema. For meaningful charts, run the ingest steps in [Scripts used by the dashboards](#scripts-used-by-the-dashboards).

### 2. Install frontend dependencies

From the **repository root**:

```bash
npm install --prefix frontend
```

### 3. Start the API and the dev server

Still from the repo root:

```bash
npm run dev
```

This runs `cargo run -p web` and then `npm run dev` inside `frontend/`, with `VITE_API_PORT` / `VITE_API_HOST` set so Vite proxies `/api` and `/health` to the Rust server.

### 4. Open the app

In the terminal you should see the API bind address (for example `RISK_WEB_ADDR=127.0.0.1:<port>`) and that Vite is proxying to it. By default Vite serves the UI at **[http://127.0.0.1:5173](http://127.0.0.1:5173)** (or the next free port if 5173 is taken). Open that URL in your browser.

Stop everything with **Ctrl+C** in the same terminal.

### Optional environment

| Variable | Purpose |
|----------|---------|
| `RISK_DB_PATH` | Path to the SQLite file if it is not `data/klend.sqlite` |
| `RISK_WEB_BIND` | Host used when picking a free port in `scripts/dev.mjs` (default `127.0.0.1`) |
| `RISK_WEB_ADDR` | Used by `cargo run -p web` directly if you run the API without the root dev script (default `127.0.0.1:3030`) |

## Layout

- `data/klend.sqlite`: local SQLite (WAL); not committed (`data/*.sqlite` in `.gitignore`)
- `crates/db`: shared schema + `open_db`
- `crates/positions`: ingests obligations / `reserve_pool` / `positions`
- `crates/kvaults`: ingests `vaults`, `vault_allocations`, `vault_depositors`
- `crates/web`: Axum JSON API consumed by `frontend/`
