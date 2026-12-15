import { useEffect, useState } from 'react'
import { api, compact, money, percent, signed } from './api'
import { AreaChart, Donut, KIND_COLOR, k, BarRow, Bars, Chip, GREY, Legend, Split, Why, hue, hueOf } from './viz'

type Point = { return: number; fund_returns: (number | null)[]; date: string; value: number; deposited: number; net_worth: number; benchmarks: number[] }
type Insights = {
  opening_cents: number
  value_cents: number; deposited_cents: number; gain_cents: number; net_worth_cents: number; net_worth_year_change_cents: number | null
  review: { month: string; net_worth_change_cents: number | null; deposited_cents: number; dividends_cents: number }
  returns: { all: number | null; yearly: number | null; ytd: number | null; one_year: number | null; money_weighted: number | null; max_drawdown: number }
  accounts: { points: { value: number; deposited: number }[]; id: number; name: string; kind: string; deposited_cents: number; gain_cents: number; value_cents: number; return: number | null }[]
  benchmarks: { label: string; value_cents: number }[]
  net_worth_points: {date:string; net_worth:number}[]; points: Point[]
  dividends: { last_12_months_cents: number; next_12_months_cents: number; yield: number | null; by_year: { year: number; cents: number }[]; by_month: { month: string; cents: number }[]; by_holding: { symbol: string; cents: number }[]; total_cents: number; forecast: { month: string; cents: number }[] }
}

const tone = (x: number | null) => (x == null ? '' : x < 0 ? 'down' : 'up')

export function useInsights(query = '') {
  const [d, setD] = useState<Insights | null>(null)
  const [error, setError] = useState('')
  const reload = () => api<Insights>('/api/insights'+query).then(r=>{setD(r);setError('')}).catch((e) => setError(e.message))
  useEffect(() => void reload(), [])
  return { d, error, reload }
}

function AccountPerformance({ accounts, period }: { period: string; accounts: Insights['accounts'] }) {
  const [gains, setGains] = useState(false)
  const parts = accounts.map((a, i) => ({
    label: a.name,
    color: accounts.findIndex(other => other.kind === a.kind) === i ? KIND_COLOR[a.kind] ?? hue(i + 5) : hue(i + 5),
    value: gains ? a.gain_cents : a.value_cents,
  }))
  const positive = parts.filter(p => p.value > 0)
  const total = positive.reduce((n, p) => n + p.value, 0)
  const title = gains ? 'Positive gains' : 'Market value'
  return (
    <section className="card span">
      <div className="kv performance-title">
        <h2>Performance by account</h2><a className="outline" href="?tab=Invest&amp;invest=Holdings">Explore holdings →</a></div>
        <div className="pills">
          <button aria-pressed={!gains} className={!gains ? 'on' : ''} onClick={() => setGains(false)}>Market value</button>
          <button aria-pressed={gains} className={gains ? 'on' : ''} onClick={() => setGains(true)}>Share of gains</button>
        </div>
      <div className="performance-accounts">
        <Donut parts={positive} label={title + ' by account'}>
          <span className="muted small">{title}</span><b>{compact(total)}</b>
        </Donut>
        <div className="performance-table" tabIndex={0} role="region" aria-label="Account results in CAD">
          <table>
            <thead><tr><th>Account</th><th>Value</th><th>{period === 'All' ? 'Net deposits' : 'Opening + flows'}</th><th>Gain</th><th>Return</th></tr></thead>
            <tbody>{accounts.map((a, i) => (
              <tr key={a.id}>
                <th scope="row"><i className="dot" style={k(parts[i].color)} />{a.name}</th>
                <td data-label="Value">{money(a.value_cents)}</td><td data-label={period === 'All' ? 'Net deposits' : 'Opening + flows'}>{money(a.deposited_cents)}</td>
                <td data-label="Gain" className={tone(a.gain_cents)}>{signed(a.gain_cents)}</td><td data-label="Return">{percent(a.return)}</td>
              </tr>
            ))}</tbody>
          </table>
        </div>
      </div>
      <span className="muted small">Returns start at the selected period or the first transaction, whichever is later. {parts.some(p => p.value < 0) && 'Negative amounts are shown in the table and excluded from the ring.'}</span>
    </section>
  )
}

function SameDeposits({ d, hidden, setHidden }: { d: Insights; hidden: string[]; setHidden: (next:string[]) => void }) {
  const lines = d.benchmarks.map((b, i) => ({
    label: b.label, color: hue(i + 1), values: d.points.map(p => p.benchmarks[i]), dashed: true,
  }))
  return (
    <section className="card span">
      <h2>Same-deposit comparison</h2>
      {lines.length === 0 ? <span className="muted">No benchmark prices available yet.</span> : <>
        <span className="muted small">Compare the same starting value, deposits and withdrawals over the selected period. Select funds to show or hide their lines.</span>
        <div className="benchmark-options">
          {d.benchmarks.map((b, i) => {
            const active = !hidden.includes(b.label)
            const gap = d.value_cents - b.value_cents
            return (
              <button className="tile" key={b.label} aria-pressed={active}
                onClick={() => setHidden(active ? [...hidden, b.label] : hidden.filter(label => label !== b.label))}>
                <span><i className="dot" style={k(lines[i].color)} />{b.label} {active ? '✓' : '+'}</span>
                <b>{money(b.value_cents)}</b>
                <span className="small muted">Portfolio gap · {signed(gap)}</span>
              </button>
            )
          })}
        </div>
        <AreaChart zoom dates={d.points.map(p => p.date)} lines={[
          { label: 'Your portfolio', color: '#147155', values: d.points.map(p => p.value) },
          ...lines.filter(l => !hidden.includes(l.label)),
        ]} />
        <Why label="How timing works">For a shorter period, the opening value is invested at the starting close. Each day’s net cash flow buys or sells units at the latest available adjusted CAD close on or before that day. Before the first price, cash waits for a quote. Short ranges use daily closes. Longer ranges sample weekly. The gap is your portfolio minus each fund.</Why>
      </>}
    </section>
  )
}

