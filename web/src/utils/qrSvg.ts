/** Pure TypeScript ISO/IEC 18004 QR Code SVG path generator (Byte mode, ECC Level L, V1–V10). */

const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
(() => {
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) {
    GF_EXP[i] = GF_EXP[i - 255];
  }
})();

function gfMul(a: number, b: number): number {
  if (a === 0 || b === 0) return 0;
  return GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function rsGenerator(degree: number): Uint8Array {
  let poly = new Uint8Array([1]);
  for (let i = 0; i < degree; i++) {
    const next = new Uint8Array(poly.length + 1);
    const root = GF_EXP[i];
    for (let j = 0; j < poly.length; j++) {
      next[j] ^= poly[j];
      next[j + 1] ^= gfMul(poly[j], root);
    }
    poly = next;
  }
  return poly;
}

function rsRemainder(data: Uint8Array, ecCount: number): Uint8Array {
  const gen = rsGenerator(ecCount);
  const work = new Uint8Array(data.length + ecCount);
  work.set(data, 0);
  for (let i = 0; i < data.length; i++) {
    const coef = work[i];
    if (coef !== 0) {
      for (let j = 1; j < gen.length; j++) {
        work[i + j] ^= gfMul(gen[j], coef);
      }
    }
  }
  return work.slice(data.length);
}

interface VersionSpec {
  ver: number;
  dataBytes: number;
  ecPerBlock: number;
  g1Blocks: number;
  g1Data: number;
  g2Blocks: number;
  g2Data: number;
  remBits: number;
  align: number[];
}

const VERSIONS_L: VersionSpec[] = [
  { ver: 1, dataBytes: 19, ecPerBlock: 7, g1Blocks: 1, g1Data: 19, g2Blocks: 0, g2Data: 0, remBits: 0, align: [] },
  { ver: 2, dataBytes: 34, ecPerBlock: 10, g1Blocks: 1, g1Data: 34, g2Blocks: 0, g2Data: 0, remBits: 7, align: [6, 18] },
  { ver: 3, dataBytes: 55, ecPerBlock: 15, g1Blocks: 1, g1Data: 55, g2Blocks: 0, g2Data: 0, remBits: 7, align: [6, 22] },
  { ver: 4, dataBytes: 80, ecPerBlock: 20, g1Blocks: 1, g1Data: 80, g2Blocks: 0, g2Data: 0, remBits: 7, align: [6, 26] },
  { ver: 5, dataBytes: 108, ecPerBlock: 26, g1Blocks: 1, g1Data: 108, g2Blocks: 0, g2Data: 0, remBits: 7, align: [6, 30] },
  { ver: 6, dataBytes: 136, ecPerBlock: 18, g1Blocks: 2, g1Data: 68, g2Blocks: 0, g2Data: 0, remBits: 7, align: [6, 34] },
  { ver: 7, dataBytes: 156, ecPerBlock: 20, g1Blocks: 2, g1Data: 78, g2Blocks: 0, g2Data: 0, remBits: 0, align: [6, 22, 38] },
  { ver: 8, dataBytes: 194, ecPerBlock: 24, g1Blocks: 2, g1Data: 97, g2Blocks: 0, g2Data: 0, remBits: 0, align: [6, 24, 42] },
  { ver: 9, dataBytes: 232, ecPerBlock: 30, g1Blocks: 2, g1Data: 116, g2Blocks: 0, g2Data: 0, remBits: 0, align: [6, 26, 46] },
  { ver: 10, dataBytes: 274, ecPerBlock: 18, g1Blocks: 2, g1Data: 68, g2Blocks: 2, g2Data: 69, remBits: 0, align: [6, 28, 50] }
];

function encodeCodewords(bytes: Uint8Array, spec: VersionSpec): number[] {
  const bits: number[] = [];
  const pushBits = (val: number, len: number) => {
    for (let i = len - 1; i >= 0; i--) bits.push((val >> i) & 1);
  };
  // Byte mode (0100) + 8-bit length (versions 1-9) / 16-bit length (version 10+)
  pushBits(0b0100, 4);
  pushBits(bytes.length, spec.ver >= 10 ? 16 : 8);
  for (const b of bytes) pushBits(b, 8);

  const capBits = spec.dataBytes * 8;
  const term = Math.min(4, capBits - bits.length);
  pushBits(0, term);
  while (bits.length % 8 !== 0) bits.push(0);

  const data = new Uint8Array(spec.dataBytes);
  for (let i = 0; i < bits.length; i += 8) {
    let byte = 0;
    for (let b = 0; b < 8; b++) byte = (byte << 1) | bits[i + b];
    data[i / 8] = byte;
  }
  const padBytes = [0xec, 0x11];
  for (let idx = bits.length / 8, p = 0; idx < spec.dataBytes; idx++, p++) {
    data[idx] = padBytes[p % 2];
  }

  const dataBlocks: Uint8Array[] = [];
  const ecBlocks: Uint8Array[] = [];
  let cursor = 0;
  for (let i = 0; i < spec.g1Blocks; i++) {
    const blk = data.slice(cursor, cursor + spec.g1Data);
    dataBlocks.push(blk);
    ecBlocks.push(rsRemainder(blk, spec.ecPerBlock));
    cursor += spec.g1Data;
  }
  for (let i = 0; i < spec.g2Blocks; i++) {
    const blk = data.slice(cursor, cursor + spec.g2Data);
    dataBlocks.push(blk);
    ecBlocks.push(rsRemainder(blk, spec.ecPerBlock));
    cursor += spec.g2Data;
  }

  const outBits: number[] = [];
  const emitByte = (b: number) => {
    for (let i = 7; i >= 0; i--) outBits.push((b >> i) & 1);
  };
  const maxData = Math.max(spec.g1Data, spec.g2Data);
  for (let col = 0; col < maxData; col++) {
    for (const blk of dataBlocks) {
      if (col < blk.length) emitByte(blk[col]);
    }
  }
  for (let col = 0; col < spec.ecPerBlock; col++) {
    for (const ec of ecBlocks) emitByte(ec[col]);
  }
  for (let i = 0; i < spec.remBits; i++) outBits.push(0);
  return outBits;
}

function maskBit(mask: number, r: number, c: number): boolean {
  switch (mask) {
    case 0: return (r + c) % 2 === 0;
    case 1: return r % 2 === 0;
    case 2: return c % 3 === 0;
    case 3: return (r + c) % 3 === 0;
    case 4: return (Math.floor(r / 2) + Math.floor(c / 3)) % 2 === 0;
    case 5: return ((r * c) % 2 + (r * c) % 3) === 0;
    case 6: return (((r * c) % 2 + (r * c) % 3) % 2) === 0;
    default: return (((r + c) % 2 + (r * c) % 3) % 2) === 0;
  }
}

function formatBits(mask: number): number {
  const data = (0b01 << 3) | mask;
  let rem = data << 10;
  for (let i = 14; i >= 10; i--) {
    if ((rem >> i) & 1) rem ^= 0x537 << (i - 10);
  }
  return ((data << 10) | rem) ^ 0x5412;
}

function versionBits(ver: number): number {
  let rem = ver << 12;
  for (let i = 17; i >= 12; i--) {
    if ((rem >> i) & 1) rem ^= 0x1f25 << (i - 12);
  }
  return (ver << 12) | rem;
}

function buildMatrix(spec: VersionSpec, stream: number[], mask: number): Uint8Array {
  const size = spec.ver * 4 + 17;
  const mat = new Uint8Array(size * size);
  const fnMask = new Uint8Array(size * size);
  const setFn = (r: number, c: number, dark: boolean) => {
    if (r >= 0 && r < size && c >= 0 && c < size) {
      mat[r * size + c] = dark ? 1 : 0;
      fnMask[r * size + c] = 1;
    }
  };
  const placeFinder = (r0: number, c0: number) => {
    for (let dr = -1; dr <= 7; dr++) {
      for (let dc = -1; dc <= 7; dc++) {
        const inBox = dr >= 0 && dr <= 6 && dc >= 0 && dc <= 6;
        const dark =
          inBox &&
          (dr === 0 || dr === 6 || dc === 0 || dc === 6 || (dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4));
        setFn(r0 + dr, c0 + dc, dark);
      }
    }
  };
  placeFinder(0, 0);
  placeFinder(0, size - 7);
  placeFinder(size - 7, 0);

  for (const ar of spec.align) {
    for (const ac of spec.align) {
      if (fnMask[ar * size + ac]) continue;
      for (let dr = -2; dr <= 2; dr++) {
        for (let dc = -2; dc <= 2; dc++) {
          const dark = Math.abs(dr) === 2 || Math.abs(dc) === 2 || (dr === 0 && dc === 0);
          setFn(ar + dr, ac + dc, dark);
        }
      }
    }
  }

  for (let i = 8; i < size - 8; i++) {
    setFn(6, i, i % 2 === 0);
    setFn(i, 6, i % 2 === 0);
  }
  setFn(4 * spec.ver + 9, 8, true);

  const fmt = formatBits(mask);
  for (let i = 0; i < 15; i++) {
    const dark = ((fmt >> i) & 1) === 1;
    if (i < 6) setFn(i, 8, dark);
    else if (i < 8) setFn(i + 1, 8, dark);
    else setFn(size - 15 + i, 8, dark);

    if (i < 8) setFn(8, size - 1 - i, dark);
    else if (i < 9) setFn(8, 7, dark);
    else setFn(8, 14 - i, dark);
  }

  if (spec.ver >= 7) {
    const vb = versionBits(spec.ver);
    for (let i = 0; i < 18; i++) {
      const dark = ((vb >> i) & 1) === 1;
      const r = Math.floor(i / 3);
      const c = size - 11 + (i % 3);
      setFn(r, c, dark);
      setFn(c, r, dark);
    }
  }

  let bitIdx = 0;
  let dirUp = true;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let step = 0; step < size; step++) {
      const r = dirUp ? size - 1 - step : step;
      for (const c of [right, right - 1]) {
        const idx = r * size + c;
        if (fnMask[idx]) continue;
        const bit = bitIdx < stream.length ? stream[bitIdx++] : 0;
        mat[idx] = (bit ^ (maskBit(mask, r, c) ? 1 : 0)) & 1;
      }
    }
    dirUp = !dirUp;
  }
  return mat;
}

