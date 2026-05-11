export type MarketRow = {
  name: string;
  borrow_usd: number;
  supply_usd: number;
  obligations: number;
};

export type Overview = {
  borrow_usd: number;
  supply_usd: number;
  utilization: number | null;
  obligations: number;
  obligations_with_borrow: number;
  markets: number;
  distinct_wallets: number;
  market_filter: string | null;
  token_filter: string | null;
};

export type PopularTokenRow = {
  token: string;
  volume_usd: number;
};

export type DonutSlice = { name: string; usd: number };

export type ExposureDonutResponse = {
  group_by: "venue" | "token";
  leg: string;
  market: string | null;
  token_filter: string | null;
  total_usd: number;
  slices: DonutSlice[];
};

export type HfBucketRow = {
  label: string;
  debt_usd: number;
};

export type HfBucketsResponse = {
  buckets: HfBucketRow[];
  obligations_with_borrow: number;
  total_borrow_usd_in_scope: number;
  market: string | null;
  token_filter: string | null;
};

export type TvlTile = {
  name: string;
  supply_usd: number;
  borrow_usd: number;
};

export type TokenTvlResponse = {
  group_by: "token" | "venue";
  tiles: TvlTile[];
  limit: number;
  market: string | null;
  token_filter: string | null;
};

export async function fetchHealth(): Promise<{
  ok: boolean;
  positions_rows: number;
}> {
  const r = await fetch("/health");
  if (!r.ok) throw new Error(`/health ${r.status}`);
  return r.json();
}

function scopeQuery(market: string | null, token: string | null): string {
  const p = new URLSearchParams();
  if (market) p.set("market", market);
  if (token) p.set("token", token);
  const s = p.toString();
  return s ? `?${s}` : "";
}

function num(x: unknown, fallback = 0): number {
  if (typeof x === "string") {
    const s = x.replace(/,/g, "").trim();
    if (s === "") return fallback;
    const n = Number(s);
    return Number.isFinite(n) ? n : fallback;
  }
  const n = Number(x);
  return Number.isFinite(n) ? n : fallback;
}

function normalizeOverview(raw: Record<string, unknown>): Overview {
  return {
    borrow_usd: num(raw.borrow_usd),
    supply_usd: num(raw.supply_usd),
    utilization:
      raw.utilization === null || raw.utilization === undefined
        ? null
        : (() => {
            const u = num(raw.utilization);
            return Number.isFinite(u) ? u : null;
          })(),
    obligations: Math.trunc(num(raw.obligations)),
    obligations_with_borrow: Math.trunc(num(raw.obligations_with_borrow)),
    markets: Math.trunc(num(raw.markets)),
    distinct_wallets: Math.trunc(num(raw.distinct_wallets)),
    market_filter:
      typeof raw.market_filter === "string" ? raw.market_filter : null,
    token_filter:
      typeof raw.token_filter === "string" ? raw.token_filter : null,
  };
}

export async function fetchOverview(
  market: string | null,
  token: string | null,
): Promise<Overview> {
  const r = await fetch(`/api/overview${scopeQuery(market, token)}`);
  if (!r.ok) throw new Error(`/api/overview ${r.status}`);
  const raw = (await r.json()) as Record<string, unknown>;
  return normalizeOverview(raw);
}

export async function fetchMarkets(): Promise<MarketRow[]> {
  const r = await fetch("/api/markets");
  if (!r.ok) throw new Error(`/api/markets ${r.status}`);
  return r.json();
}

export async function fetchPopularTokens(
  market: string | null,
  limit = 64,
): Promise<PopularTokenRow[]> {
  const p = new URLSearchParams({ limit: String(limit) });
  if (market) p.set("market", market);
  const r = await fetch(`/api/tokens/popular?${p}`);
  if (!r.ok) throw new Error(`/api/tokens/popular ${r.status}`);
  const raw = await r.json();
  if (!Array.isArray(raw)) return [];
  return raw.map((row) => {
    const z = row as Record<string, unknown>;
    return {
      token: typeof z.token === "string" ? z.token : String(z.token ?? ""),
      volume_usd: num(z.volume_usd),
    };
  });
}

