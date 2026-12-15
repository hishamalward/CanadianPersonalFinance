// Small chart kit shared by every screen. Plain SVG and CSS, no chart library.
import { CSSProperties, PointerEvent, ReactNode, useId, useState } from 'react'
import { compact, money, percent } from './api'

export type Part = { label: string; value: number; color: string }

const HUES = ['var(--c1)', 'var(--c2)', 'var(--c3)', 'var(--c4)', 'var(--c5)', 'var(--c6)', 'var(--c7)', 'var(--c8)']
export const GREY = 'var(--c0)'
/** Colour for the n-th thing in a stable list. Past eight, colours repeat, so always show a label too. */
export const hue = (n: number) => HUES[n % HUES.length]
export const KIND_COLOR: Record<string, string> = { TFSA: HUES[0], RRSP: HUES[1], FHSA: HUES[2], DCPP: HUES[3], NON_REG: HUES[4] }
/** CSS variable carrying a colour into a class that reads var(--k). */
export const k = (color: string) => ({ '--k': color }) as CSSProperties

/** A steady colour for a name, for small marks that sit next to their label. */
export const hueOf = (name: string) => hue([...name].reduce((a, c) => a + c.charCodeAt(0), 0))

/** Largest parts, each with its own colour (alphabetical, so a small change in size does not repaint them). */
export function paint(items: { label: string; value: number }[], keep = 7, other?: string): Part[] {
  const kept = topParts(items.map((i) => ({ ...i, color: GREY })), keep, other)
  const names = kept.filter((p) => items.some((i) => i.label === p.label)).map((p) => p.label).sort()
  return kept.map((p) => (names.includes(p.label) ? { ...p, color: hue(names.indexOf(p.label)) } : p))
}

/** Keeps the largest `keep` parts and folds the remainder into one grey part. */
export function topParts(parts: Part[], keep = 7, other = 'Everything else'): Part[] {
  const sorted = parts.filter((p) => p.value > 0).sort((a, b) => b.value - a.value)
  const rest = sorted.slice(keep).reduce((a, p) => a + p.value, 0)
  return rest > 0 ? [...sorted.slice(0, keep), { label: other, value: rest, color: GREY }] : sorted
}

/** How a figure is worked out, closed until asked for. One-line caveats stay outside it. */
export function Why({ children, label = 'How this is worked out' }: { children: ReactNode; label?: string }) {
  return <details className="why"><summary>{label}</summary><span className="muted small">{children}</span></details>
}

/** Dollar gridlines behind upright bars. `top` is the tallest value in cents, drawn at `scale` percent of the height. */
export function YAxis({ top, scale = 100 }: { top: number; scale?: number }) {
  const rough = top / 5, pow = 10 ** Math.floor(Math.log10(rough))
  const step = [1, 2, 5, 10].map((m) => m * pow).find((s) => s >= rough)!
  const ticks = [0, 1, 2, 3, 4, 5].map((i) => i * step).filter((v) => v <= top)
  return <div className="yaxis" aria-hidden="true">{ticks.map((v) => <span key={v} style={{ bottom: `${(v / top) * scale}%` }}>{compact(v)}</span>)}</div>
}

export function Chip({ value, children }: { value: number | null; children: ReactNode }) {
  if (value == null) return null
  return <span className={`chip ${value < 0 ? 'down' : 'up'}`}><span aria-hidden="true">{value < 0 ? '▼' : '▲'}</span>{children}</span>
}

export function Legend({ parts, fmt = money }: { parts: Part[]; fmt?: (v: number) => string }) {
  const total = parts.reduce((a, p) => a + p.value, 0) || 1
  return (
    <div className="legend">
      {parts.map((p) => (
        <div className="kv" key={p.label}>
          <span><i className="dot" style={k(p.color)} />{p.label}</span>
          <span>{fmt(p.value)} <span className="muted small">{Math.round((p.value / total) * 100)}%</span></span>
        </div>
      ))}
    </div>
  )
}

