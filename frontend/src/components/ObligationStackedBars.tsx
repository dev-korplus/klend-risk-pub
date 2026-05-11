import { useMemo } from "react";
import {
  Bar,
  BarChart,
  CartesianGrid,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from "recharts";
import type {
  MarketObligationBarsChart,
  ObligationBarSeriesEntry,
} from "../api";
import { chartColor } from "../colors";
import {
  RECHARTS_TOOLTIP_CONTENT_STYLE,
  RECHARTS_TOOLTIP_WRAPPER_STYLE,
} from "../rechartsTooltipStyle";

const usd = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
  maximumFractionDigits: 0,
});

const axisUsd = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
  notation: "compact",
  maximumFractionDigits: 1,
});

type ObligationBarDatum = {
  obligation: string;
  user: string;
  label: string;
  market_name: string;
  hf: number | null;
} & Record<string, string | number | null | undefined>;

function obligationTooltipBreakdown(
  d: ObligationBarDatum,
  supplyS: readonly ObligationBarSeriesEntry[],
  borrowS: readonly ObligationBarSeriesEntry[],
): { lines: { label: string; value: number }[]; sumBorrow: number; sumSupply: number } {
  const lines: { label: string; value: number }[] = [];
  let sumBorrow = 0;
  let sumSupply = 0;
  for (const s of supplyS) {
    const v = Number(d[s.key]);
    if (Number.isFinite(v) && v > 0) {
      lines.push({ label: `${s.token} · supply`, value: v });
      sumSupply += v;
    }
  }
  for (const s of borrowS) {
    const v = Number(d[s.key]);
    if (Number.isFinite(v) && v < 0) {
      lines.push({ label: `${s.token} · borrow`, value: v });
      sumBorrow += v;
    }
  }
  return { lines, sumBorrow, sumSupply };
}

/** X-axis: first 4 address chars + HF, rotated −45° (reading up‑right). */
function ObligationXAxisTick({
  x,
  y,
  payload,
  lookup,
}: {
  x: number;
  y: number;
  payload: { value: string };
  lookup: Map<string, ObligationBarDatum>;
}) {
  const row = lookup.get(payload.value);
  const u = row?.user?.trim() ?? "";
  const prefix = u.length > 0 ? u.slice(0, 4) : "—";
  const hf =
    row?.hf != null && Number.isFinite(row.hf) ? row.hf.toFixed(2) : "—";
  return (
    <g transform={`translate(${x},${y}) rotate(-45)`}>
      <text
        textAnchor="end"
        x={0}
        y={0}
        dy={4}
        fill="var(--text)"
        fontSize={10}
        className="mono"
      >
        {prefix}
      </text>
      <text
        textAnchor="end"
        x={0}
        y={0}
        dy={16}
        fill="var(--muted)"
        fontSize={9}
        className="mono"
      >
        ({hf})
      </text>
    </g>
  );
}

function buildObligationTokenColorMap(
  chart: MarketObligationBarsChart,
): Map<string, string> {
  const seen = new Set<string>();
  const order: string[] = [];
  const pushTok = (t: string) => {
    if (seen.has(t)) return;
    seen.add(t);
    order.push(t);
  };
  for (const s of chart.supply_series) pushTok(s.token);
  for (const s of chart.borrow_series) pushTok(s.token);
  order.sort((a, b) => a.localeCompare(b));
  const mp = new Map<string, string>();
  order.forEach((t, i) => mp.set(t, chartColor(i)));
  return mp;
}

export function ObligationStackedBarsLegend({
  chart,
}: {
  chart: MarketObligationBarsChart;
}) {
  const obligationTokenColorMap = useMemo(
    () => buildObligationTokenColorMap(chart),
    [chart],
  );
  const obligationLegendTokens = useMemo(
    () => [...obligationTokenColorMap.keys()],
    [obligationTokenColorMap],
  );
  if (!obligationLegendTokens.length) return null;
  return (
    <div className="mosaic-chart-legend" style={{ flexShrink: 0 }}>
      {obligationLegendTokens.map((t) => (
        <span
          key={t}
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
              background: obligationTokenColorMap.get(t),
              flexShrink: 0,
            }}
          />
          {t}
        </span>
      ))}
    </div>
  );
}

