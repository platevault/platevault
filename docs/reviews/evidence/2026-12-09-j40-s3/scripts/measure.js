// In-page measurement helpers. Colours parse through a canvas, so oklch and alpha resolve the way Chromium paints them.
window.__M__ = (() => {
  const cv = document.createElement("canvas"); cv.width = cv.height = 1
  const ctx = cv.getContext("2d", { willReadFrequently: true })
  const rgba = (css) => {
    if (!css || css === "transparent" || css === "none") return [0, 0, 0, 0]
    ctx.clearRect(0, 0, 1, 1); ctx.fillStyle = "#000"; ctx.fillStyle = css; ctx.fillRect(0, 0, 1, 1)
    const d = ctx.getImageData(0, 0, 1, 1).data; return [d[0], d[1], d[2], d[3] / 255]
  }
  const over = (top, bot) => { // both straight rgba, result straight rgba
    const a = top[3] + bot[3] * (1 - top[3]); if (a === 0) return [0, 0, 0, 0]
    return [0, 1, 2].map((i) => (top[i] * top[3] + bot[i] * bot[3] * (1 - top[3])) / a).concat(a)
  }
  const chain = (el) => { const c = []; for (let n = el; n && n.nodeType === 1; n = n.parentElement) c.push(n); return c }
  // Paint `leaf` (a colour painted inside `el`) up through every ancestor's background and opacity.
  const paint = (el, leaf, skipOwnBg = false) => {
    let c = leaf
    for (const n of chain(el)) {
      const s = getComputedStyle(n)
      if (!(skipOwnBg && n === el)) c = over(c, rgba(s.backgroundColor))
      const o = parseFloat(s.opacity); if (o < 1) c = [c[0], c[1], c[2], c[3] * o]
    }
    return over(c, [255, 255, 255, 1])
  }
  const lum = ([r, g, b]) => { const f = (v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4 }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b) }
  const ratio = (a, b) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05) }
  const hex = (c) => "#" + c.slice(0, 3).map((v) => Math.round(v).toString(16).padStart(2, "0")).join("")
  const r2 = (x) => Math.round(x * 100) / 100
  const large = (s) => { const px = parseFloat(s.fontSize), w = parseInt(s.fontWeight); return px >= 24 || (px >= 18.66 && w >= 700) }
  const shadows = (bs) => { if (!bs || bs === "none") return []; const out = []; const re = /((?:rgba?|oklch|oklab|color|lab|lch|hsla?)\([^)]*\)|#[0-9a-f]+)\s+(-?[\d.]+)px\s+(-?[\d.]+)px\s+(-?[\d.]+)px\s+(-?[\d.]+)px(\s+inset)?/gi; let m; while ((m = re.exec(bs))) out.push({ color: m[1], spread: +m[5], blur: +m[4], inset: !!m[6] }); return out }
  function text(el) {
    const s = getComputedStyle(el); const fg = paint(el, rgba(s.color)); const bg = paint(el, [0, 0, 0, 0])
    return { fg: hex(fg), bg: hex(bg), ratio: r2(ratio(fg, bg)), need: large(s) ? 3 : 4.5, size: s.fontSize }
  }
  // The focus or state ring: outline if drawn, else the widest box-shadow ring; against what is around the element.
  function ring(el) {
    const s = getComputedStyle(el); const outer = el.parentElement ? paint(el.parentElement, [0, 0, 0, 0]) : [255, 255, 255, 1]
    let col = null, how = null
    if (s.outlineStyle !== "none" && parseFloat(s.outlineWidth) > 0 && rgba(s.outlineColor)[3] > 0) { col = s.outlineColor; how = `outline ${s.outlineWidth}` }
    else { const sh = shadows(s.boxShadow).filter((x) => x.spread > 0 && rgba(x.color)[3] > 0).sort((a, b) => b.spread - a.spread); if (sh.length) { col = sh[0].color; how = `ring ${sh[0].spread}px${sh[0].inset ? " inset" : ""}` } }
    if (!col) return { none: true }
    const inner = paint(el, [0, 0, 0, 0]); const c = el.parentElement ? paint(el.parentElement, rgba(col)) : over(rgba(col), outer)
    return { fg: hex(c), bg: hex(outer), ratio: r2(ratio(c, outer)), vsInner: r2(ratio(c, inner)), need: 3, how }
  }
  function border(el) {
    const s = getComputedStyle(el); const w = ["Top", "Right", "Bottom", "Left"].find((k) => parseFloat(s[`border${k}Width`]) > 0 && rgba(s[`border${k}Color`])[3] > 0)
    if (!w) return { none: true }
    const outer = el.parentElement ? paint(el.parentElement, [0, 0, 0, 0]) : [255, 255, 255, 1]
    const c = el.parentElement ? paint(el.parentElement, rgba(s[`border${w}Color`])) : rgba(s[`border${w}Color`])
    const inner = paint(el, [0, 0, 0, 0])
    return { fg: hex(c), bg: hex(outer), ratio: r2(ratio(c, outer)), vsInner: r2(ratio(c, inner)), need: 3, how: `border ${s[`border${w}Width`]}` }
  }
  // An element's own fill against what surrounds it.
  function fill(el) {
    const own = paint(el, [0, 0, 0, 0]); const outer = el.parentElement ? paint(el.parentElement, [0, 0, 0, 0]) : [255, 255, 255, 1]
    return { fg: hex(own), bg: hex(outer), ratio: r2(ratio(own, outer)), need: 3 }
  }
  // A colour painted by an SVG stroke or fill.
  function svg(el, prop = "stroke") {
    const s = getComputedStyle(el); const c = paint(el.parentElement, rgba(s[prop])); const bg = paint(el.parentElement, [0, 0, 0, 0])
    return { fg: hex(c), bg: hex(bg), ratio: r2(ratio(c, bg)), need: 3 }
  }
  return { text, ring, border, fill, svg, rgba, hex }
})()