/** Ring of segments with a 2-unit gap between them; `children` sits in the middle. */
export function Donut({ parts, children, label }: { parts: Part[]; children?: ReactNode; label: string }) {
  const total = parts.reduce((a, p) => a + p.value, 0)
  let start = 0
  return (
    <div className="donut" role="img" aria-label={label}>
      <svg viewBox="0 0 36 36">
        <circle cx="18" cy="18" r="15.5" stroke="var(--soft)" />
        {total > 0 && parts.map((p) => {
          const size = (p.value / total) * 100
          const el = <circle key={p.label} cx="18" cy="18" r="15.5" pathLength={100} stroke={p.color} strokeDasharray={`${Math.max(size - (parts.length > 1 ? 0.8 : 0), 0.3)} 100`} strokeDashoffset={-start}><title>{`${p.label}: ${money(p.value)}`}</title></circle>
          start += size
          return el
        })}
      </svg>
      <div className="mid">{children}</div>
    </div>
  )
}

export function DonutCard({ title, parts, mid, note }: { title: string; parts: Part[]; mid?: ReactNode; note?: string }) {
  if (parts.length === 0) return null
  return (
    <section className="card">
      <span className="label">{title}</span>
      <div className="donut-wrap">
        <Donut parts={parts} label={`${title}: ${parts.map((p) => `${p.label} ${money(p.value)}`).join(', ')}`}>{mid}</Donut>
        <Legend parts={parts} />
      </div>
      {note && <span className="muted small">{note}</span>}
    </section>
  )
}

/** How full something is, as a ring. */
export function Ring({ used, room, color, reserved = 0, children }: { used: number; room: number; color: string; reserved?: number; children?: ReactNode }) {
  const over = used > room
  const fill = room > 0 ? Math.min(100, (used / room) * 100) : used > 0 ? 100 : 0
  return (
    <div className="donut ring" role="img" aria-label={`${Math.round(fill)}% used${reserved ? ", with a separate employer reserve" : ""}`}>
      <svg viewBox="0 0 36 36">
        <circle cx="18" cy="18" r="15.5" stroke="var(--soft)" />
        {reserved > 0 && room > 0 && fill < 100 && <circle cx="18" cy="18" r="15.5" pathLength={100} stroke="var(--c7)" strokeDashoffset={-fill} strokeDasharray={`${Math.min(100-fill,100*reserved/room)} 100`} />}
        {fill > 0 && <circle cx="18" cy="18" r="15.5" pathLength={100} stroke={over ? 'var(--err)' : color} strokeDasharray={`${fill} 100`} />}
      </svg>
      <div className="mid">{children ?? <b>{Math.round(fill)}%</b>}</div>
    </div>
  )
}

/** One horizontal bar cut into coloured parts. */
export function Split({ parts, label }: { parts: Part[]; label: string }) {
  return (
    <div className="split" role="img" aria-label={label}>
      {parts.filter((p) => p.value > 0).map((p) => <i key={p.label} title={`${p.label}: ${money(p.value)}`} style={{ ...k(p.color), flexGrow: p.value, flexBasis: 0 }} />)}
    </div>
  )
}

/** Money on the left flowing into where it went on the right. Each band is as thick as its share. */
export function Flow({ from, parts }: { from: string; parts: Part[] }) {
  const shown = parts.filter((p) => p.value > 0)
  const total = shown.reduce((a, p) => a + p.value, 0)
  if (!total) return null
  // Right side: a gap between bands, and every band tall enough to carry its label.
  const gap = 3
  const tall = shown.map((p) => Math.max((p.value / total) * 100, 9))
  const fit = (100 - gap * (shown.length - 1)) / tall.reduce((a, b) => a + b, 0)
  let [left, right] = [0, 0]
  const bands = shown.map((p, i) => {
    const b = { ...p, l0: left, l1: left + (p.value / total) * 100, r0: right, r1: right + tall[i] * fit }
    left = b.l1
    right = b.r1 + gap
    return b
  })
  return (
    <div className="flow" style={{ height: Math.max(220, shown.length * 40) }} role="img" aria-label={`${from} went to: ${shown.map((p) => `${p.label} ${money(p.value)}`).join(', ')}`}>
      <svg viewBox="0 0 100 100" preserveAspectRatio="none">
        <rect x="0" y="0" width="3" height="100" fill="var(--c0)" />
        {bands.map((b) => (
          <g key={b.label} fill={b.color}>
            <path opacity="0.3" d={`M3,${b.l0} C50,${b.l0} 50,${b.r0} 97,${b.r0} L97,${b.r1} C50,${b.r1} 50,${b.l1} 3,${b.l1}Z`}><title>{`${b.label}: ${money(b.value)}`}</title></path>
            <rect x="97" y={b.r0} width="3" height={b.r1 - b.r0} />
          </g>
        ))}
      </svg>
      <div className="ends">
        {bands.map((b) => <span key={b.label} style={{ top: `${(b.r0 + b.r1) / 2}%` }}><b>{b.label}</b> {Math.round((b.value / total) * 100)}% <span className="muted small">{money(b.value)}</span></span>)}
      </div>
    </div>
  )
}