function penaltyScore(mat: Uint8Array, size: number): number {
  let score = 0;
  for (let r = 0; r < size; r++) {
    let runLen = 1;
    for (let c = 1; c < size; c++) {
      if (mat[r * size + c] === mat[r * size + c - 1]) runLen += 1;
      else {
        if (runLen >= 5) score += 3 + (runLen - 5);
        runLen = 1;
      }
    }
    if (runLen >= 5) score += 3 + (runLen - 5);
  }
  for (let c = 0; c < size; c++) {
    let runLen = 1;
    for (let r = 1; r < size; r++) {
      if (mat[r * size + c] === mat[(r - 1) * size + c]) runLen += 1;
      else {
        if (runLen >= 5) score += 3 + (runLen - 5);
        runLen = 1;
      }
    }
    if (runLen >= 5) score += 3 + (runLen - 5);
  }
  for (let r = 0; r < size - 1; r++) {
    for (let c = 0; c < size - 1; c++) {
      const v = mat[r * size + c];
      if (v === mat[r * size + c + 1] && v === mat[(r + 1) * size + c] && v === mat[(r + 1) * size + c + 1]) {
        score += 3;
      }
    }
  }
  return score;
}

/** Encodes `text` into a crisp SVG viewBox & merged path for resolution-independent QR rendering. */
export function buildQrSvg(text: string): { size: number; viewBox: string; path: string } | null {
  const bytes = new TextEncoder().encode(text);
  // Reserve 2 bytes for mode/len header (3 bytes for v10).
  const spec = VERSIONS_L.find((v) => bytes.length + (v.ver >= 10 ? 3 : 2) <= v.dataBytes);
  if (!spec) return null;

  const size = spec.ver * 4 + 17;
  const stream = encodeCodewords(bytes, spec);
  let bestMask = 0;
  let bestScore = Infinity;
  let bestMat: Uint8Array | null = null;
  for (let mask = 0; mask < 8; mask++) {
    const mat = buildMatrix(spec, stream, mask);
    const sc = penaltyScore(mat, size);
    if (sc < bestScore) {
      bestScore = sc;
      bestMask = mask;
      bestMat = mat;
    }
  }
  const finalMat = bestMat ?? buildMatrix(spec, stream, bestMask);
  const parts: string[] = [];
  for (let r = 0; r < size; r++) {
    for (let c = 0; c < size; c++) {
      if (finalMat[r * size + c]) parts.push(`M${c},${r}h1v1h-1z`);
    }
  }
  return {
    size,
    viewBox: `-4 -4 ${size + 8} ${size + 8}`,
    path: parts.join("")
  };
}
