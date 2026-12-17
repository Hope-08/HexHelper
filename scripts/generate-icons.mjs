// 生成 Tauri 所需的干净几何六边形 HUD 图标（PNG + ICO），不依赖外部图形库。
import { deflateSync } from "node:zlib";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = dirname(fileURLToPath(import.meta.url));
const outDir = resolve(scriptDir, "..", "apps", "overlay", "src-tauri", "icons");
mkdirSync(outDir, { recursive: true });

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) {
      c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const typeBuf = Buffer.from(type, "ascii");
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([length, typeBuf, data, crc]);
}

function encodePng(size, rgba) {
  const signature = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;
  const stride = size * 4;
  const raw = Buffer.alloc((stride + 1) * size);
  for (let y = 0; y < size; y++) {
    const rowStart = y * (stride + 1);
    raw[rowStart] = 0;
    rgba.copy(raw, rowStart + 1, y * stride, (y + 1) * stride);
  }
  const idat = deflateSync(raw, { level: 9 });
  return Buffer.concat([
    signature,
    chunk("IHDR", ihdr),
    chunk("IDAT", idat),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

function hexDistance(u, v, cx, cy, radius) {
  // 平顶六边形：沿 x 方向展开
  const dx = Math.abs(u - cx);
  const dy = Math.abs(v - cy);
  const k = Math.sqrt(3) / 2;
  return Math.max(dx * k + dy * 0.5, dy) - radius * k;
}

function roundedRectInside(u, v, margin, radius) {
  const x = u - 0.5;
  const y = v - 0.5;
  const half = 0.5 - margin;
  const qx = Math.abs(x) - (half - radius);
  const qy = Math.abs(y) - (half - radius);
  const ax = Math.max(qx, 0);
  const ay = Math.max(qy, 0);
  const outside = Math.hypot(ax, ay) + Math.min(Math.max(qx, qy), 0) - radius;
  return outside <= 0;
}

function sample(u, v) {
  if (!roundedRectInside(u, v, 0.03, 0.2)) {
    return [0, 0, 0, 0];
  }
  // 背景：深蓝渐变
  const t = Math.min(1, Math.max(0, (u + v) / 2));
  let r = Math.round(11 + t * 10);
  let g = Math.round(22 + t * 16);
  let b = Math.round(38 + t * 24);
  let a = 255;

  // 左上高光描边
  if (!roundedRectInside(u, v, 0.09, 0.16)) {
    r = 30;
    g = 64;
    b = 92;
  }

  const hex = hexDistance(u, v, 0.5, 0.5, 0.33);
  if (hex <= 0) {
    r = 56;
    g = 189;
    b = 248;
    if (hex <= -0.07) {
      r = 8;
      g = 17;
      b = 30;
      if (hex <= -0.14) {
        r = 245;
        g = 158;
        b = 11;
        if (hex <= -0.225) {
          r = 8;
          g = 17;
          b = 30;
        }
      }
    }
  }
  return [r, g, b, a];
}

function render(size) {
  const rgba = Buffer.alloc(size * size * 4);
  const samples = 4;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let sumR = 0;
      let sumG = 0;
      let sumB = 0;
      let sumA = 0;
      for (let sy = 0; sy < samples; sy++) {
        for (let sx = 0; sx < samples; sx++) {
          const u = (x + (sx + 0.5) / samples) / size;
          const v = (y + (sy + 0.5) / samples) / size;
          const [r, g, b, a] = sample(u, v);
          sumR += r * a;
          sumG += g * a;
          sumB += b * a;
          sumA += a;
        }
      }
      const offset = (y * size + x) * 4;
      const total = samples * samples;
      const alpha = sumA / total;
      if (alpha > 0) {
        rgba[offset] = Math.round(sumR / sumA);
        rgba[offset + 1] = Math.round(sumG / sumA);
        rgba[offset + 2] = Math.round(sumB / sumA);
        rgba[offset + 3] = Math.round(alpha);
      }
    }
  }
  return encodePng(size, rgba);
}

function encodeIco(pngEntries) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(pngEntries.length, 4);
  const directory = Buffer.alloc(16 * pngEntries.length);
  let offset = 6 + directory.length;
  pngEntries.forEach(({ size, data }, index) => {
    const entry = index * 16;
    directory[entry] = size >= 256 ? 0 : size;
    directory[entry + 1] = size >= 256 ? 0 : size;
    directory[entry + 2] = 0;
    directory[entry + 3] = 0;
    directory.writeUInt16LE(1, entry + 4);
    directory.writeUInt16LE(32, entry + 6);
    directory.writeUInt32LE(data.length, entry + 8);
    directory.writeUInt32LE(offset, entry + 12);
    offset += data.length;
  });
  return Buffer.concat([header, directory, ...pngEntries.map((entry) => entry.data)]);
}

const outputs = [
  ["32x32.png", 32],
  ["128x128.png", 128],
  ["128x128@2x.png", 256],
  ["icon.png", 512],
];
for (const [name, size] of outputs) {
  const png = render(size);
  writeFileSync(join(outDir, name), png);
  console.log(`generated ${name} (${size}x${size}, ${png.length} bytes)`);
}
const icoSizes = [16, 32, 48, 64, 128, 256];
const ico = encodeIco(icoSizes.map((size) => ({ size, data: render(size) })));
writeFileSync(join(outDir, "icon.ico"), ico);
console.log(`generated icon.ico (${icoSizes.join(",")}, ${ico.length} bytes)`);