/** Upright bars. Tap or hover one to read its value in the line underneath. */
export function Bars({ items, color, current, label }: { items: { label: string; value: number; soft?: boolean }[]; color: string; current?: string; label: string }) {
  const [sel, setSel] = useState<number | null>(null)
  const top = Math.max(...items.map((i) => i.value), 1)
  if (!items.length) return null
  const peak = items.reduce((a, b) => (b.value > a.value ? b : a), items[0])
  const shown = sel != null ? items[sel] : null
  return (
    <>
      <div className="bars" role="group" aria-label={`${label}. Highest: ${peak.label}, ${money(peak.value)}.`} onPointerLeave={() => setSel(null)}>
        {items.map((it, i) => (
          <button key={it.label} aria-label={it.label + ', ' + money(it.value)} onFocus={()=>setSel(i)} onBlur={()=>setSel(null)} className={`${sel === i ? 'sel' : current && it.label !== current ? 'dim' : ''} ${it.soft ? 'soft' : ''}`} onPointerEnter={() => setSel(i)} onClick={() => setSel(i)}>
            <i style={{ ...k(color), height: `${(Math.max(it.value, 0) / top) * 100}%` }} />
          </button>
        ))}
      </div>
      <div className="kv muted small">
        <span>{items[0].label}</span>
        <span>{shown ? <b>{shown.label}: {money(shown.value)}</b> : `highest ${peak.label}: ${money(peak.value)}`}</span>
        <span>{items[items.length - 1].label}</span>
      </div>
    </>
  )
}

