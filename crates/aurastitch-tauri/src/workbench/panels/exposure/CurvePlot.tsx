/** Dark grid + accent curve plot. Pure SVG, deterministic. */
export function CurvePlot(props: {
  /** Curve samples in [0,1]; linear identity when omitted. */
  samples?: number[] | null;
  width: number;
  height: number;
  label: string;
}) {
  const w = props.width;
  const h = props.height;
  const cols = 8;
  const rows = 5;
  const samples = props.samples && props.samples.length >= 2 ? props.samples : null;
  const points = samples
    ? samples
        .map((value, index) => {
          const x = (index / (samples!.length - 1)) * w;
          const y = h - Math.min(1, Math.max(0, value)) * h;
          return `${x.toFixed(2)},${y.toFixed(2)}`;
        })
        .join(" ")
    : null;
  return (
    <figure className="pt-exposure-plot" data-testid={props.label} aria-label={props.label}>
      <svg
        width={w}
        height={h}
        viewBox={`0 0 ${w} ${h}`}
        role="img"
        aria-label={props.label}
        data-curve={points ? "stored" : "empty"}
      >
        <rect width={w} height={h} fill="var(--pt-canvas-bg)" />
        {Array.from({ length: cols + 1 }, (_, i) => (
          <line
            key={`v${i}`}
            x1={(i * w) / cols}
            y1={0}
            x2={(i * w) / cols}
            y2={h}
            stroke="var(--pt-separator)"
            strokeWidth={1}
          />
        ))}
        {Array.from({ length: rows + 1 }, (_, i) => (
          <line
            key={`h${i}`}
            x1={0}
            y1={(i * h) / rows}
            x2={w}
            y2={(i * h) / rows}
            stroke="var(--pt-separator)"
            strokeWidth={1}
          />
        ))}
        {points ? (
          <polyline points={points} fill="none" stroke="var(--pt-active-mark)" strokeWidth={1.5} />
        ) : (
          <line
            x1={0}
            y1={h}
            x2={w}
            y2={0}
            stroke="var(--pt-fg-dim)"
            strokeWidth={1}
            strokeDasharray="3 3"
          />
        )}
      </svg>
    </figure>
  );
}