export async function fetchExposureDonut(params: {
  leg: "borrow" | "supply" | "all";
  market: string | null;
  token: string | null;
}): Promise<ExposureDonutResponse> {
  const sp = new URLSearchParams({ leg: params.leg });
  if (params.market) sp.set("market", params.market);
  if (params.token) sp.set("token", params.token);
  const r = await fetch(`/api/charts/exposure-donut?${sp}`);
  if (!r.ok) throw new Error(`/api/charts/exposure-donut ${r.status}`);
  const raw = (await r.json()) as Record<string, unknown>;
  const slicesRaw = raw.slices;
  const slices: DonutSlice[] = Array.isArray(slicesRaw)
    ? slicesRaw.map((row) => {
        const r0 = row as Record<string, unknown>;
        const name =
          typeof r0.name === "string" ? r0.name : String(r0.name ?? "");
        return { name, usd: num(r0.usd) };
      })
    : [];
  const group_by: ExposureDonutResponse["group_by"] =
    raw.group_by === "token" ? "token" : "venue";
  const legRaw = typeof raw.leg === "string" ? raw.leg : params.leg;
  const legNorm: ExposureDonutResponse["leg"] =
    legRaw === "borrow" || legRaw === "supply" || legRaw === "all"
      ? legRaw
      : "supply";
  return {
    group_by,
    leg: legNorm,
    market:
      typeof raw.market === "string"
        ? raw.market
        : null,
    token_filter:
      typeof raw.token_filter === "string" ? raw.token_filter : null,
    total_usd: num(raw.total_usd),
    slices,
  };
}

export async function fetchHfBuckets(
  market: string | null,
  token: string | null,
): Promise<HfBucketsResponse> {
  const r = await fetch(`/api/charts/hf-buckets${scopeQuery(market, token)}`);
  if (!r.ok) throw new Error(`/api/charts/hf-buckets ${r.status}`);
  const raw = (await r.json()) as Record<string, unknown>;
  const bucketsRaw = raw.buckets;
  const buckets: HfBucketRow[] = Array.isArray(bucketsRaw)
    ? bucketsRaw.map((row) => {
        const z = row as Record<string, unknown>;
        const label =
          typeof z.label === "string" ? z.label : String(z.label ?? "");
        const debtRaw =
          z.debt_usd !== undefined && z.debt_usd !== null
            ? z.debt_usd
            : z.borrow_usd;
        const debt_usd = num(debtRaw);
        return { label, debt_usd };
      })
    : [];
  let totalBorrow = num(
    raw.total_borrow_usd_in_scope !== undefined &&
      raw.total_borrow_usd_in_scope !== null
      ? raw.total_borrow_usd_in_scope
      : raw.total_borrow_usd,
  );
  if (totalBorrow <= 0 && buckets.length > 0) {
    totalBorrow = buckets.reduce((a, b) => a + b.debt_usd, 0);
  }
  return {
    buckets,
    obligations_with_borrow: Math.trunc(num(raw.obligations_with_borrow)),
    total_borrow_usd_in_scope: totalBorrow,
    market: typeof raw.market === "string" ? raw.market : null,
    token_filter:
      typeof raw.token_filter === "string" ? raw.token_filter : null,
  };
}

