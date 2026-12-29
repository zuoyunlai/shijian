import { describe, expect, it } from "vitest";
import { hueToTint, tintFromRgba } from "./logo-color";

/** Builds RGBA pixel data from [r,g,b,a?] tuples. */
function pixels(...items: Array<[number, number, number, number?]>): number[] {
  return items.flatMap(([r, g, b, a = 255]) => [r, g, b, a]);
}

describe("logo color", () => {
  it("maps hue ranges onto the six auto tints (charcoal is never auto)", () => {
    expect(hueToTint(0)).toBe("pink");
    expect(hueToTint(350)).toBe("pink");
    expect(hueToTint(50)).toBe("yellow");
    expect(hueToTint(120)).toBe("green");
    expect(hueToTint(210)).toBe("blue");
    expect(hueToTint(275)).toBe("purple");
    expect(hueToTint(310)).toBe("pink");
  });

  it("picks the brand colour out of a black-and-blue logo", () => {
    // Mostly black text plus a few saturated blue pixels.
    const data = pixels(
      [0, 0, 0],
      [20, 20, 20],
      [10, 10, 10],
      [255, 255, 255],
      [37, 99, 235],
      [37, 99, 235],
      [37, 99, 235],
    );
    expect(tintFromRgba(data)).toBe("blue");
  });

  it("maps monochrome logos to gray", () => {
    expect(tintFromRgba(pixels([0, 0, 0], [255, 255, 255], [128, 128, 128]))).toBe(
      "gray",
    );
    // One stray tinted pixel is not a brand colour.
    const nearlyMono = pixels(
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
      [200, 30, 30],
    );
    expect(tintFromRgba(nearlyMono)).toBe("gray");
  });

  it("ignores transparent pixels and reports fully transparent images as null", () => {
    expect(tintFromRgba(pixels([0, 0, 0, 0], [255, 0, 0, 0]))).toBeNull();
    // A red brand mark on a transparent background.
    expect(tintFromRgba(pixels([220, 40, 60], [0, 0, 0, 0]))).toBe("pink");
  });

  it("handles green and purple brand colours", () => {
    expect(tintFromRgba(pixels([30, 160, 80], [40, 170, 90]))).toBe("green");
    expect(tintFromRgba(pixels([130, 80, 220], [120, 70, 210]))).toBe("purple");
  });
});
