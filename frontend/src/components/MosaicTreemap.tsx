import { useMemo, type JSX, type ReactElement } from "react";
import { ResponsiveContainer, Treemap } from "recharts";

export type MosaicLeaf = {
  name: string;
  size: number;
  supply_usd: number;
  borrow_usd: number;
};

type TreemapNodeProps = Record<string, unknown>;

const usdFmt = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
  notation: "compact",
  maximumFractionDigits: 1,
});

/**
 * Recharts calls `content` as `content(nodeProps)` (not as a component), so this must not use hooks.
 * `omitSvgTitle` is threaded in by `LiquidityTreemap` via a wrapper that returns this element.
 */
function MosaicLeafCell(
  props: TreemapNodeProps & { omitSvgTitle?: boolean },
): JSX.Element | null {
  const omitSvgTitle = props.omitSvgTitle === true;
  const x = Number(props.x);
  const y = Number(props.y);
  const width = Number(props.width);
  const height = Number(props.height);
  const name = String(props.name ?? "");
  const payload = props.payload as MosaicLeaf | undefined;
  const index = Number(props.index ?? 0);

  if (!Number.isFinite(width) || !Number.isFinite(height) || width < 2 || height < 2) {
    return null;
  }

  const min = Math.min(width, height);
  const rawTotal =
    payload != null
      ? Number(payload.supply_usd) + Number(payload.borrow_usd)
      : Number(props.value);
  const totalNum = Number.isFinite(rawTotal) ? rawTotal : 0;
  const sub = usdFmt.format(totalNum);

  const pad = 8;
  const availW = Math.max(width - pad * 2, 16);
  const availH = Math.max(height - pad * 2, 10);

  const baseTitle = min > 52 ? 13 : min > 36 ? 11 : min > 28 ? 10 : 9;
  const maxChars = Math.max(3, Math.floor(availW / (baseTitle * 0.52)));
  const label =
    name.length > maxChars ? `${name.slice(0, Math.max(maxChars - 1, 3))}…` : name;

  const fontTitle = Math.max(
    7,
    Math.min(
      baseTitle,
      Math.floor(availW / Math.max(label.length * 0.55, 2.8)),
    ),
  );
  const subSize = Math.max(6, Math.min(9, fontTitle - 1));
  const showSub = min > 30 && availH > fontTitle + subSize + 6;
  const cx = x + width / 2;
  const cy = y + height / 2;

  const fill = index % 2 === 0 ? "var(--treemap-a)" : "var(--treemap-b)";

  const cell = (
    <rect
      x={x}
      y={y}
      width={width}
      height={height}
      fill={fill}
      stroke="var(--treemap-stroke)"
      strokeWidth={1}
      vectorEffect="non-scaling-stroke"
    />
  );

  if (min < 22) {
    return (
      <g className="treemap-mini">
        {cell}
        {!omitSvgTitle ? <title>{`${name} · ${sub}`}</title> : null}
        <text
          x={cx}
          y={cy}
          textAnchor="middle"
          dominantBaseline="middle"
          fill="var(--muted)"
          fontSize={9}
          className="mono"
        >
          {name.slice(0, 3)}
        </text>
      </g>
    );
  }

  return (
    <g className="treemap-cell-label">
      {cell}
      {!omitSvgTitle ? (
        <title>
          {name}
          {payload
            ? ` · supply ${usdFmt.format(payload.supply_usd)} · borrow ${usdFmt.format(payload.borrow_usd)}`
            : ""}
        </title>
      ) : null}
      <text
        x={cx}
        y={cy - (showSub ? fontTitle * 0.52 : 0)}
        textAnchor="middle"
        dominantBaseline="middle"
        fill="var(--text)"
        fontSize={fontTitle}
        fontWeight={600}
        className="mono treemap-tick"
      >
        {label}
      </text>
      {showSub ? (
        <text
          x={cx}
          y={cy + fontTitle * 0.72}
          textAnchor="middle"
          dominantBaseline="middle"
          fill="var(--muted)"
          fontSize={subSize}
          className="mono treemap-sub"
        >
          {sub}
        </text>
      ) : null}
    </g>
  );
}

export function LiquidityTreemap({
  data,
  omitSvgTitle = false,
}: {
  data: MosaicLeaf[];
  omitSvgTitle?: boolean;
}) {
  const renderContent = useMemo(
    () => (nodeProps: TreemapNodeProps) => (
      <MosaicLeafCell {...nodeProps} omitSvgTitle={omitSvgTitle} />
    ),
    [omitSvgTitle],
  );

  return (
    <ResponsiveContainer width="100%" height="100%">
      <Treemap
        data={data}
        dataKey="size"
        nameKey="name"
        aspectRatio={4 / 3}
        stroke="transparent"
        fill="transparent"
        isAnimationActive={false}
        // Recharts types only list `ReactElement`; runtime accepts `(props) => element`.
        content={renderContent as unknown as ReactElement}
      />
    </ResponsiveContainer>
  );
}