export async function fetchTokenTvl(
  market: string | null,
  token: string | null,
  limit = 48,
): Promise<TokenTvlResponse> {
  const p = new URLSearchParams({ limit: String(limit) });
  if (market) p.set("market", market);
  if (token) p.set("token", token);
  const r = await fetch(`/api/charts/token-tvl?${p}`);
  if (!r.ok) throw new Error(`/api/charts/token-tvl ${r.status}`);
  const raw = (await r.json()) as Record<string, unknown>;
  const rowList = raw.tiles ?? raw.tokens ?? [];
  const tiles: TvlTile[] = Array.isArray(rowList)
    ? rowList.map((row) => {
        const z = row as Record<string, unknown>;
        const name =
          typeof z.name === "string"
            ? z.name
            : typeof z.token === "string"
              ? z.token
              : String(z.name ?? z.token ?? "");
        return {
          name,
          supply_usd: num(z.supply_usd),
          borrow_usd: num(z.borrow_usd),
        };
      })
    : [];
  const gb = raw.group_by === "venue" ? "venue" : "token";
  return {
    group_by: gb,
    tiles,
    limit: Math.trunc(num(raw.limit, limit)),
    market: typeof raw.market === "string" ? raw.market : null,
    token_filter:
      typeof raw.token_filter === "string" ? raw.token_filter : null,
  };
}

export type ObligationBarSeriesEntry = {
  key: string;
  token: string;
  leg: "supply" | "borrow";
};

export type MarketObligationBarsChart = {
  supply_series: ObligationBarSeriesEntry[];
  borrow_series: ObligationBarSeriesEntry[];
  rows: Record<string, unknown>[];
};

export type MarketObligationBarsResponse = {
  /** Selected venue, or `null` when aggregating all markets. */
  market: string | null;
  /** Focus symbol for token-lens ranking, or `null` on the markets view. */
  token: string | null;
  limit: number;
  sort: "borrow" | "supply";
  chart: MarketObligationBarsChart;
};

export type ObligationBarsFetchOpts = {
  market?: string | null;
  token?: string | null;
  limit: 10 | 25 | 50;
  sort: "borrow" | "supply";
  signal?: AbortSignal;
};

function parseObligationSeriesEntry(x: unknown): ObligationBarSeriesEntry | null {
  if (!x || typeof x !== "object") return null;
  const o = x as Record<string, unknown>;
  const key = typeof o.key === "string" ? o.key : "";
  const token = typeof o.token === "string" ? o.token : "";
  if (!key) return null;
  const leg = o.leg === "borrow" ? "borrow" : "supply";
  return { key, token, leg };
}

/** Normalizes `{ supply_series, borrow_series, rows }` from API JSON. */
export function parseMarketObligationBarsChart(
  chartRaw: unknown,
): MarketObligationBarsChart {
  const chartObj =
    chartRaw && typeof chartRaw === "object"
      ? (chartRaw as Record<string, unknown>)
      : null;
  const supplyList = chartObj?.supply_series;
  const borrowList = chartObj?.borrow_series;
  const rowList = chartObj?.rows;
  const supply_series: ObligationBarSeriesEntry[] = Array.isArray(supplyList)
    ? supplyList
        .map(parseObligationSeriesEntry)
        .filter((x): x is ObligationBarSeriesEntry => x != null)
    : [];
  const borrow_series: ObligationBarSeriesEntry[] = Array.isArray(borrowList)
    ? borrowList
        .map(parseObligationSeriesEntry)
        .filter((x): x is ObligationBarSeriesEntry => x != null)
    : [];
  const rows: Record<string, unknown>[] = Array.isArray(rowList)
    ? rowList.map((row) =>
        row && typeof row === "object" ? (row as Record<string, unknown>) : {},
      )
    : [];
  return { supply_series, borrow_series, rows };
}

export async function fetchMarketObligationBars(
  opts: ObligationBarsFetchOpts,
): Promise<MarketObligationBarsResponse> {
  const p = new URLSearchParams({
    limit: String(opts.limit),
    sort: opts.sort,
  });
  const m = opts.market?.trim();
  if (m) p.set("market", m);
  const t = opts.token?.trim();
  if (t) p.set("token", t);
  const r = await fetch(`/api/charts/market-obligation-bars?${p}`, {
    signal: opts.signal,
  });
  if (!r.ok) throw new Error(`/api/charts/market-obligation-bars ${r.status}`);
  const raw = (await r.json()) as Record<string, unknown>;
  const sortNorm = raw.sort === "borrow" ? "borrow" : "supply";
  const rm = raw.market;
  const marketNorm =
    rm === null || rm === undefined
      ? null
      : typeof rm === "string"
        ? rm
        : null;
  const rt = raw.token;
  const tokenNorm =
    rt === null || rt === undefined
      ? null
      : typeof rt === "string"
        ? rt
        : null;
  return {
    market: marketNorm,
    token: tokenNorm,
    limit: Math.trunc(num(raw.limit, opts.limit)),
    sort: sortNorm,
    chart: parseMarketObligationBarsChart(raw.chart),
  };
}

