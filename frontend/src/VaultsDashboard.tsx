import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  startTransition,
} from "react";
import {
  Bar,
  BarChart,
  CartesianGrid,
  Cell,
  Line,
  LineChart,
  Pie,
  PieChart,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import {
  fetchHealth,
  fetchVaultAllocation,
  fetchVaultCollateralDonut,
  fetchVaultDepositors,
  fetchVaultTopDebtPositions,
  fetchVaultsList,
  type VaultAllocationLeg,
  type VaultCollateralDonutResponse,
  type VaultTopDebtPositionsResponse,
  type VaultDepositorRow,
  type VaultDepositorsResponse,
  type VaultsListResponse,
} from "./api";
import { chartColor } from "./colors";
import {
  ObligationStackedBars,
  ObligationStackedBarsLegend,
} from "./components/ObligationStackedBars";
import { LiquidityTreemap } from "./components/MosaicTreemap";
import type { MosaicLeaf } from "./components/MosaicTreemap";
import {
  RECHARTS_TOOLTIP_CONTENT_STYLE,
  RECHARTS_TOOLTIP_WRAPPER_STYLE,
} from "./rechartsTooltipStyle";

const usd = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
  maximumFractionDigits: 0,
});

const pct = new Intl.NumberFormat("en-US", {
  style: "percent",
  maximumFractionDigits: 2,
});

/** Compact $ on Y-axis so labels stay inside narrow half-width columns */
const depositorStakeAxisUsd = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
  notation: "compact",
  maximumFractionDigits: 1,
});

/** Outer plot box for bar + line (`index.css` empty-state min-height should match). */
const DEPOSITOR_PAIR_CHART_HEIGHT = 348;

/** Shared top/bottom margin so Cartesians span the same vertical band (bars were drowned by huge bottom gutter). */
const DEPOSITOR_CHART_MARGIN = { top: 10, bottom: 70 };

/** NAV share of vault row attributed to KFarms stake (`UserState`). */
function stakePositionUsd(d: VaultDepositorRow): number {
  if (!Number.isFinite(d.shares_ui) || d.shares_ui <= 0) return 0;
  if (!Number.isFinite(d.shares_staked_farm_ui) || d.shares_staked_farm_ui <= 0) return 0;
  if (!Number.isFinite(d.position_usd)) return 0;
  return (d.position_usd * d.shares_staked_farm_ui) / d.shares_ui;
}

/**
 * Gini on sorted non-negative values y_1 ≤ … ≤ y_n:
 * G = (n+1)/n − (2/(n²ȳ)) Σ_{i=1}^n (n−i+1) y_i,  ȳ = mean(y).
 */
function giniCoefficientSortedAscending(yAsc: number[]): number | null {
  const n = yAsc.length;
  if (n === 0) return null;
  const sum = yAsc.reduce((a, c) => a + c, 0);
  const mean = sum / n;
  if (!(mean > 0) || !Number.isFinite(mean)) return null;
  let weighted = 0;
  for (let j = 0; j < n; j++) {
    weighted += (n - j) * yAsc[j]!;
  }
  const g = (n + 1) / n - (2 / (n * n * mean)) * weighted;
  if (!Number.isFinite(g)) return null;
  return Math.min(1, Math.max(0, g));
}

const MOSAIC_TOP = 12;
/** Donut shows this many named collateral tokens plus an `Other` tail. */
const COLLATERAL_DONUT_TOP_N = 14;

const TOP_DEBT_BORROWS_N = 5;

/**
 * Rank labels for the concentration chart X-axis. With a **log-scaled** rank axis, these values are
 * evenly spaced in log(rank) → **evenly spaced in pixels** while the printed labels grow ~exponentially
 * (e.g. Top 68, Top 228, … Top 1.4k for large N).
 */
function cumulativeConcentrationTickRanks(n: number): number[] {
  if (n <= 0) return [];
  const maxTicks = 12;
  if (n <= maxTicks) return Array.from({ length: n }, (_, i) => i + 1);

  const out = new Set<number>();
  const m = maxTicks;
  for (let k = 0; k < m; k++) {
    const t = m <= 1 ? 0 : k / (m - 1);
    let rank = Math.round(Math.pow(n, t));
    rank = Math.min(n, Math.max(1, rank));
    out.add(rank);
  }
  return [...out].sort((a, b) => a - b);
}

function formatConcentrationTickRank(rank: number): string {
  const r = Math.round(rank);
  if (!Number.isFinite(r) || r < 1) return "";
  if (r < 1000) return `Top ${r.toLocaleString("en-US")}`;
  const k = r / 1000;
  const s = k >= 100 ? k.toFixed(0) : k.toFixed(k >= 10 ? 1 : 2).replace(/\.00$/, "").replace(/(\.\d)0$/, "$1");
  return `Top ${s}k`;
}

type MarketAumRow = { name: string; approx_aum_usd: number };

function shortPk(s: string, left = 5, right = 4): string {
  const t = s.trim();
  if (t.length <= left + right + 1) return t;
  return `${t.slice(0, left)}…${t.slice(-right)}`;
}

/** Same string we put in the vault search field (keep in sync with pickComboVault + selected effect). */
function vaultComboDisplayLabel(v: { name?: string | null; vault_address: string }): string {
  const n = (v.name || "").trim();
  return n.length > 0 ? n : shortPk(v.vault_address, 6, 4);
}

function normVaultComboKey(s: string): string {
  return s
    .trim()
    .toLowerCase()
    .replace(/\s+/g, " ")
    .normalize("NFKC");
}

function rollupToMosaic(rows: MarketAumRow[]): MosaicLeaf[] {
  if (!rows.length) return [];
  const sorted = [...rows].sort((a, b) => b.approx_aum_usd - a.approx_aum_usd);
  const top = sorted.slice(0, MOSAIC_TOP);
  const tail = sorted.slice(MOSAIC_TOP);
  if (tail.length === 0) {
    return top.map((m) => ({
      name: m.name,
      size: Math.max(m.approx_aum_usd, 1),
      supply_usd: m.approx_aum_usd,
      borrow_usd: 0,
    }));
  }
  const sum = tail.reduce((a, x) => a + x.approx_aum_usd, 0);
  return [
    ...top.map((m) => ({
      name: m.name,
      size: Math.max(m.approx_aum_usd, 1),
      supply_usd: m.approx_aum_usd,
      borrow_usd: 0,
    })),
    {
      name: "Other",
      size: Math.max(sum, 1),
      supply_usd: sum,
      borrow_usd: 0,
    },
  ];
}

