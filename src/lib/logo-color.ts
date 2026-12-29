// Pick the closest of the seven card tints from a site logo.
//
// Most logos are "dark text + one brand colour". We draw the icon small,
// ignore transparent / near-black / near-white pixels and take the
// chroma-weighted mean hue of what remains. A logo with no usable colour
// (black or white wordmark) maps to `gray`; `charcoal` stays a manual choice.
// The result is only a tint *key* — the light/dark pairs stay in theme.css,
// so contrast and dark mode are unchanged.

/** A card tint key, as stored in `note.color` / used by `.note-color-*`. */
export type TintKey =
  | "yellow"
  | "green"
  | "pink"
  | "purple"
  | "blue"
  | "gray";

/** Smallest chroma (max − min, 0–255) a pixel needs to count as coloured. */
const MIN_CHROMA = 30;
/** A logo whose coloured pixels are below this share of opaque pixels is monochrome. */
const MONOCHROME_SHARE = 0.06;

/** Maps a hue (0–360) to the nearest tint key. */
export function hueToTint(hue: number): TintKey {
  const h = ((hue % 360) + 360) % 360;
  if (h < 25 || h >= 300) return "pink";
  if (h < 75) return "yellow";
  if (h < 170) return "green";
  if (h < 250) return "blue";
  return "purple";
}

/**
 * The tint key for RGBA pixel data (row-major, 4 bytes per pixel).
 * `null` when every pixel is transparent (nothing to look at).
 */
export function tintFromRgba(data: ArrayLike<number>): TintKey | null {
  let opaque = 0;
  let chromatic = 0;
  let sinSum = 0;
  let cosSum = 0;
  for (let i = 0; i + 3 < data.length; i += 4) {
    const r = data[i];
    const g = data[i + 1];
    const b = data[i + 2];
    const a = data[i + 3];
    if (a < 128) continue;
    opaque += 1;
    const max = Math.max(r, g, b);
    const min = Math.min(r, g, b);
    const chroma = max - min;
    if (chroma < MIN_CHROMA || max < 60) continue;
    chromatic += 1;
    let hue: number;
    if (max === r) {
      hue = ((g - b) / chroma) % 6;
    } else if (max === g) {
      hue = (b - r) / chroma + 2;
    } else {
      hue = (r - g) / chroma + 4;
    }
    hue = (hue * 60 + 360) % 360;
    const rad = (hue * Math.PI) / 180;
    // Weight by chroma so a large pale area does not drown the brand colour.
    sinSum += Math.sin(rad) * chroma;
    cosSum += Math.cos(rad) * chroma;
  }
  if (opaque === 0) return null;
  if (chromatic === 0 || chromatic < Math.max(1, opaque * MONOCHROME_SHARE)) {
    return "gray";
  }
  const meanHue = ((Math.atan2(sinSum, cosSum) * 180) / Math.PI + 360) % 360;
  return hueToTint(meanHue);
}

/** In-memory results keyed by the logo's data URL (icons are already cached). */
const cache = new Map<string, TintKey | null>();
const inflight = new Map<string, Promise<TintKey | null>>();

async function computeTint(logoUrl: string): Promise<TintKey | null> {
  if (typeof document === "undefined" || typeof Image === "undefined") return null;
  const image = new Image();
  image.decoding = "async";
  image.src = logoUrl;
  await image.decode();
  const size = 16;
  const canvas = document.createElement("canvas");
  canvas.width = size;
  canvas.height = size;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return null;
  ctx.drawImage(image, 0, 0, size, size);
  const pixels = ctx.getImageData(0, 0, size, size).data;
  return tintFromRgba(pixels);
}

/** The tint key for a logo's data URL, or `null` when it cannot be read. */
export function tintForLogo(logoUrl: string | null | undefined): Promise<TintKey | null> {
  if (!logoUrl) return Promise.resolve(null);
  if (cache.has(logoUrl)) return Promise.resolve(cache.get(logoUrl) ?? null);
  const pending = inflight.get(logoUrl);
  if (pending) return pending;
  const promise = computeTint(logoUrl)
    .catch(() => null)
    .then((tint) => {
      cache.set(logoUrl, tint);
      inflight.delete(logoUrl);
      return tint;
    });
  inflight.set(logoUrl, promise);
  return promise;
}