export type VaultRow = {
  vault_address: string;
  program_id: string;
  name: string;
  token_mint: string;
  aum_usd: number;
  tokens_available_usd: number;
  tokens_invested_usd: number;
  share_price: number;
  apy: number | null;
  number_of_holders: number;
  collected_at_unix: number;
};

export type VaultsListResponse = {
  vaults: VaultRow[];
  stats: {
    count: number;
    total_aum_usd: number;
    collected_at_unix: number | null;
    top3_aum_share: number;
    market_filter: string | null;
  };
};

export type VaultAllocationLeg = {
  strategy_index: number;
  reserve_pubkey: string;
  market_name: string;
  market_pubkey: string;
  reserve_liquidity_token: string;
  target_allocation_weight: number | null;
  token_target_allocation: number;
  ctoken_allocation: string;
  collected_at_unix: number;
};

export type VaultAllocationResponse = {
  vault_address: string;
  allocations: VaultAllocationLeg[];
};

export type VaultCollateralDonutResponse = {
  vault_address: string;
  vault_token_mint: string;
  debt_token_symbol: string | null;
  proration_note: string;
  total_usd: number;
  slices: DonutSlice[];
};

export type VaultDepositorRow = {
  rank: number;
  owner_pubkey: string;
  shares_ui: number;
  position_usd: number;
  /** SPL token accounts (liquid) — same authority can custody most supply. */
  shares_liquid_ui: number;
  /** KFarms `UserState` stake attributed to this pubkey. */
  shares_staked_farm_ui: number;
};

export type VaultDepositorsDistributionAnalysis = {
  table_sum_liquid_shares_ui: number;
  table_sum_staked_kfarms_shares_ui: number;
  table_liquid_shares_frac: number;
  rank_1_owner_pubkey: string | null;
  rank_1_liquid_frac_of_own_row: number | null;
  why_portfolios_differ_note: string;
};

export type VaultDepositorsHolderContext = {
  depositors_pipeline: string;
  pipeline_caption: string;
  enumerated_wallets: number;
  kamino_number_of_holders: number;
  custody_concentration_hint: boolean;
  distribution_analysis: VaultDepositorsDistributionAnalysis | null;
};

export type VaultDepositorsResponse = {
  vault_address: string;
  total_aum_usd: number;
  depositors: VaultDepositorRow[];
  source_note: string | null;
  holder_context: VaultDepositorsHolderContext | null;
};

export async function fetchVaultsList(
  marketName?: string | null,
): Promise<VaultsListResponse> {
  const q = new URLSearchParams();
  const m = marketName?.trim();
  if (m) q.set("market", m);
  const qs = q.toString();
  const url = qs ? `/api/vaults?${qs}` : "/api/vaults";
  const r = await fetch(url, { cache: "no-store" });
  if (!r.ok) throw new Error(`/api/vaults ${r.status}`);
  const raw = (await r.json()) as Record<string, unknown>;
  const vaultsRaw = raw.vaults;
  const vaults: VaultRow[] = Array.isArray(vaultsRaw)
    ? vaultsRaw.map((row) => {
        const z = row as Record<string, unknown>;
        return {
          vault_address: String(z.vault_address ?? ""),
          program_id: String(z.program_id ?? ""),
          name: String(z.name ?? ""),
          token_mint: String(z.token_mint ?? ""),
          aum_usd: num(z.aum_usd),
          tokens_available_usd: num(z.tokens_available_usd),
          tokens_invested_usd: num(z.tokens_invested_usd),
          share_price: num(z.share_price),
          apy:
            z.apy === null || z.apy === undefined
              ? null
              : (() => {
                  const a = num(z.apy);
                  return Number.isFinite(a) ? a : null;
                })(),
          number_of_holders: Math.trunc(num(z.number_of_holders)),
          collected_at_unix: Math.trunc(num(z.collected_at_unix)),
        };
      })
    : [];
  const st = raw.stats as Record<string, unknown> | undefined;
  return {
    vaults,
    stats: {
      count: Math.trunc(num(st?.count)),
      total_aum_usd: num(st?.total_aum_usd),
      collected_at_unix:
        st?.collected_at_unix === null || st?.collected_at_unix === undefined
          ? null
          : Math.trunc(num(st.collected_at_unix)),
      top3_aum_share: num(st?.top3_aum_share),
      market_filter:
        typeof st?.market_filter === "string" ? st.market_filter : null,
    },
  };
}

