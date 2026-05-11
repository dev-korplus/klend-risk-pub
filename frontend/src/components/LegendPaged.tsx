import { useEffect, useState } from "react";
import { chartColor } from "../colors";

const PAGE_SZ = 8;

export function LegendPaged({
  items,
  active,
  toggle,
  onShowAll,
  detailFor,
}: {
  items: readonly string[];
  active: ReadonlySet<string>;
  toggle: (id: string) => void;
  onShowAll?: () => void;
  /** Extra line per item (e.g. formatted USD). */
  detailFor?: (id: string) => string | undefined;
}) {
  const pages = Math.max(1, Math.ceil(items.length / PAGE_SZ));
  const [page, setPage] = useState(0);

  useEffect(() => {
    setPage((p) => Math.min(p, pages - 1));
  }, [pages, items.join("|")]);

  const i0 = Math.min(page, pages - 1) * PAGE_SZ;
  const slice = items.slice(i0, i0 + PAGE_SZ);

  return (
    <div className="legend-paged">
      <div className="legend-nav">
        {onShowAll ? (
          <button type="button" className="cyber-mini" onClick={onShowAll}>
            show all
          </button>
        ) : null}
        <button
          type="button"
          className="cyber-mini"
          aria-label="prev"
          disabled={pages <= 1}
          onClick={() => setPage((p) => Math.max(0, p - 1))}
        >
          ‹
        </button>
        <span className="mono legend-meta muted">
          {Math.min(page, pages - 1) + 1}/{pages}
        </span>
        <button
          type="button"
          className="cyber-mini"
          aria-label="next"
          disabled={pages <= 1}
          onClick={() => setPage((p) => Math.min(pages - 1, p + 1))}
        >
          ›
        </button>
      </div>
      <div className="legend-toggles">
        {slice.map((id, j) => {
          const gi = items.indexOf(id);
          const on = active.has(id);
          return (
            <button
              key={id}
              type="button"
              className={`legend-pill mono ${on ? "on" : "off"}`}
              onClick={() => toggle(id)}
            >
              <span
                className="dot"
                aria-hidden
                style={{
                  background: chartColor(gi >= 0 ? gi : j),
                  opacity: on ? 1 : 0.32,
                  boxShadow: on
                    ? "inset 0 0 0 1px rgba(255,255,255,0.35)"
                    : "none",
                }}
              />
              <span className="legend-name-stack">
                <span className="legend-name">{id}</span>
                {detailFor?.(id) ? (
                  <span className="legend-detail mono muted">
                    {detailFor(id)}
                  </span>
                ) : null}
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
}