function legUsdWeight(leg: VaultAllocationLeg): number {
  const tt = leg.token_target_allocation;
  if (Number.isFinite(tt) && tt > 0) return tt;
  const tw = leg.target_allocation_weight;
  if (tw != null && Number.isFinite(tw) && tw > 0) return tw;
  return 0;
}

/// Attribute vault AUM to markets using per-leg `token_target_allocation`, falling back to
/// `target_allocation_weight` when token targets are zero; legs with unknown reserves still count.
function vaultMarketAumRows(aumUsd: number, legs: VaultAllocationLeg[]): MarketAumRow[] {
  if (!legs.length || !Number.isFinite(aumUsd) || aumUsd <= 0) return [];

  const weights = legs.map(legUsdWeight);
  const sumW = weights.reduce((a, b) => a + b, 0);

  if (!(sumW > 0) || !Number.isFinite(sumW)) {
    const perLeg = aumUsd / legs.length;
    const byMarket = new Map<string, number>();
    for (const leg of legs) {
      const m =
        (leg.market_name && leg.market_name.trim()) || "unknown";
      byMarket.set(m, (byMarket.get(m) ?? 0) + perLeg);
    }
    return [...byMarket.entries()].map(([name, approx_aum_usd]) => ({
      name,
      approx_aum_usd,
    }));
  }

  const byMarket = new Map<string, number>();
  for (let i = 0; i < legs.length; i++) {
    const leg = legs[i]!;
    const w = weights[i]!;
    const frac = w / sumW;
    const assign = aumUsd * frac;
    const m = (leg.market_name && leg.market_name.trim()) || "unknown";
    byMarket.set(m, (byMarket.get(m) ?? 0) + assign);
  }
  return [...byMarket.entries()]
    .filter(([, u]) => u > 0 && Number.isFinite(u))
    .map(([name, approx_aum_usd]) => ({ name, approx_aum_usd }));
}

/** Per–KLend-market rollup for mosaic companion table */
type AllocationMarketRow = {
  market: string;
  approx_aum_usd: number;
  share_of_vault: number;
};

function allocationMarketTableRows(
  aumUsd: number,
  legs: VaultAllocationLeg[],
): AllocationMarketRow[] {
  const rows = vaultMarketAumRows(aumUsd, legs);
  return rows
    .map((r) => {
      const share =
        Number.isFinite(aumUsd) && aumUsd > 0 ? r.approx_aum_usd / aumUsd : 0;
      return {
        market: r.name,
        approx_aum_usd: r.approx_aum_usd,
        share_of_vault: share,
      };
    })
    .sort((a, b) => b.approx_aum_usd - a.approx_aum_usd);
}

const DEP_TOP_OPTIONS = [10, 25, 50] as const;