export async function fetchVaultDepositors(
  vaultAddress: string,
): Promise<VaultDepositorsResponse> {
  const enc = encodeURIComponent(vaultAddress);
  const r = await fetch(`/api/vaults/${enc}/depositors`, { cache: "no-store" });
  if (r.status === 404) {
    throw new Error("vault not found");
  }
  if (!r.ok) throw new Error(`/api/vaults/.../depositors ${r.status}`);
  const raw = (await r.json()) as Record<string, unknown>;
  const d = raw.depositors;
  const depositors: VaultDepositorRow[] = Array.isArray(d)
    ? d.map((row) => {
        const z = row as Record<string, unknown>;
        return {
          rank: Math.trunc(num(z.rank)),
          owner_pubkey: String(z.owner_pubkey ?? ""),
          shares_ui: num(z.shares_ui),
          position_usd: num(z.position_usd),
          shares_liquid_ui: num(z.shares_liquid_ui),
          shares_staked_farm_ui: num(z.shares_staked_farm_ui),
        };
      })
    : [];
  const hc = raw.holder_context as Record<string, unknown> | undefined;
  const dist = hc?.distribution_analysis as
    | Record<string, unknown>
    | undefined
    | null;
  const distribution_analysis =
    dist && typeof dist === "object" && dist !== null
      ? {
          table_sum_liquid_shares_ui: num(dist.table_sum_liquid_shares_ui),
          table_sum_staked_kfarms_shares_ui: num(
            dist.table_sum_staked_kfarms_shares_ui,
          ),
          table_liquid_shares_frac: num(dist.table_liquid_shares_frac),
          rank_1_owner_pubkey:
            typeof dist.rank_1_owner_pubkey === "string"
              ? dist.rank_1_owner_pubkey
              : null,
          rank_1_liquid_frac_of_own_row:
            dist.rank_1_liquid_frac_of_own_row === null ||
            dist.rank_1_liquid_frac_of_own_row === undefined
              ? null
              : num(dist.rank_1_liquid_frac_of_own_row),
          why_portfolios_differ_note: String(dist.why_portfolios_differ_note ?? ""),
        }
      : null;
  const holder_context =
    hc && typeof hc === "object"
      ? {
          depositors_pipeline: String(hc.depositors_pipeline ?? ""),
          pipeline_caption: String(hc.pipeline_caption ?? ""),
          enumerated_wallets: Math.trunc(num(hc.enumerated_wallets)),
          kamino_number_of_holders: Math.trunc(
            num(hc.kamino_number_of_holders),
          ),
          custody_concentration_hint: Boolean(hc.custody_concentration_hint),
          distribution_analysis,
        }
      : null;
  return {
    vault_address: String(raw.vault_address ?? vaultAddress),
    total_aum_usd: num(raw.total_aum_usd),
    depositors,
    source_note:
      typeof raw.source_note === "string" ? raw.source_note : null,
    holder_context,
  };
}

