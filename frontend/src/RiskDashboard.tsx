import {
  type Dispatch,
  type SetStateAction,
  startTransition,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  Bar,
  BarChart,
  CartesianGrid,
  Cell,
  Pie,
  PieChart,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import {
  fetchExposureDonut,
  fetchHealth,
  fetchHfBuckets,
  fetchMarketObligationBars,
  fetchMarkets,
  fetchOverview,
  fetchPopularTokens,
  fetchTokenTvl,
  type DonutSlice,
  type ExposureDonutResponse,
  type HfBucketsResponse,
  type MarketRow,
  type MarketObligationBarsResponse,
  type Overview,
  type PopularTokenRow,
  type TokenTvlResponse,
} from "./api";
import { chartColor } from "./colors";
import { LegendPaged } from "./components/LegendPaged";
import { LiquidityTreemap } from "./components/MosaicTreemap";
import type { MosaicLeaf } from "./components/MosaicTreemap";
import { ObligationStackedBars } from "./components/ObligationStackedBars";
import { Segmented } from "./components/Segmented";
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

function useSetToggle(setter: Dispatch<SetStateAction<Set<string>>>) {
  return useCallback(
    (id: string) => {
      setter((prev) => {
        const n = new Set(prev);
        if (n.has(id)) n.delete(id);
        else n.add(id);
        return n;
      });
    },
    [setter],
  );
}

export type PageMode = "markets" | "token";

export function RiskDashboard({ pageMode }: { pageMode: PageMode }) {
  useEffect(() => {
    document.title =
      pageMode === "markets" ? "s1gma · markets" : "s1gma · tokens";
  }, [pageMode]);

  const [market, setMarket] = useState<string | null>(null);
  const [focusToken, setFocusToken] = useState("");
  /** Combobox field + popup list (tokens page). */
  const [comboInput, setComboInput] = useState("");
  const [comboOpen, setComboOpen] = useState(false);
  const [comboHighlight, setComboHighlight] = useState(0);
  const comboBlurTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const comboRootRef = useRef<HTMLDivElement | null>(null);
  const [marketsList, setMarketsList] = useState<MarketRow[]>([]);
  const [overview, setOverview] = useState<Overview | null>(null);
  const [popular, setPopular] = useState<PopularTokenRow[]>([]);
  const [donutLeg, setDonutLeg] = useState<"borrow" | "supply" | "all">(
    "supply",
  );
  const [donutToken, setDonutToken] = useState("");
  const [donut, setDonut] = useState<ExposureDonutResponse | null>(null);
  const [donutVis, setDonutVis] = useState<Set<string>>(new Set());
  const [hf, setHf] = useState<HfBucketsResponse | null>(null);
  const [hfVis, setHfVis] = useState<Set<string>>(new Set());
  const [tvl, setTvl] = useState<TokenTvlResponse | null>(null);
  const [positionsRows, setPositionsRows] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [marketObligationBars, setMarketObligationBars] =
    useState<MarketObligationBarsResponse | null>(null);
  const [marketBarLimit, setMarketBarLimit] = useState<"10" | "25" | "50">("25");
  const [obligationBarSort, setObligationBarSort] = useState<"borrow" | "supply">(
    "supply",
  );
  const [marketBarsErr, setMarketBarsErr] = useState<string | null>(null);
  const [obligationBarsPending, setObligationBarsPending] = useState(false);
  const obligationFetchGenRef = useRef(0);

  const toggleDonut = useSetToggle(setDonutVis);
  const toggleHf = useSetToggle(setHfVis);

  const onObligationSort = useCallback((v: "borrow" | "supply") => {
    startTransition(() => setObligationBarSort(v));
  }, []);
  const onObligationLimit = useCallback((v: "10" | "25" | "50") => {
    startTransition(() => setMarketBarLimit(v));
  }, []);

  const comboMatches = useMemo(() => {
    const q = comboInput.trim().toLowerCase();
    if (q === "") {
      return popular.slice(0, 56);
    }
    return popular
      .filter((p) => p.token.toLowerCase().includes(q))
      .slice(0, 80);
  }, [popular, comboInput]);

  useEffect(() => {
    setComboHighlight(0);
  }, [comboInput, popular]);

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

  const pickComboToken = useCallback((token: string) => {
    setFocusToken(token);
    setComboInput(token);
    setComboOpen(false);
  }, []);

  const scopeMarket = pageMode === "markets" ? market : null;
  const scopeToken =
    pageMode === "token" && focusToken.trim() !== ""
      ? focusToken.trim()
      : null;
  const tokenReady = pageMode === "markets" || scopeToken !== null;

  useEffect(() => {
    let c = false;
    fetchHealth()
      .then((h) => {
        if (!c) setPositionsRows(h.positions_rows);
      })
      .catch(() => {});
    fetchMarkets()
      .then((m) => {
        if (!c) setMarketsList(m);
      })
      .catch((e: unknown) => {
        if (!c) setError(String((e as Error).message));
      });
    return () => {
      c = true;
    };
  }, []);

  useEffect(() => {
    let c = false;
    if (pageMode === "markets") {
      setDonutToken("");
      fetchPopularTokens(market, 80)
        .then((p) => {
          if (!c) setPopular(p);
        })
        .catch((e: unknown) => {
          if (!c) setError(String((e as Error).message));
        });
    } else {
      fetchPopularTokens(null, 160)
        .then((p) => {
          if (!c) setPopular(p);
        })
        .catch((e: unknown) => {
          if (!c) setError(String((e as Error).message));
        });
    }
    return () => {
      c = true;
    };
  }, [pageMode, market]);

  useEffect(() => {
    if (!tokenReady) {
      setMarketObligationBars(null);
      setMarketBarsErr(null);
      setObligationBarsPending(false);
      return;
    }
    const gen = ++obligationFetchGenRef.current;
    setObligationBarsPending(true);
    setMarketBarsErr(null);
    const ac = new AbortController();
    const t = window.setTimeout(() => {
      fetchMarketObligationBars({
        market:
          pageMode === "markets"
            ? market?.trim()
              ? market.trim()
              : null
            : null,
        token: pageMode === "token" ? scopeToken : null,
        limit: Number(marketBarLimit) as 10 | 25 | 50,
        sort: obligationBarSort,
        signal: ac.signal,
      })
        .then((d) => {
          if (obligationFetchGenRef.current !== gen) return;
          setMarketObligationBars(d);
        })
        .catch((e: unknown) => {
          if (ac.signal.aborted || obligationFetchGenRef.current !== gen) return;
          setMarketObligationBars(null);
          setMarketBarsErr(String((e as Error).message));
        })
        .finally(() => {
          if (obligationFetchGenRef.current === gen) {
            setObligationBarsPending(false);
          }
        });
    }, 96);
    return () => {
      window.clearTimeout(t);
      ac.abort();
    };
  }, [
    tokenReady,
    pageMode,
    market,
    scopeToken,
    marketBarLimit,
    obligationBarSort,
  ]);

  useEffect(() => {
    let c = false;
    if (!tokenReady) {
      setOverview(null);
      setHf(null);
      setTvl(null);
      setError(null);
      return;
    }
    setError(null);
    fetchOverview(scopeMarket, scopeToken)
      .then((o) => {
        if (!c) setOverview(o);
      })
      .catch((e: unknown) => {
        if (!c) setError(String((e as Error).message));
      });
    Promise.all([
      fetchHfBuckets(scopeMarket, scopeToken),
      fetchTokenTvl(scopeMarket, scopeToken, 52),
    ])
      .then(([h, t]) => {
        if (!c) {
          setHf(h);
          setHfVis(new Set(h.buckets.map((b) => b.label)));
          setTvl(t);
        }
      })
      .catch((e: unknown) => {
        if (!c) setError(String((e as Error).message));
      });
    return () => {
      c = true;
    };
  }, [pageMode, market, focusToken, tokenReady]);

  useEffect(() => {
    let c = false;
    if (!tokenReady) {
      setDonut(null);
      setError(null);
      return;
    }
    setError(null);
    const lens =
      pageMode === "markets" && donutToken.trim() !== ""
        ? donutToken.trim()
        : null;
    const donutFocusToken = pageMode === "token" ? scopeToken : lens;
    fetchExposureDonut({
      leg: donutLeg,
      market: scopeMarket,
      token: donutFocusToken,
    })
      .then((d) => {
        if (!c) {
          setDonut(d);
          setDonutVis(new Set(d.slices.map((s: DonutSlice) => s.name)));
        }
      })
      .catch((e: unknown) => {
        if (!c) setError(String((e as Error).message));
      });
    return () => {
      c = true;
    };
  }, [pageMode, market, focusToken, donutLeg, donutToken, tokenReady]);

  const donutPlot = useMemo(() => {
    if (!donut?.slices?.length) return [];
    return donut.slices.filter((s) => donutVis.has(s.name));
  }, [donut, donutVis]);

  const donutShown = useMemo(
    () => donutPlot.reduce((a, s) => a + s.usd, 0),
    [donutPlot],
  );

  const hfPlot = useMemo(() => {
    if (!hf?.buckets?.length) return [];
    return hf.buckets.filter((b) => hfVis.has(b.label));
  }, [hf, hfVis]);

  const mosaic: MosaicLeaf[] = useMemo(() => {
    if (!tvl?.tiles?.length) return [];
    const MOSAIC_TOP = 15;
    const rows = tvl.tiles.map((row) => {
      const s = Number(row.supply_usd) || 0;
      const b = Number(row.borrow_usd) || 0;
      const sum = s + b;
      return {
        name: row.name || "—",
        size: Math.max(Number.isFinite(sum) ? sum : 0, 1),
        supply_usd: s,
        borrow_usd: b,
      };
    });
    const sorted = [...rows].sort((a, b) => b.size - a.size);
    const top = sorted.slice(0, MOSAIC_TOP);
    const tail = sorted.slice(MOSAIC_TOP);
    if (tail.length === 0) return top;
    const supply = tail.reduce((a, x) => a + x.supply_usd, 0);
    const borrow = tail.reduce((a, x) => a + x.borrow_usd, 0);
    const sizeSum = tail.reduce((a, x) => a + x.size, 0);
    return [
      ...top,
      {
        name: "Other",
        size: Math.max(sizeSum, 1),
        supply_usd: supply,
        borrow_usd: borrow,
      },
    ];
  }, [tvl]);

  const obligationBarChart = marketObligationBars?.chart ?? null;
  const obligationBarRowCount =
    obligationBarChart?.rows?.filter((row) => row && typeof row === "object")
      ?.length ?? 0;

  const groupHint =
    pageMode === "token" && scopeToken
      ? `Slices are lending venues where ${scopeToken} contributes notional for this leg.`
      : donut?.group_by === "token"
        ? `Slices are tokens listed in ${market ?? "…"}. Asset lens narrows further.`
        : "Slices are lending venues across all ingested markets; asset lens filters one symbol per venue.";

  const hfHint =
    pageMode === "token" && scopeToken
      ? `Cumulative borrow USD in each HF band — obligations with a ${scopeToken} borrow. HF = Kamino on-chain unhealthy borrow limit ÷ borrow-factor-adjusted debt (same footing per obligation for every row).`
      : "Cumulative borrow USD in each band. HF follows Kamino: unhealthy borrow value ÷ borrow-factor-adjusted debt (one ratio per obligation, duplicated across borrow legs).";

  const mosaicTitle =
    tvl?.group_by === "venue"
      ? `Liquidity mosaic · ${tvl.token_filter ?? "token"}`
      : "Liquidity mosaic";

  const mosaicHint =
    tvl?.group_by === "venue" && tvl.token_filter
      ? `Tiles are markets. Top 15 venues by notional, remainder rolled into Other. Area ∝ ${tvl.token_filter} supply+borrow.`
      : market
        ? "Top 15 assets on this market by notional; remainder in Other."
        : "Top 15 assets by notional across all venues; remainder in Other.";

  return (
    <div className="shell">
      <header className="brand">
        <div className="brand-row">
          <div>
            <h1 className="page-title mono uppercase">
              {pageMode === "markets" ? "Markets" : "Tokens"}
            </h1>
            <p className="tagline">
              {pageMode === "markets"
                ? "Venue-scoped snapshot: choose a market or all, then exposure, HF density, and liquidity mosaic."
                : "Single-asset lens: choose a token for venue-level supply, borrow, HF, mosaic tiles, and top obligations in that symbol."}
            </p>
          </div>
          <div className="status-pill mono">
            <span className="dot" aria-hidden />
            {positionsRows ?? "—"} rows
          </div>
        </div>

        {pageMode === "markets" ? (
          <div className="filter-bar">
            <span className="filter-label mono muted uppercase">markets</span>
            <div className="chip-scroll">
              <button
                type="button"
                className={`market-chip mono ${market === null ? "active" : ""}`}
                onClick={() => startTransition(() => setMarket(null))}
              >
                all
              </button>
              {marketsList.map((m) => (
                <button
                  key={m.name}
                  type="button"
                  className={`market-chip mono ${market === m.name ? "active" : ""}`}
                  onClick={() =>
                    startTransition(() =>
                      setMarket((prev) => (prev === m.name ? null : m.name)),
                    )
                  }
                >
                  {m.name}
                </button>
              ))}
            </div>
          </div>
        ) : (
          <div className="filter-bar token-scope-bar">
            <label className="lens-label mono muted uppercase token-focus-label">
              focus token
              <div className="token-combobox" ref={comboRootRef}>
                <input
                  type="text"
                  className="token-focus-search mono"
                  placeholder="type to search tokens…"
                  value={comboInput}
                  role="combobox"
                  aria-expanded={comboOpen}
                  aria-controls="token-combobox-list"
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
                    const t = v.trim();
                    if (t === "") {
                      setFocusToken("");
                      return;
                    }
                    if (t !== focusToken.trim()) {
                      setFocusToken("");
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
                      const row =
                        comboMatches[comboHighlight] ?? comboMatches[0];
                      if (row) pickComboToken(row.token);
                    }
                  }}
                />
                {comboOpen ? (
                  <ul
                    id="token-combobox-list"
                    className="token-combobox-list mono"
                    role="listbox"
                  >
                    {comboMatches.length === 0 ? (
                      <li className="token-combobox-empty muted" role="presentation">
                        No tokens match
                      </li>
                    ) : (
                      comboMatches.map((p, idx) => (
                        <li
                          key={p.token}
                          role="option"
                          aria-selected={idx === comboHighlight}
                          data-active={idx === comboHighlight ? "true" : undefined}
                          className="token-combobox-option"
                          onMouseDown={(ev) => ev.preventDefault()}
                          onMouseEnter={() => setComboHighlight(idx)}
                          onClick={() => pickComboToken(p.token)}
                        >
                          <span className="token-combobox-symbol">{p.token}</span>
                          <span className="token-combobox-meta muted">
                            {usd.format(p.volume_usd)} activity
                          </span>
                        </li>
                      ))
                    )}
                  </ul>
                ) : null}
              </div>
            </label>
          </div>
        )}
      </header>

      {error ? <div className="err mono">{error}</div> : null}

      {!tokenReady ? (
        <p className="muted panel-pad">
          Choose a token above to load cross-venue supply, borrow, HF, and mosaic
          breakdowns.
        </p>
      ) : null}

      {tokenReady ? (
        <section className="kpi-grid mono">
          {overview ? (
            <>
              <div className="kpi-tile">
                <div className="kpi-lab muted uppercase">supply</div>
                <div className="kpi-num">{usd.format(overview.supply_usd)}</div>
              </div>
              <div className="kpi-tile">
                <div className="kpi-lab muted uppercase">borrow</div>
                <div className="kpi-num accent-warm">
                  {usd.format(overview.borrow_usd)}
                </div>
              </div>
              <div className="kpi-tile">
                <div className="kpi-lab muted uppercase">utilization</div>
                <div className="kpi-num">
                  {overview.utilization != null
                    ? pct.format(overview.utilization)
                    : "—"}
                </div>
              </div>
              <div className="kpi-tile">
                <div className="kpi-lab muted uppercase">wallets</div>
                <div className="kpi-num">
                  {(overview.distinct_wallets ?? 0).toLocaleString()}
                </div>
              </div>
              <div className="kpi-tile">
                <div className="kpi-lab muted uppercase">borrowers</div>
                <div className="kpi-num">
                  {overview.obligations_with_borrow.toLocaleString()}
                </div>
              </div>
              <div className="kpi-tile">
                <div className="kpi-lab muted uppercase">obligations</div>
                <div className="kpi-num">
                  {overview.obligations.toLocaleString()}
                </div>
              </div>
              <div className="kpi-tile">
                <div className="kpi-lab muted uppercase">venues</div>
                <div className="kpi-num">{overview.markets}</div>
              </div>
            </>
          ) : (
            <p className="muted">loading snapshot…</p>
          )}
        </section>
      ) : null}

      {tokenReady && pageMode === "token" && overview ? (
        <p className="section-sub muted panel-pad">
          Supply is on-chain reserve liquidity for this symbol (idle + borrowed notionally in
          the pool). Borrow is obligation-side debt in this token. Utilization is borrow ÷
          that pool supply.
        </p>
      ) : null}

      {tokenReady ? (
        <section className="panel glow-panel">
          <div className="panel-head split-head panel-title-block">
            <div>
              <h2 className="chart-section-title mono uppercase">
                Exposure distribution
              </h2>
              <p className="section-sub muted">{groupHint}</p>
            </div>
            <Segmented<'borrow' | 'supply' | 'all'>
              label="notional"
              value={donutLeg}
              onChange={(v) => startTransition(() => setDonutLeg(v))}
              options={[
                { value: "supply", label: "supply" },
                { value: "borrow", label: "borrow" },
                { value: "all", label: "both" },
              ]}
            />
          </div>

          {pageMode === "markets" ? (
            <div className="lens-row">
              <label className="lens-label mono muted uppercase">
                asset lens
                <select
                  className="cyber-select lens-select"
                  value={donutToken}
                  onChange={(e) =>
                    startTransition(() => setDonutToken(e.target.value))
                  }
                >
                  <option value="">
                    {market
                      ? "All tokens on this market"
                      : "All tokens (per venue)"}
                  </option>
                  {popular.map((p) => (
                    <option key={p.token} value={p.token}>
                      {p.token}
                    </option>
                  ))}
                </select>
              </label>
            </div>
          ) : null}

          <div className="donut-layout">
            <div className="donut-chart-box">
              {donutPlot.length > 0 ? (
                <ResponsiveContainer width="100%" height={300}>
                  <PieChart>
                    <Pie
                      data={donutPlot}
                      dataKey="usd"
                      nameKey="name"
                      innerRadius="58%"
                      outerRadius="88%"
                      paddingAngle={1.2}
                      stroke="var(--bg)"
                      strokeWidth={2.5}
                      isAnimationActive={false}
                    >
                      {donutPlot.map((sl) => (
                        <Cell
                          key={sl.name}
                          fill={chartColor(
                            Math.max(
                              0,
                              donut?.slices.findIndex((x) => x.name === sl.name) ??
                                0,
                            ),
                          )}
                        />
                      ))}
                    </Pie>
                    <Tooltip
                      formatter={(v: number) => usd.format(v)}
                      contentStyle={RECHARTS_TOOLTIP_CONTENT_STYLE}
                      wrapperStyle={RECHARTS_TOOLTIP_WRAPPER_STYLE}
                    />
                  </PieChart>
                </ResponsiveContainer>
              ) : (
                <p className="muted mono pad-sm">
                  No visible segments — use the legend.
                </p>
              )}
              {donut && donutPlot.length > 0 ? (
                <div className="donut-center mono" aria-hidden>
                  <div className="donut-center-label muted uppercase">
                    visible
                  </div>
                  <div className="donut-center-val">{usd.format(donutShown)}</div>
                </div>
              ) : null}
            </div>
            <div className="donut-side">
              {donut && donut.slices.length > 0 ? (
                <LegendPaged
                  items={donut.slices.map((s) => s.name)}
                  active={donutVis}
                  toggle={toggleDonut}
                  onShowAll={() =>
                    setDonutVis(new Set(donut.slices.map((s) => s.name)))
                  }
                />
              ) : null}
              {donut ? (
                <div className="donut-foot mono muted">
                  <div>
                    <span className="uppercase">grouping</span> ·{" "}
                    <span className="text-bright">
                      {donut.group_by === "token" ? "token" : "venue"}
                    </span>
                  </div>
                  <div>
                    <span className="uppercase">book total</span> ·{" "}
                    {usd.format(donut.total_usd)}
                  </div>
                  <div>
                    <span className="uppercase">segments</span> ·{" "}
                    {donutPlot.length}/{donut.slices.length} on
                  </div>
                </div>
              ) : null}
            </div>
          </div>
        </section>
      ) : null}

      {tokenReady ? (
        <section className="panel glow-panel">
          <div className="panel-head split-head panel-title-block">
            <div>
              <h2 className="chart-section-title mono uppercase">
                Borrow HF density
              </h2>
              <p className="section-sub muted">{hfHint}</p>
            </div>
            {hf ? (
              <span className="mono muted">
                {usd.format(hf.total_borrow_usd_in_scope ?? 0)} borrow in scope
              </span>
            ) : null}
          </div>
          {hf?.buckets?.length ? (
            <>
              <LegendPaged
                items={hf.buckets.map((b) => b.label)}
                active={hfVis}
                toggle={toggleHf}
                onShowAll={() =>
                  setHfVis(new Set(hf.buckets.map((b) => b.label)))
                }
                detailFor={(label) => {
                  const b = hf.buckets.find((x) => x.label === label);
                  return b ? usd.format(b.debt_usd) : undefined;
                }}
              />
              <div className="chart-wrap wide">
                <ResponsiveContainer width="100%" height="100%">
                  <BarChart data={hfPlot}>
                    <CartesianGrid
                      strokeDasharray="3 5"
                      stroke="var(--grid)"
                      vertical={false}
                    />
                    <XAxis
                      dataKey="label"
                      tick={{ fill: "var(--muted)", fontSize: 10 }}
                    />
                    <YAxis
                      tick={{ fill: "var(--muted)", fontSize: 10 }}
                      tickFormatter={(v: number) => usd.format(v)}
                      domain={[0, "auto"]}
                    />
                    <Tooltip
                      cursor={{ fill: "rgba(0,0,0,0.04)" }}
                      wrapperStyle={RECHARTS_TOOLTIP_WRAPPER_STYLE}
                      content={({ active, payload }) => {
                        if (!active || !payload?.length) return null;
                        const row = payload[0].payload as {
                          label: string;
                          debt_usd: number;
                        };
                        return (
                          <div style={RECHARTS_TOOLTIP_CONTENT_STYLE}>
                            <div className="mono">{row.label}</div>
                            <div className="mono">
                              debt_usd · {usd.format(row.debt_usd)}
                            </div>
                          </div>
                        );
                      }}
                    />
                    <Bar
                      dataKey="debt_usd"
                      radius={[2, 2, 0, 0]}
                      minPointSize={0}
                      isAnimationActive={false}
                    >
                      {hfPlot.map((b, i) => (
                        <Cell
                          key={b.label}
                          fill={
                            b.label.includes("< 1")
                              ? "var(--hot)"
                              : chartColor(i + 3)
                          }
                        />
                      ))}
                    </Bar>
                  </BarChart>
                </ResponsiveContainer>
              </div>
            </>
          ) : (
            <p className="muted">loading…</p>
          )}
        </section>
      ) : null}

      {tokenReady ? (
        <section className="panel glow-panel mosaic-panel">
          <div className="panel-head split-head panel-title-block mosaic-head">
            <div className="mosaic-title-wrap">
              <h2 className="chart-section-title mono uppercase mosaic-title">
                {mosaicTitle}
              </h2>
              <p className="section-sub muted mosaic-sub">{mosaicHint}</p>
            </div>
            {tvl ? (
              <span className="mono muted mosaic-meta">
                {mosaic.length} tiles
              </span>
            ) : null}
          </div>
          <div className="chart-wrap treemap-box mosaic-chart">
            {mosaic.length > 0 ? (
              <LiquidityTreemap data={mosaic} />
            ) : tvl ? (
              <p className="muted">No mosaic tiles in this scope (empty API result).</p>
            ) : (
              <p className="muted">loading…</p>
            )}
          </div>
        </section>
      ) : null}

      {tokenReady ? (
        <section className="panel glow-panel market-token-bars-panel">
          <div className="panel-head split-head panel-title-block">
            <div>
              <h2 className="chart-section-title mono uppercase">
                Top obligations
              </h2>
              <p className="section-sub muted">
                {pageMode === "markets" ? (
                  <>
                    {market ? (
                      <span className="mono">{market}</span>
                    ) : (
                      <span className="mono">All markets</span>
                    )}
                    {" — "}
                    each column is one obligation (largest{" "}
                    {obligationBarSort === "borrow" ? "borrow" : "supply"} on the left): debt stacks
                    from 0 downward (negative USD) and collateral from 0 upward (positive USD), by
                    token. HF is borrow-notional–weighted across borrow legs for that obligation.
                  </>
                ) : (
                  <>
                    <span className="mono">{scopeToken}</span>
                    {" — "}
                    ranked by this token’s{" "}
                    {obligationBarSort === "borrow" ? "borrow" : "supply"} USD (largest on the left);
                    each column is one obligation with full borrow (down) and supply (up) stacks. HF
                    is borrow-notional–weighted across borrow legs for that obligation.
                  </>
                )}
              </p>
            </div>
            <div
              style={{
                display: "flex",
                flexWrap: "wrap",
                gap: 12,
                alignItems: "flex-end",
                justifyContent: "flex-end",
              }}
            >
              {obligationBarsPending && marketObligationBars ? (
                <span className="mono muted" style={{ fontSize: 11 }}>
                  updating…
                </span>
              ) : null}
              <Segmented<"borrow" | "supply">
                label="rank"
                value={obligationBarSort}
                onChange={onObligationSort}
                options={[
                  { value: "supply", label: "top suppliers" },
                  { value: "borrow", label: "top borrowers" },
                ]}
              />
              <Segmented<"10" | "25" | "50">
                label="rows"
                value={marketBarLimit}
                onChange={onObligationLimit}
                options={[
                  { value: "10", label: "10" },
                  { value: "25", label: "25" },
                  { value: "50", label: "50" },
                ]}
              />
            </div>
          </div>
          {marketBarsErr ? (
            <div className="err mono panel-pad">{marketBarsErr}</div>
          ) : marketObligationBars === null ? (
            <p className="muted panel-pad">Loading obligation breakdown…</p>
          ) : obligationBarRowCount === 0 ? (
            <p className="muted panel-pad">No obligations in this scope…</p>
          ) : obligationBarChart ? (
            <div className="panel-pad" style={{ paddingTop: 0 }}>
              <ObligationStackedBars
                chart={obligationBarChart}
                pending={obligationBarsPending}
              />
            </div>
          ) : null}
        </section>
      ) : null}
    </div>
  );
}
