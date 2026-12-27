/** WCAG relative luminance of `#rrggbb`, null if it is not such a colour. */
function luminance(hex: string): number | null {
  const m = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex);
  if (!m) return null;
  const [r, g, b] = m.slice(1).map((h) => {
    const c = parseInt(h, 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** WCAG contrast of two luminances. */
const contrast = (a: number, b: number) => (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);

/** `hex` as text on this theme's surfaces, null where it has less than 4.5:1 (the theme's own accent
 *  is used then). Measured on the surface nearest to text: parchment in light, tile-2 in dark. */
export function accentText(hex: string, dark: boolean): string | null {
  const l = luminance(hex);
  return l !== null && contrast(l, luminance(dark ? "#2a2a2c" : "#f5f5f7")!) >= 4.5 ? hex : null;
}

/** Text colour on a fill of `hex`: black or white, whichever has the higher WCAG contrast. */
export function onAccent(hex: string): "#000000" | "#ffffff" | null {
  const l = luminance(hex);
  if (l === null) return null;
  return contrast(l, 0) > contrast(l, 1) ? "#000000" : "#ffffff";
}