export async function fetchVaultAllocation(
  vaultAddress: string,
): Promise<VaultAllocationResponse> {
  const enc = encodeURIComponent(vaultAddress);
  const r = await fetch(`/api/vaults/${enc}/allocation`);
  if (r.status === 404) {
    return { vault_address: vaultAddress, allocations: [] };
  }
  if (!r.ok) throw new Error(`/api/vaults/.../allocation ${r.status}`);
  const raw = (await r.json()) as Record<string, unknown>;
  const a = raw.allocations;
  const allocations: VaultAllocationLeg[] = Array.isArray(a)
    ? a.map((row) => {
        const z = row as Record<string, unknown>;
        const tw = z.target_allocation_weight;
        return {
          strategy_index: Math.trunc(num(z.strategy_index)),
          reserve_pubkey: String(z.reserve_pubkey ?? ""),
          market_name: String(z.market_name ?? ""),
          market_pubkey: String(z.market_pubkey ?? ""),
          reserve_liquidity_token: String(z.reserve_liquidity_token ?? ""),
          target_allocation_weight:
            tw === null || tw === undefined
              ? null
              : Math.trunc(num(tw)),
          token_target_allocation: num(z.token_target_allocation),
          ctoken_allocation: String(z.ctoken_allocation ?? ""),
          collected_at_unix: Math.trunc(num(z.collected_at_unix)),
        };
      })
    : [];
  return {
    vault_address: String(raw.vault_address ?? vaultAddress),
    allocations,
  };
}

export async function fetchVaultCollateralDonut(
  vaultAddress: string,
): Promise<VaultCollateralDonutResponse> {
  const enc = encodeURIComponent(vaultAddress);
  const r = await fetch(`/api/vaults/${enc}/collateral-donut`, {
    cache: "no-store",
  });
  if (r.status === 404) {
    throw new Error("vault not found");
  }
  if (!r.ok)
    throw new Error(`/api/vaults/.../collateral-donut ${r.status}`);
  const raw = (await r.json()) as Record<string, unknown>;
  const s = raw.slices;
  const slices: DonutSlice[] = Array.isArray(s)
    ? s.map((row) => {
        const z = row as Record<string, unknown>;
        return { name: String(z.name ?? ""), usd: num(z.usd) };
      })
    : [];
  return {
    vault_address: String(raw.vault_address ?? vaultAddress),
    vault_token_mint: String(raw.vault_token_mint ?? ""),
    debt_token_symbol:
      typeof raw.debt_token_symbol === "string"
        ? raw.debt_token_symbol
        : null,
    proration_note: String(raw.proration_note ?? ""),
    total_usd: num(raw.total_usd),
    slices,
  };
}

export type VaultTopDebtPositionsResponse = {
  vault_address: string;
  vault_token_mint: string;
  debt_token_symbol: string | null;
  limit: number;
  chart: MarketObligationBarsChart;
  scope_note: string;
};

export async function fetchVaultTopDebtPositions(
  vaultAddress: string,
  limit = 5,
): Promise<VaultTopDebtPositionsResponse> {
  const enc = encodeURIComponent(vaultAddress);
  const qs = new URLSearchParams();
  qs.set("limit", String(limit));
  const r = await fetch(`/api/vaults/${enc}/top-debt-positions?${qs}`, {
    cache: "no-store",
  });
  if (r.status === 404) {
    throw new Error("vault not found");
  }
  if (!r.ok)
    throw new Error(`/api/vaults/.../top-debt-positions ${r.status}`);
  const raw = (await r.json()) as Record<string, unknown>;
  const dts = raw.debt_token_symbol;
  return {
    vault_address: String(raw.vault_address ?? vaultAddress),
    vault_token_mint: String(raw.vault_token_mint ?? ""),
    debt_token_symbol: typeof dts === "string" ? dts : null,
    limit: Math.trunc(num(raw.limit, 5)),
    chart: parseMarketObligationBarsChart(raw.chart),
    scope_note: String(raw.scope_note ?? ""),
  };
}
