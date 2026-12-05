import { effect } from "@epoch32/visage";

/**
 * Renders a square QR matrix (`'#'` = dark module, `'.'` = light module) onto a crisp
 * white-bordered canvas so iOS and Android WireGuard apps scan cleanly even on dark themes.
 */
export function QrCode({ rows, size = 240 }: { rows: () => string[]; size?: number }) {
  let canvasRef: HTMLCanvasElement | null = null;

  function draw() {
    const el = canvasRef;
    const matrix = rows();
    if (!el || !matrix.length) return;
    const n = matrix.length;
    const quiet = 3;
    const totalMods = n + quiet * 2;
    const scale = Math.max(2, Math.floor(size / totalMods));
    const px = totalMods * scale;
    el.width = px;
    el.height = px;
    const ctx = el.getContext("2d");
    if (!ctx) return;
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, px, px);
    ctx.fillStyle = "#111111";
    for (let r = 0; r < n; r++) {
      const line = matrix[r];
      for (let c = 0; c < line.length; c++) {
        if (line[c] === "#") {
          ctx.fillRect((c + quiet) * scale, (r + quiet) * scale, scale, scale);
        }
      }
    }
  }

  effect(() => {
    rows();
    queueMicrotask(draw);
  });

  return (
    <div
      style="display: inline-flex; padding: 12px; background: #ffffff; border-radius: 12px; border: 1px solid var(--border)"
    >
      <canvas
        ref={(el: HTMLCanvasElement | null) => {
          canvasRef = el;
          draw();
        }}
        style="display: block; image-rendering: pixelated"
      />
    </div>
  );
}