/** Lines over time. The first line is filled underneath. Drag across to read any day in the legend. Points from `mark` on are shaded as projected. */
export function AreaChart({ lines, dates, mark, rates, zoom }: { zoom?: boolean; rates?: boolean; lines: { label: string; values: number[]; color: string; dashed?: boolean }[]; dates: string[]; mark?: number }) {
  const [at, setAt] = useState<number | null>(null)
  const format = rates ? (v:number) => percent(v) : money
  const gradient = useId()
  const n = dates.length
  if (n === 0 || !lines.length) return null
  const max = Math.max(...lines.flatMap((l) => l.values), rates ? 0.001 : 1) * (zoom ? 1 : 1.05)
  const min = Math.min(zoom ? max-1 : 0, ...lines.flatMap(l => l.values))
  const [w, h] = [320, 160]
  const x = (i: number) => (i / Math.max(n - 1, 1)) * w
  const y = (v: number) => h - ((v - min) / (max - min)) * h
  const path = (values: number[]) => values.map((v, i) => `${x(i).toFixed(1)},${y(v).toFixed(1)}`).join(' ')
  const move = (e: PointerEvent<HTMLDivElement>) => {
    const r = e.currentTarget.getBoundingClientRect()
    setAt(Math.max(0, Math.min(n - 1, Math.round(((e.clientX - r.left) / r.width) * (n - 1)))))
  }
  const i = Math.min(at ?? n - 1, n - 1)
  return (
    <figure className={zoom?'chart scaled':'chart'}>
      {zoom && <div className="axis">{[0,.25,.5,.75,1].map(f=><span key={f}>{(rates?format:compact)(max-f*(max-min))}</span>)}</div>}
      <div className="plot" tabIndex={0} role="slider" aria-label="Chart history" aria-valuemin={1} aria-valuemax={n} aria-valuenow={i+1}
        aria-valuetext={dates[i] + ', ' + lines.map(l=>l.label + ' ' + format(l.values[i])).join(', ')}
        onKeyDown={e => {
          if (!['ArrowLeft','ArrowRight','Home','End'].includes(e.key)) return
          e.preventDefault(); setAt(e.key === 'Home' ? 0 : e.key === 'End' ? n-1 : Math.max(0,Math.min(n-1,i+(e.key === 'ArrowLeft' ? -1 : 1))))
        }} onPointerMove={move} onPointerDown={move} onPointerLeave={() => setAt(null)}>
        <svg viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none" role="img" aria-label={`Chart from ${dates[0]} to ${dates[n - 1]}. Values are listed below.`}>
          <defs><linearGradient id={gradient} x1="0" y1="0" x2="0" y2="1"><stop offset="0" stopColor={lines[0].color} stopOpacity="0.35" /><stop offset="1" stopColor={lines[0].color} stopOpacity="0" /></linearGradient></defs>
          {[0.25, 0.5, 0.75].map((f) => <line key={f} className="grid" x1="0" x2={w} y1={h * f} y2={h * f} vectorEffect="non-scaling-stroke" />)}
          {mark != null && mark > 0 && mark < n && <rect className="ahead" x={x(mark - 1)} y="0" width={w - x(mark - 1)} height={h} />}
          {min < 0 && <line className="grid" x1="0" x2={w} y1={y(0)} y2={y(0)} />}
          <polygon points={`0,${zoom?h:y(0)} ${path(lines[0].values)} ${w},${zoom?h:y(0)}`} fill={`url(#${gradient})`} />
          {[...lines].reverse().map((l) => <polyline key={l.label} points={path(l.values)} fill="none" stroke={l.color} strokeWidth={l === lines[0] ? 2.5 : 1.75} strokeDasharray={l.dashed ? '5 4' : undefined} strokeLinejoin="round" vectorEffect="non-scaling-stroke" />)}
        </svg>
        {at != null && <i className="cross" style={{ left: `${(at / Math.max(n - 1, 1)) * 100}%` }} />}
        {at != null && lines.map((l) => <i key={l.label} className="pt" style={{ ...k(l.color), left: `${(at / Math.max(n - 1, 1)) * 100}%`, top: `${(y(l.values[i]) / h) * 100}%` }} />)}
      </div>
      <figcaption className="kv muted small"><span>{dates[0]}</span><span>{at != null ? <b>{dates[at]}{mark != null && at >= mark ? ' · projected' : ''}</b> : mark != null && mark < n ? 'shaded = projected' : zoom ? dates[Math.floor(n/2)] : `top line ${rates ? format(max / 1.05) : compact(max / 1.05)}`}</span><span>{dates[n - 1]}</span></figcaption>
      <div className="legend">
        {lines.map((l) => <div className="kv" key={l.label}><span><i className="dot" style={k(l.color)} />{l.label}</span><b>{format(l.values[i])}</b></div>)}
      </div>
    </figure>
  )
}

/** A small line of value over time with what was put in, dashed, behind it. No axes: the numbers sit beside it. */
export function Spark({ values, base, color, label }: { values: number[]; base: number[]; color: string; label: string }) {
  if (values.length < 2) return null
  const lo=Math.min(...values,...base)
  const range=Math.max(1,Math.max(...values,...base)-lo)
  const line = (v:number[])=>v.map((y,i)=>[i*300/(v.length-1),48-(y-lo)/range*46].join(',')).join(' ')
  return <svg className="spark" viewBox="0 0 300 50" preserveAspectRatio="none" role="img" aria-label={label}>
    <defs><linearGradient id="homeFill" x2="0" y2="1"><stop stopColor={color} stopOpacity=".22"/><stop offset="1" stopColor={color} stopOpacity="0"/></linearGradient></defs>
    <polygon points={'0,50 '+line(values)+' 300,50'} fill="url(#homeFill)"/>
    <polyline points={line(base)} fill="none" stroke="#dd7234" strokeWidth="1.5" strokeDasharray="5 5" vectorEffect="non-scaling-stroke"/>
    <polyline points={line(values)} fill="none" stroke={color} strokeWidth="3" strokeLinejoin="round" vectorEffect="non-scaling-stroke"/>
  </svg>
}