export function Performance({ d, period }: { d: Insights; period: string }) {
  const [rates, setRates] = useState(false)
  const [hidden, setHidden] = useState<string[]>(d.benchmarks.length > 1 ? ['Canadian stocks (XIC)'] : [])
  const all = period === 'All'
  const opening=d.opening_cents
  const basis = all ? 'Net deposits' : 'Opening value + net deposits'
  if (d.points.length < 2) return <section className="card muted">This range needs at least two portfolio values. Try a longer range.</section>
  const r = d.returns
  const lines = rates ? [
    { label:'Time-weighted return', values:d.points.map(p=>p.return), color:hue(0) },
    ...d.benchmarks.flatMap((b,i) => hidden.includes(b.label) || d.points.some(p=>p.fund_returns[i]==null) ? [] :
      [{label:b.label, color:hue(i+1), dashed:true, values:d.points.map(p=>p.fund_returns[i]!)}])
  ] : [
    { label: 'Your portfolio', values: d.points.map((p) => p.value), color: '#147155' },
    { label: basis, values: d.points.map((p) => p.deposited), color: '#d46320', dashed: true },
  ]
  return (
    <>
      <div className="portGrid">
      <article className="growth">
        <div className="between"><h3>Portfolio growth</h3><div className="pills">
          <button className={!rates?'on':''} aria-pressed={!rates} onClick={()=>setRates(false)}>Value</button>
          <button className={rates?'on':''} aria-pressed={rates} onClick={()=>setRates(true)}>Return</button>
        </div></div>
        <AreaChart zoom rates={rates} lines={lines} dates={d.points.map(p=>p.date)} />
        <p className="muted">{rates?'Time-weighted returns. Choose funds under Same-deposit comparison. Funds missing an opening price are omitted.':'The gap between the lines shows investment gains or losses. Point to a date for both values.'}</p>
      </article>
      <article className="portTotal">
        <small className="stamp">Market value · CAD</small>
        <strong>{money(d.value_cents)}</strong>
        <div className="portGain" style={{color:d.gain_cents<0?'#ffc3aa':undefined}}>{signed(d.gain_cents)} earned　·　{percent(r.all)}</div>
        <div className="between rule"><span>Opening value</span><b>{money(opening)}</b></div>
        <div className="between rule"><span>Net deposits</span><b>{signed(d.deposited_cents-opening)}</b></div>
        <div className="between rule"><span>Investment change</span><b>{signed(d.gain_cents)}</b></div>
        <p>{d.points[0].date} – {d.points[d.points.length-1].date} · {all?'All history':period}</p>
      </article>
      </div>
      <AccountPerformance period={period} accounts={d.accounts} />
      <SameDeposits d={d} hidden={hidden} setHidden={setHidden} />
    </>
  )
}

export function Dividends({ d }: { d: Insights }) {
  const v = d.dividends
  if (v.by_year.length === 0) return <section className="card muted">No dividends recorded yet.</section>
  const topYear = Math.max(...v.by_year.map((y) => y.cents), 1)
  const holdings = [...v.by_holding].sort((a, b) => b.cents - a.cents)
  const months = [...v.by_month.slice(-12).map((m) => ({ label: m.month, value: m.cents })), ...v.forecast.map((m) => ({ label: `${m.month} (expected)`, value: m.cents, soft: true }))]
  return (
    <>
      <section className="card hero">
        <span className="label">Dividends, last 12 months</span>
        <strong className="big">{money(v.last_12_months_cents)}</strong>
        <div className="stats">
          <span><span className="small muted">Expected next 12 months</span><b>{money(v.next_12_months_cents)}</b></span>
          <span><span className="small muted">That is, per month</span><b>{money(Math.round(v.next_12_months_cents / 12))}</b></span>
          <span><span className="small muted">Yield on the portfolio</span><b>{percent(v.yield, false)}</b></span>
        </div>
        <Why label="How expected is worked out">"Expected" takes what each holding paid per unit over the last year and applies it to the units you hold now.</Why>
      </section>
      <section className="card">
        <span className="label">Month by month: received, then expected</span>
        <Bars label="Dividends received in the last 12 months and expected in the next 12" color={hue(2)} items={months} />
        <span className="muted small">Solid bars were paid; striped are expected.</span>
      </section>
      <section className="card">
        <span className="label">By year</span>
        {[...v.by_year].reverse().map((y) => <BarRow key={y.year} title={y.year} value={y.cents} top={topYear} color={hue(2)} />)}
      </section>
      {holdings.length > 0 && (
        <section className="card">
          <span className="label">By holding, last 12 months</span>
          {holdings.map((s) => <BarRow key={s.symbol} title={s.symbol} value={s.cents} top={holdings[0].cents} color={hueOf(s.symbol)} />)}
        </section>
      )}
    </>
  )
}