export type ObligationStackedBarsProps = {
  chart: MarketObligationBarsChart;
  pending?: boolean;
  /** Narrower bars / shorter axis for vault mosaic side panel. */
  compact?: boolean;
  /**
   * When set with `compact`, fixes ResponsiveContainer height to this value so a sibling chart
   * (e.g. collateral pie) can use the same pixel height for alignment.
   */
  compactPlotHeight?: number;
  /** Hide inline legend (e.g. render in grid row below chart). */
  omitLegend?: boolean;
};

export function ObligationStackedBars({
  chart,
  pending,
  compact = false,
  compactPlotHeight,
  omitLegend = false,
}: ObligationStackedBarsProps) {
  const obligationBarRows = useMemo((): ObligationBarDatum[] => {
    const list = chart?.rows ?? [];
    return list.map((z) => {
      const hfRaw = z.hf;
      const hf = ((): number | null => {
        if (hfRaw === null || hfRaw === undefined) return null;
        if (typeof hfRaw === "string") {
          const s = hfRaw.replace(/,/g, "").trim();
          if (s === "") return null;
          const n = Number(s);
          return Number.isFinite(n) ? n : null;
        }
        const n = Number(hfRaw);
        return Number.isFinite(n) ? n : null;
      })();
      const base: ObligationBarDatum = {
        obligation: typeof z.obligation === "string" ? z.obligation : "",
        user: typeof z.user === "string" ? z.user : "",
        label: typeof z.label === "string" ? z.label : "",
        market_name: typeof z.market_name === "string" ? z.market_name : "",
        hf,
      };
      for (const [k, v] of Object.entries(z)) {
        if (
          k === "obligation" ||
          k === "user" ||
          k === "label" ||
          k === "market_name" ||
          k === "hf"
        ) {
          continue;
        }
        if (typeof v === "number" && Number.isFinite(v)) {
          base[k] = v;
        }
      }
      return base;
    });
  }, [chart]);

  const obligationRowsByKey = useMemo(() => {
    const m = new Map<string, ObligationBarDatum>();
    for (const r of obligationBarRows) {
      if (r.obligation) m.set(r.obligation, r);
    }
    return m;
  }, [obligationBarRows]);

  /** Compact = vault mosaic: keep bars readable (was over-shrunk vs full markets panel). */
  const chartHeight = compact
    ? typeof compactPlotHeight === "number" &&
      Number.isFinite(compactPlotHeight) &&
      compactPlotHeight > 0
      ? Math.round(compactPlotHeight)
      : Math.max(248, Math.min(380, 168 + obligationBarRows.length * 36))
    : Math.max(400, Math.min(560, 360 + obligationBarRows.length * 4));

  const chartMinWidth = compact
    ? Math.max(300, obligationBarRows.length * 58)
    : Math.max(520, obligationBarRows.length * 56);

  const obligationTokenColorMap = useMemo(
    () => buildObligationTokenColorMap(chart),
    [chart],
  );

  const obligationLegendTokens = useMemo(() => {
    return [...obligationTokenColorMap.keys()];
  }, [obligationTokenColorMap]);

  /** Vault mosaic: tighter plot chrome so stacked bars scale up when ResponsiveContainer stretches. */
  const xMarginBottom = compact ? 48 : 88;

  const fixedPairHeight =
    compact &&
    typeof compactPlotHeight === "number" &&
    Number.isFinite(compactPlotHeight) &&
    compactPlotHeight > 0;

  return (
    <div
      className="market-token-bars-wrap"
      style={{
        display: "flex",
        flexDirection: "column",
        width: "100%",
        gap: 8,
        ...(compact && !fixedPairHeight ? { flex: 1, minHeight: 0, height: "100%" } : {}),
      }}
    >
      <div
        style={{
          overflowX: "auto",
          overflowY: "hidden",
          ...(fixedPairHeight
            ? {
                overscrollBehaviorY: "none",
                touchAction: "pan-x",
              }
            : {}),
          width: "100%",
          ...(compact && !fixedPairHeight
            ? { flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }
            : {}),
          opacity: pending ? 0.55 : 1,
          transition: "opacity 0.15s ease",
        }}
      >
        <div
          style={
            fixedPairHeight
              ? {
                  flexShrink: 0,
                  height: chartHeight,
                  width: "100%",
                  minWidth: chartMinWidth,
                  minHeight: 0,
                  overflow: "hidden",
                }
              : compact
                ? {
                    flex: 1,
                    minHeight: chartHeight,
                    height: "100%",
                    width: "100%",
                    minWidth: chartMinWidth,
                  }
                : { minWidth: chartMinWidth, height: chartHeight }
          }
        >
          <ResponsiveContainer width="100%" height="100%">
            <BarChart
              data={obligationBarRows}
              margin={{
                top: compact ? 4 : 12,
                right: compact ? 8 : 12,
                left: compact ? 2 : 4,
                bottom: xMarginBottom,
              }}
              barCategoryGap="18%"
              barGap={2}
            >
              <CartesianGrid
                strokeDasharray="3 3"
                stroke="var(--border)"
                vertical={false}
              />
              <XAxis
                type="category"
                dataKey="obligation"
                interval={0}
                height={compact ? 58 : 72}
                tickLine={false}
                axisLine={{ stroke: "var(--border)" }}
                tick={(props) => (
                  <ObligationXAxisTick {...props} lookup={obligationRowsByKey} />
                )}
              />
              <YAxis
                type="number"
                tickFormatter={(v) => axisUsd.format(v)}
                stroke="var(--muted)"
                tick={{ fill: "var(--muted)", fontSize: 11 }}
                width={compact ? 60 : 72}
              />
              <ReferenceLine
                y={0}
                stroke="var(--border-strong)"
                strokeWidth={1}
              />
              <Tooltip
                cursor={{ fill: "rgba(28, 27, 25, 0.04)" }}
                wrapperStyle={RECHARTS_TOOLTIP_WRAPPER_STYLE}
                content={({ active, payload }) => {
                  if (!active || !payload?.length) return null;
                  const d = payload[0]?.payload as ObligationBarDatum;
                  if (!d) return null;
                  const { lines, sumBorrow, sumSupply } =
                    obligationTooltipBreakdown(
                      d,
                      chart.supply_series,
                      chart.borrow_series,
                    );
                  const hf =
                    d.hf != null && Number.isFinite(d.hf)
                      ? d.hf.toFixed(3)
                      : "—";
                  return (
                    <div style={RECHARTS_TOOLTIP_CONTENT_STYLE}>
                      {d.market_name ? (
                        <div className="muted mono" style={{ fontSize: 11 }}>
                          {d.market_name}
                        </div>
                      ) : null}
                      <div className="mono" style={{ fontWeight: 600 }}>
                        {d.user.slice(0, 4)}
                        {d.user.length > 4 ? "…" : ""}
                      </div>
                      <div className="muted mono" style={{ fontSize: 11 }}>
                        {d.user}
                      </div>
                      <div style={{ marginTop: 6 }}>
                        Total supply {usd.format(sumSupply)}
                      </div>
                      <div>Total borrow {usd.format(Math.abs(sumBorrow))}</div>
                      <div>HF {hf}</div>
                      {lines.length ? (
                        <div
                          style={{
                            marginTop: 8,
                            borderTop: "1px solid var(--border)",
                            paddingTop: 6,
                          }}
                        >
                          {lines.map((ln) => (
                            <div
                              key={ln.label}
                              className="mono"
                              style={{ fontSize: 11 }}
                            >
                              {ln.label}: {usd.format(ln.value)}
                            </div>
                          ))}
                        </div>
                      ) : null}
                    </div>
                  );
                }}
              />
              {chart.borrow_series.map((s) => (
                <Bar
                  key={s.key}
                  dataKey={s.key}
                  name={s.token}
                  stackId="borrow"
                  legendType="none"
                  fill={
                    obligationTokenColorMap.get(s.token) ?? chartColor(0)
                  }
                  isAnimationActive={false}
                />
              ))}
              {chart.supply_series.map((s) => (
                <Bar
                  key={s.key}
                  dataKey={s.key}
                  name={s.token}
                  stackId="supply"
                  legendType="none"
                  fill={
                    obligationTokenColorMap.get(s.token) ?? chartColor(0)
                  }
                  isAnimationActive={false}
                />
              ))}
            </BarChart>
          </ResponsiveContainer>
        </div>
      </div>
      {!omitLegend && obligationLegendTokens.length > 0 ? (
        <div className="mosaic-chart-legend" style={{ flexShrink: 0 }}>
          {obligationLegendTokens.map((t) => (
            <span
              key={t}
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
                  background: obligationTokenColorMap.get(t),
                  flexShrink: 0,
                }}
              />
              {t}
            </span>
          ))}
        </div>
      ) : null}
    </div>
  );
}
