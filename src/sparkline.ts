import type { DisplayMode, HistoryPoint } from "./types";

export function renderSparkline(
  points: HistoryPoint[],
  displayMode: DisplayMode,
  providerId: string,
): string {
  if (points.length < 2) {
    return `<span class="spark-empty">collecting history</span>`;
  }
  const w = 104;
  const h = 22;
  const padX = 2;
  const padY = 3;
  const minTs = points[0].ts;
  const maxTs = points[points.length - 1].ts;
  const span = Math.max(1, maxTs - minTs);

  const coords = points.map((pt, i) => {
    const x =
      span > 1
        ? padX + ((pt.ts - minTs) / span) * (w - padX * 2)
        : padX + (i / (points.length - 1)) * (w - padX * 2);
    const val = displayMode === "remaining" ? pt.remaining_percent : pt.used_percent;
    const clamped = Math.max(0, Math.min(100, val));
    const y = h - padY - (clamped / 100) * (h - padY * 2);
    return { x, y };
  });

  const linePoints = coords.map((c) => `${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(" ");
  const first = coords[0];
  const last = coords[coords.length - 1];
  const areaPath =
    `M ${first.x.toFixed(1)},${(h - padY).toFixed(1)} ` +
    coords.map((c) => `L ${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(" ") +
    ` L ${last.x.toFixed(1)},${(h - padY).toFixed(1)} Z`;

  return `
    <svg
      class="sparkline spark-${providerId}"
      viewBox="0 0 ${w} ${h}"
      width="${w}"
      height="${h}"
      role="img"
      aria-label="Recent 48 hour quota trend"
    >
      <path class="spark-area" d="${areaPath}" />
      <polyline
        class="spark-line"
        fill="none"
        stroke-width="1.6"
        stroke-linecap="round"
        stroke-linejoin="round"
        points="${linePoints}"
      />
      <circle class="spark-dot" cx="${last.x.toFixed(1)}" cy="${last.y.toFixed(1)}" r="2.2" />
    </svg>
  `;
}