/** A named row with a value and a bar sized against the largest row. */
export function BarRow({ title, sub, value, share, top, color, right }: { title: ReactNode; sub?: string; value: number; share?: number; top: number; color: string; right?: ReactNode }) {
  return (
    <div className="pos">
      <div className="kv"><b>{title}</b><span>{right ?? (share != null ? <>{(share * 100).toFixed(1)}% <span className="muted small">{money(value)}</span></> : money(value))}</span></div>
      {sub && <span className="muted small">{sub}</span>}
      <div className="bar thin" aria-hidden="true"><i style={{ ...k(color), width: `${top > 0 ? Math.max((value / top) * 100, 0) : 0}%` }} /></div>
    </div>
  )
}

export type SankeyGroup = {
  id: number | string
  name: string
  color: string
  value: number
  items: { label: string; value: number }[]
}

/** Two-tier cash-flow Sankey (Groups → Items, or Total → Groups in compact mode), flush left with generous spacing. */
export function TwoTierSankey({
  groups,
  totalLabel = 'Allocated & spent',
  detailed = true,
}: {
  groups: SankeyGroup[]
  totalLabel?: string
  detailed?: boolean
}) {
  const shownGroups = groups.filter((g) => g.value > 0)
  const totalOut = shownGroups.reduce((a, g) => a + g.value, 0)
  const total = Math.max(totalOut, 1)
  if (shownGroups.length === 0) return null

  const itemsList = shownGroups.flatMap((g) => {
    const posItems = g.items.filter((it) => it.value > 0)
    if (posItems.length > 0) return posItems.map((it) => ({ ...it, groupId: g.id, color: g.color }))
    return [{ label: g.name, value: g.value, groupId: g.id, color: g.color }]
  })

  const w = detailed ? 920 : 760
  const rowH = 30
  const grpGap = detailed ? 12 : 20
  const itmGap = 6
  const grpCount = Math.max(shownGroups.length, 1)
  const itmCount = detailed ? Math.max(itemsList.length, 1) : grpCount
  const h = Math.max(260, Math.max(grpCount * 54, itmCount * (rowH + 6)) + 44)
  const topY = 26
  const usableH = h - topY - 14

  const nw = 14
  const halo = { stroke: 'var(--surface)', strokeWidth: 4, paintOrder: 'stroke' as const, strokeLinejoin: 'round' as const }

  if (!detailed) {
    // Compact mode: Total (left) -> Groups (right)
    const x1 = 0
    const x2 = 420
    const rawGrpH = shownGroups.map((g) => Math.max((g.value / total) * (usableH - grpGap * Math.max(shownGroups.length - 1, 0)), 32))
    const grpScale = (usableH - grpGap * Math.max(shownGroups.length - 1, 0)) / Math.max(rawGrpH.reduce((a, b) => a + b, 0), 1)
    let gy = topY
    const grpNodes = shownGroups.map((g, i) => {
      const bh = rawGrpH[i] * grpScale
      const node = { ...g, y0: gy, y1: gy + bh }
      gy += bh + grpGap
      return node
    })
    let cur = topY
    const links = grpNodes.map((g) => {
      const lh = usableH * (g.value / total)
      const d = `M${x1 + nw},${cur} C${(x1 + x2) / 2},${cur} ${(x1 + x2) / 2},${g.y0} ${x2},${g.y0} L${x2},${g.y1} C${(x1 + x2) / 2},${g.y1} ${(x1 + x2) / 2},${cur + lh} ${x1 + nw},${cur + lh}Z`
      cur += lh
      return { d, color: g.color, title: `${g.name}: ${money(g.value)}` }
    })
    return (
      <div className="tablewrap">
        <svg viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="xMinYMin meet" style={{ width: '100%', height: 'auto', display: 'block', margin: 0 }} role="img" aria-label="Cash flow by group">
          {links.map((l, idx) => <path key={idx} d={l.d} fill={l.color} opacity="0.44"><title>{l.title}</title></path>)}
          <rect x={x1} y={topY} width={nw} height={usableH} rx="2" fill="#124b3a" />
          {grpNodes.map((g) => (
            <g key={String(g.id)}>
              <rect x={x2} y={g.y0} width={nw} height={g.y1 - g.y0} rx="2" fill={g.color}><title>{`${g.name}: ${money(g.value)}`}</title></rect>
              <text className="flowName" x={x2 + nw + 10} y={(g.y0 + g.y1) / 2 + 5} fontSize="17" fill="var(--ink)">
                <title>{g.name}</title>{g.name.length>21?g.name.slice(0,20)+'…':g.name}
              </text>
              <text className="flowAmount" x={w-2} textAnchor="end" y={(g.y0+g.y1)/2+5} fontSize="17" fontWeight="700" fill="var(--ink)">{money(g.value)}</text>
            </g>
          ))}
        </svg>
      </div>
    )
  }

  // Detailed mode: Groups (left, flush at x=0) -> Items (right)
  const x1 = 0
  const x2 = 540

  const minGrpH = 26
  const rawGrpH = shownGroups.map((g) => Math.max((g.value / total) * (usableH - grpGap * Math.max(shownGroups.length - 1, 0)), minGrpH))
  const grpScale = (usableH - grpGap * Math.max(shownGroups.length - 1, 0)) / Math.max(rawGrpH.reduce((a, b) => a + b, 0), 1)
  let gy = topY
  const grpNodes = shownGroups.map((g, i) => {
    const bh = rawGrpH[i] * grpScale
    const node = { ...g, y0: gy, y1: gy + bh, outCursor: gy }
    gy += bh + grpGap
    return node
  })

  const minItmH = 18
  const rawItmH = itemsList.map((it) => Math.max((it.value / total) * (usableH - itmGap * Math.max(itemsList.length - 1, 0)), minItmH))
  const itmScale = (usableH - itmGap * Math.max(itemsList.length - 1, 0)) / Math.max(rawItmH.reduce((a, b) => a + b, 0), 1)
  let iy = topY
  const itmNodes = itemsList.map((it, i) => {
    const bh = rawItmH[i] * itmScale
    const node = { ...it, y0: iy, y1: iy + bh }
    iy += bh + itmGap
    return node
  })

  const links: { d: string; color: string; title: string }[] = []
  for (const it of itmNodes) {
    const g = grpNodes.find((gr) => gr.id === it.groupId)
    if (!g || g.value <= 0) continue
    const lh = (g.y1 - g.y0) * (it.value / g.value)
    const d = `M${x1 + nw},${g.outCursor} C${(x1 + x2) / 2},${g.outCursor} ${(x1 + x2) / 2},${it.y0} ${x2},${it.y0} L${x2},${it.y1} C${(x1 + x2) / 2},${it.y1} ${(x1 + x2) / 2},${g.outCursor + lh} ${x1 + nw},${g.outCursor + lh}Z`
    links.push({ d, color: g.color, title: `${g.name} → ${it.label}: ${money(it.value)}` })
    g.outCursor += lh
  }

  return (
    <div className="tablewrap">
      <svg viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="xMinYMin meet" style={{ minWidth: 620, width: '100%', height: 'auto', display: 'block', margin: 0 }} role="img" aria-label="Cash flow from groups to items">
        <text x={x1} y="15" textAnchor="start" fontSize="11" fontWeight="700" fill="var(--muted)">GROUPS</text>
        <text x={x2 + nw + 10} y="15" textAnchor="start" fontSize="11" fontWeight="700" fill="var(--muted)">ITEMS</text>
        {links.map((l, idx) => <path key={idx} d={l.d} fill={l.color} opacity="0.32"><title>{l.title}</title></path>)}
        {grpNodes.map((g) => (
          <g key={String(g.id)}>
            <rect x={x1} y={g.y0} width={nw} height={g.y1 - g.y0} rx="2" fill={g.color}><title>{`${g.name}: ${money(g.value)}`}</title></rect>
            <text x={x1 + nw + 10} y={(g.y0 + g.y1) / 2 + 4} textAnchor="start" fontSize="13.5" fontWeight="650" fill="var(--ink)" {...halo}>
              {g.name} · {money(g.value)} ({Math.round((g.value / total) * 100)}%)
            </text>
          </g>
        ))}
        {itmNodes.map((it, i) => (
          <g key={`${it.label}-${i}`}>
            <rect x={x2} y={it.y0} width={nw} height={it.y1 - it.y0} rx="2" fill={it.color}><title>{`${it.label}: ${money(it.value)}`}</title></rect>
            <text x={x2 + nw + 10} y={(it.y0 + it.y1) / 2 + 4} textAnchor="start" fontSize="12.5" fill="var(--ink)">
              {it.label} · {money(it.value)}
            </text>
          </g>
        ))}
      </svg>
    </div>
  )
}
