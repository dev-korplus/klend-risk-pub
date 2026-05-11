import type { CSSProperties } from "react";

/**
 * Shared Recharts tooltip box: use as `contentStyle` on `<Tooltip />` and the same object for
 * custom `content={...}` root `<div style={...}>`.
 */
export const RECHARTS_TOOLTIP_CONTENT_STYLE: CSSProperties = {
  background: "var(--panel-solid)",
  border: "1px solid var(--border)",
  borderRadius: 4,
  color: "var(--text)",
  fontFamily: "var(--font-mono)",
  fontSize: 12,
  lineHeight: 1.35,
  boxShadow: "0 10px 28px rgba(28, 27, 25, 0.08)",
  boxSizing: "border-box",
  width: "min(280px, calc(100vw - 24px))",
  minWidth: "min(280px, calc(100vw - 24px))",
  maxWidth: "min(280px, calc(100vw - 24px))",
  minHeight: 58,
  padding: "12px 14px",
  whiteSpace: "normal",
  wordBreak: "break-word",
};

export const RECHARTS_TOOLTIP_WRAPPER_STYLE: CSSProperties = {
  outline: "none",
  zIndex: 60,
};
