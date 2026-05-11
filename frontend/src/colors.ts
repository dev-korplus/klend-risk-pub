/** Grayscale + cool neutrals — reads like halftone / data plot on light paper */
export const CHART_INK = [
  "#1c1917",
  "#44403c",
  "#57534e",
  "#78716c",
  "#a8a29e",
  "#334155",
  "#475569",
  "#64748b",
  "#292524",
  "#57534e",
];

export function chartColor(i: number): string {
  return CHART_INK[i % CHART_INK.length]!;
}