export function VaultsDashboard() {
  useEffect(() => {
    document.title = "s1gma · vaults";
  }, []);

  const [positionsRows, setPositionsRows] = useState<number | null>(null);
  const [vaultsData, setVaultsData] = useState<VaultsListResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [alloc, setAlloc] = useState<VaultAllocationLeg[]>([]);
  const [collateralDonut, setCollateralDonut] =
    useState<VaultCollateralDonutResponse | null>(null);
  const [collateralDonutFetched, setCollateralDonutFetched] = useState(false);
  const [topDebtBorrow, setTopDebtBorrow] =
    useState<VaultTopDebtPositionsResponse | null>(null);
  const [topDebtBorrowFetched, setTopDebtBorrowFetched] = useState(false);
  const [depositors, setDepositors] = useState<VaultDepositorsResponse | null>(null);
  const [depositorBarMax, setDepositorBarMax] =
    useState<(typeof DEP_TOP_OPTIONS)[number]>(10);
  const [depositorLoading, setDepositorLoading] = useState(false);
  const [depositorErr, setDepositorErr] = useState<string | null>(null);
  const [comboInput, setComboInput] = useState("");
  const [comboOpen, setComboOpen] = useState(false);
  const [comboHighlight, setComboHighlight] = useState(0);
  const comboBlurTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const comboRootRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    let c = false;
    fetchHealth()
      .then((h) => {
        if (!c) setPositionsRows(h.positions_rows);
      })
      .catch(() => {});
    return () => {
      c = true;
    };
  }, []);

  useEffect(() => {
    let c = false;
    setError(null);
    fetchVaultsList()
      .then((v) => {
        if (!c) setVaultsData(v);
      })
      .catch((e: unknown) => {
        if (!c) setError(String((e as Error).message));
      });
    return () => {
      c = true;
    };
  }, []);

  useEffect(() => {
    if (!vaultsData?.vaults?.length) {
      startTransition(() => setSelected(null));
      return;
    }
    startTransition(() => {
      setSelected((prev) => {
        if (prev && vaultsData.vaults.some((v) => v.vault_address === prev)) {
          return prev;
        }
        return null;
      });
    });
  }, [vaultsData]);

  useEffect(() => {
    if (!vaultsData?.vaults?.length) {
      setComboInput("");
      return;
    }
    const row = selected
      ? vaultsData.vaults.find((v) => v.vault_address === selected)
      : undefined;
    if (row) {
      setComboInput(vaultComboDisplayLabel(row));
      return;
    }
    setComboInput("");
  }, [vaultsData, selected]);

  useEffect(() => {
    if (!selected || !vaultsData?.vaults?.length) return;
    const ok = vaultsData.vaults.some((v) => v.vault_address === selected);
    if (!ok) startTransition(() => setSelected(null));
  }, [vaultsData, selected]);

  useEffect(() => {
    if (!selected) {
      setCollateralDonut(null);
      setCollateralDonutFetched(false);
      setTopDebtBorrow(null);
      setTopDebtBorrowFetched(false);
      return;
    }
    let c = false;
    setCollateralDonutFetched(false);
    setTopDebtBorrowFetched(false);
    fetchVaultCollateralDonut(selected)
      .then((d) => {
        if (!c) {
          setCollateralDonut(d);
          setCollateralDonutFetched(true);
        }
      })
      .catch(() => {
        if (!c) {
          setCollateralDonut(null);
          setCollateralDonutFetched(true);
        }
      });
    fetchVaultTopDebtPositions(selected, TOP_DEBT_BORROWS_N)
      .then((d) => {
        if (!c) {
          setTopDebtBorrow(d);
          setTopDebtBorrowFetched(true);
        }
      })
      .catch(() => {
        if (!c) {
          setTopDebtBorrow(null);
          setTopDebtBorrowFetched(true);
        }
      });
    return () => {
      c = true;
    };
  }, [selected]);

  const comboMatches = useMemo(() => {
    const rows = vaultsData?.vaults ?? [];
    const q = normVaultComboKey(comboInput);
    const current = selected ? rows.find((v) => v.vault_address === selected) : undefined;
    const committedKey = current ? normVaultComboKey(vaultComboDisplayLabel(current)) : "";
    const inputAddr = comboInput.trim().toLowerCase();
    const currentAddr = current?.vault_address.toLowerCase() ?? "";

    const showAll =
      q.length === 0 ||
      (current != null &&
        (q === committedKey || (inputAddr.length > 0 && inputAddr === currentAddr)));

    if (showAll) {
      return rows.slice().sort((a, b) => b.aum_usd - a.aum_usd).slice(0, 80);
    }
    const qFilter = comboInput.trim().toLowerCase();
    return rows
      .filter((v) => {
        const name = (v.name || "").toLowerCase();
        const address = v.vault_address.toLowerCase();
        return name.includes(qFilter) || address.includes(qFilter);
      })
      .sort((a, b) => b.aum_usd - a.aum_usd)
      .slice(0, 100);
  }, [vaultsData, comboInput, selected]);

  useEffect(() => {
    setComboHighlight(0);
  }, [comboInput, vaultsData]);

  useEffect(() => {
    if (!comboOpen) return;
    const onDocMouseDown = (e: MouseEvent) => {
      const root = comboRootRef.current;
      if (root && !root.contains(e.target as Node)) {
        setComboOpen(false);
      }
    };
    document.addEventListener("mousedown", onDocMouseDown);
    return () => document.removeEventListener("mousedown", onDocMouseDown);
  }, [comboOpen]);

  useEffect(() => {
    return () => {
      if (comboBlurTimer.current) {
        clearTimeout(comboBlurTimer.current);
      }
    };
  }, []);

  const pickComboVault = useCallback(
    (vaultAddress: string) => {
      startTransition(() => setSelected(vaultAddress));
      const row = vaultsData?.vaults.find((v) => v.vault_address === vaultAddress);
      setComboInput(row ? vaultComboDisplayLabel(row) : "");
      setComboOpen(false);
    },
    [vaultsData],
  );

  useEffect(() => {
    if (!selected) {
      setAlloc([]);
      return;
    }
    let c = false;
    fetchVaultAllocation(selected)
      .then((a) => {
        if (!c) setAlloc(a.allocations);
      })
      .catch((e: unknown) => {
        if (!c) {
          setError(String((e as Error).message));
          setAlloc([]);
        }
      });
    return () => {
      c = true;
    };
  }, [selected]);

  useEffect(() => {
    if (!selected) {
      setDepositors(null);
      setDepositorErr(null);
      setDepositorLoading(false);
      return;
    }
    let c = false;
    setDepositorLoading(true);
    setDepositorErr(null);
    fetchVaultDepositors(selected)
      .then((d) => {
        if (!c) {
          setDepositors(d);
          setDepositorErr(null);
        }
      })
      .catch((e: unknown) => {
        if (!c) {
          setDepositors(null);
          setDepositorErr(String((e as Error).message));
        }
      })
      .finally(() => {
        if (!c) setDepositorLoading(false);
      });
    return () => {
      c = true;
    };
  }, [selected]);

  const selectedVault = useMemo(
    () =>
      vaultsData?.vaults?.find((v) => v.vault_address === selected) ?? null,
    [vaultsData, selected],
  );

  const vaultMosaic = useMemo(() => {
    if (!selectedVault) return [];
    const rows = vaultMarketAumRows(selectedVault.aum_usd, alloc);
    return rollupToMosaic(rows);
  }, [selectedVault, alloc]);

  const marketAllocRows = useMemo(
    () =>
      selectedVault && alloc.length
        ? allocationMarketTableRows(selectedVault.aum_usd, alloc)
        : [],
    [selectedVault, alloc],
  );

  const collateralPieData = useMemo(() => {
    if (!collateralDonut?.slices?.length) return [];
    const items = [...collateralDonut.slices]
      .map((s) => ({
        name: s.name,
        value: Math.max(s.usd, 0),
      }))
      .filter((x) => x.value > 0)
      .sort((a, b) => b.value - a.value);
    if (items.length <= COLLATERAL_DONUT_TOP_N) return items;
    const head = items.slice(0, COLLATERAL_DONUT_TOP_N);
    const other = items
      .slice(COLLATERAL_DONUT_TOP_N)
      .reduce((a, x) => a + x.value, 0);
    if (other <= 1e-9) return head;
    return [...head, { name: "Other", value: other }];
  }, [collateralDonut]);

  const vaultTopDebtRowCount = topDebtBorrow?.chart.rows.length ?? 0;

  /**
   * Single plot height for collateral pie + top-borrows bars so both `ResponsiveContainer`s match
   * and legend/note rows stay aligned across columns.
   */
  const vaultMosaicPairChartHeight = useMemo(() => {
    const n = Math.max(vaultTopDebtRowCount || TOP_DEBT_BORROWS_N, 1);
    return Math.max(248, Math.min(380, 168 + n * 36));
  }, [vaultTopDebtRowCount]);

  const holdersByStakeDesc = useMemo(() => {
    if (!depositors?.depositors.length) return [];
    return [...depositors.depositors]
      .filter((d) => d.shares_staked_farm_ui > 0)
      .sort((a, b) => b.shares_staked_farm_ui - a.shares_staked_farm_ui);
  }, [depositors]);

  /** KFarms stake USD (NAV) per wallet; same cohort as staker table (stake &gt; 0). */
  const stakeUsdGini = useMemo(() => {
    if (!depositors?.depositors.length) return { n: 0, gini: null as number | null };
    const stakesUsd = depositors.depositors
      .filter((d) => d.shares_staked_farm_ui > 0)
      .map((d) => stakePositionUsd(d))
      .filter((x) => Number.isFinite(x) && x >= 0);
    stakesUsd.sort((a, b) => a - b);
    const n = stakesUsd.length;
    if (n === 0) return { n: 0, gini: null };
    return { n, gini: giniCoefficientSortedAscending(stakesUsd) };
  }, [depositors]);

  const barLimit = Math.min(depositorBarMax, holdersByStakeDesc.length);

  const barDepData = useMemo(() => {
    if (!holdersByStakeDesc.length) return [];
    const cap = Math.min(depositorBarMax, holdersByStakeDesc.length);
    return holdersByStakeDesc.slice(0, cap).map((d) => ({
      wallet: shortPk(d.owner_pubkey, 4, 3),
      full: d.owner_pubkey,
      usd: stakePositionUsd(d),
    }));
  }, [holdersByStakeDesc, depositorBarMax]);

  const concentrationSeries = useMemo(() => {
    if (!depositors || !holdersByStakeDesc.length) return [];
    let total = depositors.total_aum_usd;
    if (!Number.isFinite(total) || total <= 0) {
      total = selectedVault?.aum_usd ?? 0;
    }
    const sumStakeUsd = holdersByStakeDesc.reduce((acc, d) => acc + stakePositionUsd(d), 0);
    if (!Number.isFinite(total) || total <= 0) {
      total = sumStakeUsd;
    }
    if (!Number.isFinite(total) || total <= 0) return [];
    let cum = 0;
    return holdersByStakeDesc.map((d, i) => {
      cum += stakePositionUsd(d);
      const rank = i + 1;
      return {
        rank,
        tier: `Top ${rank} staked`,
        cumulative: Math.min(1, cum / total),
      };
    });
  }, [depositors, selectedVault, holdersByStakeDesc]);

  const concentrationXTicks = useMemo(
    () => cumulativeConcentrationTickRanks(concentrationSeries.length),
    [concentrationSeries.length],
  );

  const concentrationXDomain = useMemo((): [number, number] => {
    const n = concentrationSeries.length;
    const hi = Math.max(n, 2);
    return [1, hi];
  }, [concentrationSeries.length]);

  const hasDepositorApiRows = (depositors?.depositors?.length ?? 0) > 0;
  const hasStakeholders = holdersByStakeDesc.length > 0;
  const vaultReady = selectedVault !== null;

  return (
    <div className="shell">
      <header className="brand">
        <div className="brand-row">
          <div>
            <h1 className="page-title mono uppercase">Vaults</h1>
            <p className="tagline">
              Kamino Earn (KVault) snapshot: pick a vault for allocation mosaic, KPIs, and top
              on-chain share accounts (merged by wallet).
            </p>
          </div>
          <div className="status-pill mono">
            <span className="dot" aria-hidden />
            {positionsRows ?? "—"} rows
          </div>
        </div>
        <div className="filter-bar token-scope-bar">
          <label className="lens-label mono muted uppercase token-focus-label">
            vault
            <div className="token-combobox" ref={comboRootRef}>
              <input
                type="text"
                className="token-focus-search mono"
                placeholder="type to search vaults…"
                value={comboInput}
                role="combobox"
                aria-expanded={comboOpen}
                aria-controls="vault-combobox-list"
                aria-autocomplete="list"
                autoComplete="off"
                spellCheck={false}
                onFocus={() => {
                  if (comboBlurTimer.current) {
                    clearTimeout(comboBlurTimer.current);
                    comboBlurTimer.current = null;
                  }
                  setComboOpen(true);
                }}
                onBlur={() => {
                  comboBlurTimer.current = setTimeout(() => {
                    setComboOpen(false);
                    comboBlurTimer.current = null;
                  }, 160);
                }}
                onChange={(e) => {
                  const v = e.target.value;
                  setComboInput(v);
                  setComboOpen(true);
                  const t = v.trim().toLowerCase();
                  if (t === "") {
                    startTransition(() => setSelected(null));
                    return;
                  }
                  const current = vaultsData?.vaults.find((x) => x.vault_address === selected);
                  const currentLabel =
                    current?.name?.trim().toLowerCase() ||
                    current?.vault_address.toLowerCase() ||
                    "";
                  if (t !== currentLabel) {
                    startTransition(() => setSelected(null));
                  }
                }}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    e.preventDefault();
                    setComboOpen(false);
                    return;
                  }
                  if (e.key === "ArrowDown") {
                    e.preventDefault();
                    setComboOpen(true);
                    setComboHighlight((i) =>
                      Math.min(i + 1, Math.max(0, comboMatches.length - 1)),
                    );
                    return;
                  }
                  if (e.key === "ArrowUp") {
                    e.preventDefault();
                    setComboOpen(true);
                    setComboHighlight((i) => Math.max(i - 1, 0));
                    return;
                  }
                  if (e.key === "Enter" && comboMatches.length > 0) {
                    e.preventDefault();
                    const row = comboMatches[comboHighlight] ?? comboMatches[0];
                    if (row) pickComboVault(row.vault_address);
                  }
                }}
              />
              {comboOpen ? (
                <ul id="vault-combobox-list" className="token-combobox-list mono" role="listbox">
                  {comboMatches.length === 0 ? (
                    <li className="token-combobox-empty muted" role="presentation">
                      No vaults match
                    </li>
                  ) : (
                    comboMatches.map((v, idx) => (
                      <li
                        key={v.vault_address}
                        role="option"
                        aria-selected={idx === comboHighlight}
                        data-active={idx === comboHighlight ? "true" : undefined}
                        className="token-combobox-option"
                        onMouseDown={(ev) => ev.preventDefault()}
                        onMouseEnter={() => setComboHighlight(idx)}
                        onClick={() => pickComboVault(v.vault_address)}
                      >
                        <span className="token-combobox-symbol">
                          {(v.name || "").trim() || shortPk(v.vault_address, 6, 4)}
                        </span>
                        <span className="token-combobox-meta muted">
                          {usd.format(v.aum_usd)} AUM
                        </span>
                      </li>
                    ))
                  )}
                </ul>
              ) : null}
            </div>
          </label>
        </div>
      </header>

      {error ? <div className="err mono">{error}</div> : null}

      {!vaultReady ? (
        <p className="muted panel-pad">
          Choose a vault above to load allocation mosaic, KPIs, and top depositor
          breakdowns.
        </p>
      ) : null}

      {vaultReady ? (
        <section className="kpi-grid mono">
          <div className="kpi-tile">
            <div className="kpi-lab muted uppercase">vault</div>
            <div className="kpi-num" style={{ fontSize: 14 }}>
              {selectedVault?.name?.trim() || (selected ? shortPk(selected, 6, 4) : "—")}
            </div>
          </div>
          <div className="kpi-tile">
            <div className="kpi-lab muted uppercase">AUM</div>
            <div className="kpi-num accent-warm">
              {selectedVault ? usd.format(selectedVault.aum_usd) : "—"}
            </div>
          </div>
          <div className="kpi-tile">
            <div className="kpi-lab muted uppercase">APY</div>
            <div className="kpi-num">
              {selectedVault &&
              selectedVault.apy != null &&
              Number.isFinite(selectedVault.apy)
                ? pct.format(selectedVault.apy)
                : "—"}
            </div>
          </div>
          <div className="kpi-tile">
            <div className="kpi-lab muted uppercase">holders</div>
            <div className="kpi-num">
              {selectedVault
                ? selectedVault.number_of_holders.toLocaleString()
                : "—"}
            </div>
          </div>
          <div className="kpi-tile">
            <div className="kpi-lab muted uppercase">share price</div>
            <div className="kpi-num">
              {selectedVault
                ? selectedVault.share_price.toLocaleString("en-US", {
                    maximumFractionDigits: 6,
                  })
                : "—"}
            </div>
          </div>
          <div
            className="kpi-tile"
            title={
              stakeUsdGini.n > 0
                ? `G = (n+1)/n − 2/(n²·ȳ)·Σ(n−i+1)·y_i with y_i = KFarms stake USD (NAV) sorted ascending; n = ${stakeUsdGini.n} wallets in this holder snapshot (see pipeline note if partial).`
                : "No wallets with KFarms stake in this snapshot."
            }
          >
            <div className="kpi-lab muted uppercase">stake Gini</div>
            <div className="kpi-num">
              {depositorLoading
                ? "…"
                : stakeUsdGini.gini != null
                  ? stakeUsdGini.gini.toFixed(3)
                  : "—"}
            </div>
          </div>
        </section>
      ) : null}

      {vaultReady ? (
        <section className="panel glow-panel mosaic-panel">
        <div className="panel-head split-head panel-title-block mosaic-head">
          <div className="mosaic-title-wrap">
            <h2 className="chart-section-title mono uppercase mosaic-title">
              Allocation by KLend market
            </h2>
            <p className="section-sub muted mosaic-sub">
              AUM allocated by each strategy leg’s token target (falling back to target weight if
              needed), summed by KLend market. Tile area ∝ attributed USD.
            </p>
            {selectedVault ? (
              <p className="section-sub muted mosaic-sub" style={{ marginTop: "0.35rem" }}>
                Vault underlying mint{" "}
                <span className="mono" title={selectedVault.token_mint}>
                  {shortPk(selectedVault.token_mint, 6, 4)}
                </span>{" "}
                · APY{" "}
                {selectedVault.apy != null && Number.isFinite(selectedVault.apy)
                  ? pct.format(selectedVault.apy)
                  : "—"}{" "}
                <span className="muted" style={{ fontSize: "0.85em" }}>
                  (vault-level, not per market)
                </span>
                {" · "}
                invested {usd.format(selectedVault.tokens_invested_usd)} · available{" "}
                {usd.format(selectedVault.tokens_available_usd)}
              </p>
            ) : null}
          </div>
          <span className="mono muted mosaic-meta">{vaultMosaic.length} tiles</span>
        </div>
        <div
          style={{
            display: "flex",
            flexDirection: "column",
            gap: "1rem",
            padding: "0 1rem 1rem",
          }}
        >
          <div className="chart-wrap treemap-box mosaic-chart" style={{ minHeight: 280 }}>
            {selectedVault && vaultMosaic.length > 0 ? (
              <LiquidityTreemap data={vaultMosaic} omitSvgTitle />
            ) : (
              <p className="muted panel-pad">
                {selectedVault
                  ? "No market legs for this vault — check allocation ingest."
                  : "Select a vault."}
              </p>
            )}
          </div>
          <div className="table-scroll mosaic-markets-table" style={{ minWidth: 0 }}>
            <h3
              className="mono muted uppercase"
              style={{ fontSize: "0.65rem", margin: "0 0 0.5rem" }}
            >
              Markets (rollup)
            </h3>
            {selectedVault && marketAllocRows.length > 0 ? (
              <>
                <table className="matrix mono">
                  <thead>
                    <tr>
                      <th>market</th>
                      <th className="num">attrib. USD</th>
                      <th className="num">share</th>
                      <th className="num">APY*</th>
                    </tr>
                  </thead>
                  <tbody>
                    {marketAllocRows.map((row) => (
                      <tr key={row.market}>
                        <td title={row.market}>{row.market}</td>
                        <td className="num">{usd.format(row.approx_aum_usd)}</td>
                        <td className="num">{pct.format(row.share_of_vault)}</td>
                        <td className="num">
                          {selectedVault.apy != null && Number.isFinite(selectedVault.apy)
                            ? pct.format(selectedVault.apy)
                            : "—"}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
                <p className="muted" style={{ fontSize: "0.65rem", margin: "0.45rem 0 0" }}>
                  *APY from Kamino vault metrics (same blended figure for every row; we don’t have reserve-level
                  APY in this snapshot).
                </p>
              </>
            ) : (
              <p className="muted" style={{ fontSize: "0.78rem", margin: 0 }}>
                {selectedVault ? "No allocation legs for table." : "Select a vault."}
              </p>
            )}
          </div>
          <div className="mosaic-collateral-row">
            <div className="mosaic-collateral-head mosaic-collateral-head--l">
              <h3
                className="mono muted uppercase"
                style={{ fontSize: "0.65rem", margin: "0 0 0.2rem" }}
              >
                Collateral (prorated)
              </h3>
              <p className="muted mosaic-collateral-desc">
                Pledged collateral for borrowers of{' '}
                <span className="mono">
                  {collateralDonut?.debt_token_symbol ??
                    selectedVault?.token_mint?.slice(0, 6)}
                  …
                </span>{' '}
                — weighted by attributed AUM ÷ <code className="mono">reserve_pool</code> supply.
                {collateralDonut && collateralPieData.length > 0 ? (
                  <>
                    {' '}
                    <span className="mono muted">Σ {usd.format(collateralDonut.total_usd)}</span>
                  </>
                ) : null}
              </p>
            </div>
            <div className="mosaic-collateral-head mosaic-collateral-head--r">
              <h3
                className="mono muted uppercase"
                style={{ fontSize: "0.65rem", margin: "0 0 0.2rem" }}
              >
                Top borrows (allocations)
              </h3>
              <p className="muted mosaic-collateral-desc">
                Top <span className="mono">{TOP_DEBT_BORROWS_N}</span> owing{' '}
                <span className="mono">
                  {topDebtBorrow?.debt_token_symbol ??
                    collateralDonut?.debt_token_symbol ??
                    selectedVault?.token_mint?.slice(0, 6)}
                  …
                </span>{' '}
                in <code className="mono">vault_allocations</code> venues (same stacks as Markets → Top
                obligations: ↑ supply · ↓ borrow).
              </p>
            </div>

            <div className="mosaic-collateral-chart mosaic-collateral-chart--l mosaic-collateral-chart-slot mosaic-collateral-chart-slot--pie">
              {collateralDonut &&
              collateralDonut.debt_token_symbol == null &&
              collateralDonut.slices.length === 0 ? (
                <p
                  className="muted"
                  style={{
                    fontSize: "0.72rem",
                    margin: 0,
                    alignSelf: "center",
                    textAlign: "center",
                  }}
                >
                  Mint not mapped in <code className="mono">reserve_pool</code>.
                </p>
              ) : collateralDonut && collateralPieData.length > 0 ? (
                <div
                  className="chart-wrap mosaic-collateral-chart-well"
                  style={{
                    height: vaultMosaicPairChartHeight,
                    width: "100%",
                    maxWidth: "none",
                    minHeight: 0,
                  }}
                >
                  <ResponsiveContainer width="100%" height={vaultMosaicPairChartHeight}>
                    <PieChart margin={{ top: 8, right: 8, bottom: 8, left: 8 }}>
                      <Pie
                        data={collateralPieData}
                        dataKey="value"
                        nameKey="name"
                        cx="50%"
                        cy="50%"
                        innerRadius="48%"
                        outerRadius="72%"
                        paddingAngle={2}
                        isAnimationActive={false}
                      >
                        {collateralPieData.map((_, i) => (
                          <Cell key={`cc-${i}`} fill={chartColor(i % 12)} />
                        ))}
                      </Pie>
                      <Tooltip
                        contentStyle={RECHARTS_TOOLTIP_CONTENT_STYLE}
                        wrapperStyle={RECHARTS_TOOLTIP_WRAPPER_STYLE}
                        formatter={(value: unknown) =>
                          typeof value === "number"
                            ? [usd.format(value), "usd"]
                            : [String(value), ""]
                        }
                      />
                    </PieChart>
                  </ResponsiveContainer>
                </div>
              ) : collateralDonut && collateralPieData.length === 0 ? (
                <p className="muted" style={{ fontSize: "0.72rem", margin: 0, alignSelf: "center" }}>
                  No collateral buckets in scope for this vault’s debt asset.
                </p>
              ) : collateralDonutFetched && collateralDonut == null ? (
                <p className="muted" style={{ fontSize: "0.72rem", margin: 0, alignSelf: "center" }}>
                  Could not load collateral breakdown.
                </p>
              ) : (
                <p className="muted" style={{ fontSize: "0.72rem", margin: 0, alignSelf: "center" }}>
                  {positionsRows != null && positionsRows === 0
                    ? "Run `cargo run -p positions` to ingest obligations."
                    : "Loading…"}
                </p>
              )}
            </div>

            <div className="mosaic-collateral-chart mosaic-collateral-chart--r mosaic-collateral-chart-slot mosaic-collateral-chart-slot--bars">
              {topDebtBorrow && topDebtBorrow.debt_token_symbol == null ? (
                <p className="muted" style={{ fontSize: "0.72rem", margin: 0 }}>
                  {topDebtBorrow.scope_note || "Debt symbol unresolved."}
                </p>
              ) : topDebtBorrow && vaultTopDebtRowCount > 0 ? (
                <ObligationStackedBars
                  chart={topDebtBorrow.chart}
                  compact
                  compactPlotHeight={vaultMosaicPairChartHeight}
                  omitLegend
                />
              ) : topDebtBorrowFetched &&
                topDebtBorrow &&
                topDebtBorrow.debt_token_symbol &&
                vaultTopDebtRowCount === 0 ? (
                <p className="muted" style={{ fontSize: "0.72rem", margin: 0 }}>
                  No qualifying borrows for{' '}
                  <span className="mono">{topDebtBorrow.debt_token_symbol}</span> (see note).
                </p>
              ) : topDebtBorrowFetched && topDebtBorrow == null ? (
                <p className="muted" style={{ fontSize: "0.72rem", margin: 0 }}>
                  Could not load top borrows.
                </p>
              ) : (
                <p className="muted" style={{ fontSize: "0.72rem", margin: 0 }}>
                  {positionsRows != null && positionsRows === 0
                    ? "Run positions ingest for borrow legs."
                    : "Loading…"}
                </p>
              )}
            </div>

            <div className="mosaic-collateral-legend mosaic-collateral-legend--l">
              {collateralPieData.length > 0 ? (
                <div className="mosaic-chart-legend">
                  {collateralPieData.map((row, i) => (
                    <span
                      key={row.name}
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                      }}
                    >
                      <span
                        aria-hidden
                        style={{
                          width: 10,
                          height: 10,
                          borderRadius: 2,
                          background: chartColor(i % 12),
                          flexShrink: 0,
                        }}
                      />
                      {row.name}
                    </span>
                  ))}
                </div>
              ) : null}
            </div>

            <div className="mosaic-collateral-legend mosaic-collateral-legend--r">
              {topDebtBorrow && vaultTopDebtRowCount > 0 ? (
                <ObligationStackedBarsLegend chart={topDebtBorrow.chart} />
              ) : null}
            </div>

            <div className="mosaic-collateral-note mosaic-collateral-note--l">
              {collateralDonut?.proration_note ? (
                <p
                  className="mosaic-collateral-note-trunc mono"
                  title={collateralDonut.proration_note}
                >
                  {collateralDonut.proration_note}
                </p>
              ) : null}
            </div>

            <div className="mosaic-collateral-note mosaic-collateral-note--r">
              {topDebtBorrow?.debt_token_symbol && topDebtBorrow.scope_note ? (
                <p className="mosaic-collateral-note-trunc mono" title={topDebtBorrow.scope_note}>
                  {topDebtBorrow.scope_note}
                </p>
              ) : null}
            </div>
          </div>
        </div>
        </section>
      ) : null}

      {vaultReady ? (
        <section className="panel glow-panel depositor-panel">
        <div className="panel-head split-head panel-title-block">
          <div>
            <h2 className="chart-section-title mono uppercase">Top depositors</h2>
            <p className="section-sub muted">
              Table & charts rank by <strong>KFarms stake</strong> only (<code className="mono">stake &gt; 0</code>
              ); USD bars and cumulative curves use NAV on the staked fraction. Liquid-only custody /
              SPL rows are excluded here (see ingestion notes above).
              {stakeUsdGini.n > 0 && stakeUsdGini.gini != null ? (
                <>
                  {" "}
                  <span className="mono">Gini</span> over stake USD (same cohort, formula in KPI
                  tooltip): <span className="mono">{stakeUsdGini.gini.toFixed(3)}</span> (
                  <span className="mono">n = {stakeUsdGini.n}</span>).
                </>
              ) : null}
            </p>
          </div>
          <div
            className="mono muted"
            style={{ display: "flex", gap: "0.5rem", alignItems: "center" }}
          >
            <span className="uppercase" style={{ fontSize: "0.65rem" }}>
              bar top
            </span>
            <select
              className="cyber-select lens-select"
              style={{ minWidth: 72 }}
              value={depositorBarMax}
              onChange={(e) =>
                setDepositorBarMax(
                  Number(e.target.value) as (typeof DEP_TOP_OPTIONS)[number],
                )
              }
            >
              {DEP_TOP_OPTIONS.map((n) => (
                <option key={n} value={n}>
                  {n}
                </option>
              ))}
            </select>
          </div>
        </div>
        {!selectedVault ? (
          <p className="muted panel-pad">Select a vault.</p>
        ) : depositorLoading ? (
          <p className="muted panel-pad">Loading holder snapshot…</p>
        ) : depositorErr ? (
          <p className="panel-pad mono err">{depositorErr}</p>
        ) : depositors != null ? (
          <>
            {hasStakeholders ? (
              <>
            <div className="table-scroll" style={{ padding: "0 1rem 1rem" }}>
              <h3
                className="mono muted uppercase"
                style={{ fontSize: "0.65rem", margin: "0 0 0.5rem" }}
              >
                Stakers (KFarms, top {barLimit} by stake)
              </h3>
              <table className="matrix mono">
                <thead>
                  <tr>
                    <th className="num">#</th>
                    <th>owner</th>
                    <th className="num">shares</th>
                    <th
                      className="num"
                      title="KFarms UserState stake (aligned with Kamino / Jupiter)"
                    >
                      stake
                    </th>
                    <th className="num">stake USD</th>
                  </tr>
                </thead>
                <tbody>
                  {holdersByStakeDesc.slice(0, barLimit).map((d, ix) => (
                    <tr key={`${d.owner_pubkey}-${ix}`}>
                      <td className="num">{ix + 1}</td>
                      <td title={d.owner_pubkey}>
                        {shortPk(d.owner_pubkey, 8, 6)}
                      </td>
                      <td className="num">
                        {d.shares_ui.toLocaleString("en-US", {
                          maximumFractionDigits: 6,
                        })}
                      </td>
                      <td className="num">
                        {d.shares_staked_farm_ui.toLocaleString("en-US", {
                          maximumFractionDigits: 6,
                        })}
                      </td>
                      <td className="num">{usd.format(stakePositionUsd(d))}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            <div className="depositor-chart-pair-row">
              <div className="depositor-chart-head depositor-chart-head--l">
                <h3 className="mono muted uppercase depositor-chart-pair-title">
                  KFarms stake USD (top {barLimit || "—"})
                </h3>
                <p className="muted depositor-chart-pair-sub">
                  Bars are <strong>KFarms stake NAV</strong> — NAV on the staked fraction only — for
                  the same top holders ranked by stake as the table. X-axis shows shortened pubkeys;
                  hover the chart for full wallet and exact USD. Y-axis uses compact dollar labels.
                </p>
              </div>
              <div className="depositor-chart-head depositor-chart-head--r">
                <h3 className="mono muted uppercase depositor-chart-pair-title">
                  Cumulative stake (vs vault AUM)
                </h3>
                <p className="muted depositor-chart-pair-sub">
                  Curve sums NAV on <strong>KFarms stake only</strong> (stake &gt; 0 wallets),
                  ranked by stake, vs total vault AUM. Axis is logarithmic in rank among staked
                  holders.
                </p>
              </div>

              <div className="depositor-chart-well depositor-chart-well--l">
                <div
                  className="chart-wrap depositor-chart-pair-well-inner depositor-chart-pair-well-inner--bar"
                  style={{
                    height: DEPOSITOR_PAIR_CHART_HEIGHT,
                    width: "100%",
                    boxSizing: "border-box",
                  }}
                >
                  <ResponsiveContainer width="100%" height={DEPOSITOR_PAIR_CHART_HEIGHT}>
                      <BarChart
                        data={barDepData}
                        margin={{
                          top: DEPOSITOR_CHART_MARGIN.top,
                          bottom: DEPOSITOR_CHART_MARGIN.bottom,
                          left: 52,
                          right: 14,
                        }}
                      >
                        <CartesianGrid
                          strokeDasharray="3 5"
                          stroke="var(--grid)"
                          vertical={false}
                        />
                        <XAxis
                          dataKey="wallet"
                          tick={{ fill: "var(--muted)", fontSize: 9 }}
                          interval={0}
                          angle={-32}
                          textAnchor="end"
                          height={58}
                          tickMargin={6}
                        />
                        <YAxis
                          tick={{ fill: "var(--muted)", fontSize: 10 }}
                          width={62}
                          tickFormatter={(v) =>
                            depositorStakeAxisUsd.format(
                              typeof v === "number" ? v : Number(v),
                            )
                          }
                        />
                      <Tooltip
                        cursor={{ fill: "rgba(0,0,0,0.04)" }}
                        wrapperStyle={RECHARTS_TOOLTIP_WRAPPER_STYLE}
                        content={({ active, payload }) => {
                          if (!active || !payload?.length) return null;
                          const row = payload[0].payload as {
                            wallet: string;
                            full: string;
                            usd: number;
                          };
                          return (
                            <div style={RECHARTS_TOOLTIP_CONTENT_STYLE}>
                              <div className="mono" title={row.full}>
                                {row.full}
                              </div>
                              <div className="muted" style={{ fontSize: 10 }}>
                                KFarms stake NAV
                              </div>
                              <div className="mono">{usd.format(row.usd)}</div>
                            </div>
                          );
                        }}
                      />
                      <Bar
                        dataKey="usd"
                        name="stake USD"
                        radius={[2, 2, 0, 0]}
                        isAnimationActive={false}
                      >
                        {barDepData.map((_, i) => (
                          <Cell key={`${i}`} fill={chartColor(i % 12)} />
                        ))}
                      </Bar>
                    </BarChart>
                  </ResponsiveContainer>
                </div>
              </div>

              <div className="depositor-chart-well depositor-chart-well--r">
                {concentrationSeries.length > 0 ? (
                  <div
                    className="chart-wrap depositor-chart-pair-well-inner depositor-chart-pair-well-inner--line"
                    style={{
                      height: DEPOSITOR_PAIR_CHART_HEIGHT,
                      width: "100%",
                      boxSizing: "border-box",
                    }}
                  >
                    <ResponsiveContainer width="100%" height={DEPOSITOR_PAIR_CHART_HEIGHT}>
                      <LineChart
                        data={concentrationSeries}
                        margin={{
                          top: DEPOSITOR_CHART_MARGIN.top,
                          bottom: DEPOSITOR_CHART_MARGIN.bottom,
                          left: 12,
                          right: 14,
                        }}
                      >
                        <CartesianGrid
                          strokeDasharray="3 5"
                          stroke="var(--grid)"
                          vertical={false}
                        />
                        <XAxis
                          type="number"
                          dataKey="rank"
                          scale="log"
                          domain={concentrationXDomain}
                          allowDecimals={false}
                          ticks={concentrationXTicks}
                          tickFormatter={(x) =>
                            formatConcentrationTickRank(typeof x === "number" ? x : Number(x))
                          }
                          tick={{ fill: "var(--muted)", fontSize: 9 }}
                          angle={0}
                          height={44}
                          tickMargin={4}
                        />
                        <YAxis
                          domain={[0, 1]}
                          tick={{ fill: "var(--muted)", fontSize: 10 }}
                          width={58}
                          tickFormatter={(x) =>
                            pct.format(typeof x === "number" ? x : Number(x))
                          }
                        />
                        <Tooltip
                          wrapperStyle={RECHARTS_TOOLTIP_WRAPPER_STYLE}
                          content={({ active, payload }) => {
                            if (!active || !payload?.length) return null;
                            const row = payload[0].payload as {
                              rank?: number;
                              tier: string;
                              cumulative: number;
                            };
                            return (
                              <div style={RECHARTS_TOOLTIP_CONTENT_STYLE}>
                                <div className="mono">
                                  {typeof row.rank === "number"
                                    ? `Top ${row.rank.toLocaleString("en-US")} holders`
                                    : row.tier}
                                </div>
                                <div className="mono">{pct.format(row.cumulative)}</div>
                              </div>
                            );
                          }}
                        />
                        <Line
                          type="stepAfter"
                          dataKey="cumulative"
                          name="cumulative stake vs AUM"
                          stroke="var(--accent-warm, #c17c3a)"
                          strokeWidth={2}
                          dot={
                            concentrationSeries.length <= 24
                              ? { r: 2, fill: "var(--accent-warm, #c17c3a)" }
                              : false
                          }
                          activeDot={{ r: 4 }}
                          isAnimationActive={false}
                        />
                      </LineChart>
                    </ResponsiveContainer>
                  </div>
                ) : (
                  <p
                    className="muted depositor-chart-pair-empty"
                    style={{ minHeight: DEPOSITOR_PAIR_CHART_HEIGHT }}
                  >
                    No wallets with stake to plot — KFarms merge skipped or unstaked vault.
                  </p>
                )}
              </div>
            </div>
              </>
            ) : hasDepositorApiRows ? (
              <p className="muted panel-pad">
                No wallets with KFarms stake (<code className="mono">stake &gt; 0</code>) in this
                snapshot — liquid-only custody or staking merge unavailable for this vault.
              </p>
            ) : (
              <p className="muted panel-pad">
                No depositor rows for this vault yet — run{" "}
                <code className="mono">cargo run -p kvaults</code> so the web server (same{" "}
                <code className="mono">RISK_DB_PATH</code> SQLite) can serve the holder snapshot.
              </p>
            )}
          </>
        ) : (
          <p className="muted panel-pad">No holder response.</p>
        )}
        </section>
      ) : null}

    </div>
  );
}
