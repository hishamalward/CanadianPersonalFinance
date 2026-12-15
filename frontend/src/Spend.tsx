import Heading from './Heading'
import { FormEvent, useEffect, useRef, useState } from 'react'
import { api, exact, money, monthName as title, today } from './api'
import { useParam, useView } from './navigation'
import { AreaChart, Chip, GREY, Legend, SankeyGroup, Split, TwoTierSankey, Why, hue, k, paint } from './viz'

const EMOJI: Record<string, string> = {
  Groceries: '🛒', 'Groceries & Costco': '🛒', Dining: '🍽️', 'Restaurants & delivery': '🍽️', 'Food delivery': '🛵',
  Transport: '🚇', 'Public transit & fuel': '🚇', 'Uber & rideshare': '🚕',
  'Housing and bills': '🏠', 'Housing & tenant insurance': '🏠', Utilities: '💡', 'Phone & internet': '📱',
  Health: '🩺', 'Health & personal care': '🩺', Fitness: '🏋️', 'Dance & fitness': '🏋️',
  Shopping: '🛍️', 'Shopping & household': '🛍️', Entertainment: '🎬', 'Entertainment & events': '🎬',
  Subscriptions: '🔁', 'Subscriptions & Apple (non-AI)': '🔁', 'AI subscriptions & APIs': '🤖',
  Pets: '🐾', 'Pet expenses (discontinued)': '🐾', Education: '🎓', 'Personal care': '💈',
  Travel: '✈️', 'Travel fund': '✈️', Charity: '🤝', Lottery: '🎟️', Contingency: '🛡️',
  'Family support': '👪', 'Credit card annual fee': '💳', 'Bank account fees': '🏦',
  'Credit card protection': '🛡️', 'Interest & other fees': '🧾',
  'Tools / infrastructure / admin': '🛠️', 'Advertising & marketing': '📣', 'Business setup': '🏢',
  Other: '📦', 'Miscellaneous / unclassified': '📦',
  Investments: '📈', Savings: '🏦', Income: '💰', Transfers: '🔄',
}
const emoji = (name: string) => EMOJI[name] ?? '🏷️'
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec']

export type CategoryGroup = { id: number; name: string; kind: 'EXPENSE' | 'ALLOCATION' | 'INCOME' | 'TRANSFER'; color: string; sort_order: number; target_cents: number; spent_cents: number }
export type Category = { id: number; name: string; kind: 'EXPENSE' | 'ALLOCATION' | 'INCOME' | 'TRANSFER'; group_id: number | null; basis: 'MONTHLY' | 'PAYCHEQUE'; budget_cents: number | null; target_cents: number | null; spent_cents: number }
type Txn = { id: number; date: string; description: string; detail: string; txn_type: string; amount_cents: number; category_id: number | null; source: string }
type Payroll = { frequency: 'weekly' | 'biweekly' | 'semimonthly' | 'monthly'; amount_cents: number; anchor_date: string; first_day: number; second_day: number }
type ExtraIncome = { id: number; date: string; label: string; amount_cents: number }
type Month12 = { month: string; paydays: string[]; payday_count: number; txn_count: number; future: boolean; planned_income_cents: number; recorded_income_cents: number; expense_target_cents: number; actual_expenses_cents: number; allocation_target_cents: number; actual_allocations_cents: number }
type Overview = {
  coverage_date: string | null; month: string; period: 'month' | 'year' | 'all'; year: number; period_months: number; period_paydays: number
  spending_cents: number; income_cents: number; allocated_cents: number; saved_cents: number; savings_rate: number | null
  planned_income_cents: number; planned_expenses_cents: number; planned_allocations_cents: number
  unlabelled: number; unlabelled_spending_cents: number
  reconciliation: { transfers_cents: number; unlabelled_count: number }
  groups: CategoryGroup[]; categories: Category[]; months_12: Month12[]; payroll: Payroll; extra_income: ExtraIncome[]
  trend: { month: string; spending_cents: number; income_cents: number; allocated_cents: number }[]; txns: Txn[]
  rules: { id: number; keyword: string; category_id: number }[]
  pace: { as_of_day: number; line: number[]; typical: number[] } | null
  recurring: { monthly_cents: number; items: { name: string; amount_cents: number; every: string; next: string; month_dates: string[]; last_date: string | null; category_id: number | null; change_cents: number | null; changed_on: string | null }[] }
}

const isGenericTransfer = (desc: string, detail = '') => /e-?transfer|interac|abm|atm withdrawal|cash advance/i.test(`${desc} ${detail}`)

export default function Spend({ readOnly }: { readOnly: boolean }) {
  const [d, setD] = useState<Overview | null>(null)
  const [note, setNote] = useState('')
  const [ledgerCategory, setLedgerCategory] = useState('')
  const [sankeyMode, setSankeyMode] = useState<'plan' | 'actual'>('actual')
  const [sankeyDetail, setSankeyDetail] = useState(false)

  const [view, setView] = useView('spend', ['Overview', 'Budgets and labels', 'Transactions', 'Import'] as const)
  const [month, setMonth] = useParam('month')
  const [periodParam, setPeriodParam] = useParam('period')
  const [yearParam, setYearParam] = useParam('syear')
  const period = (periodParam === 'year' || periodParam === 'all' ? periodParam : 'month') as 'month' | 'year' | 'all'
  const syear = Number(yearParam) || null

  const request = useRef(0)
  const load = async (m = month, p = period, y = syear) => {
    const id = ++request.current
    try {
      const q = new URLSearchParams()
      if (m) q.set('month', m)
      if (p !== 'month') q.set('period', p)
      if (y) q.set('year', String(y))
      const qs = q.toString()
      const result = await api<Overview>('/api/spend' + (qs ? '?' + qs : ''))
      if (id === request.current) setD(result)
    } catch (e) { if (id === request.current) setNote((e as Error).message) }
  }
  useEffect(() => { void load(month, period, syear); return () => { request.current++ } }, [month, period, syear])
  if (!d) return <section className="card muted">{note || 'Loading…'}{note && <button onClick={() => load()}>Retry</button>}</section>

  const reload = () => load(d.month, d.period, d.year)
  const run = (call: Promise<unknown>, done = '') => call.then(() => { setNote(done); reload(); return true }).catch((e) => { setNote(e.message); return false })
  const name = (id: number | null) => d.categories.find((c) => c.id === id)?.name ?? 'No label'
  const budgeted = d.categories.filter((c) => (c.kind === 'EXPENSE' || c.kind === 'ALLOCATION') && (c.spent_cents !== 0 || c.budget_cents != null)).sort((a, b) => b.spent_cents - a.spent_cents)
  const ring = paint(budgeted.filter((c) => c.kind === 'EXPENSE').map((c) => ({ label: c.name, value: c.spent_cents })), 6)
  const colorOf = (label: string) => ring.find((p) => p.label === label)?.color ?? GREY
  const groupColor = (gid: number | null, fallbackName: string) => d.groups.find((g) => g.id === gid)?.color ?? colorOf(fallbackName)
  const [paceEnd, usualEnd] = d.pace ? [d.pace.line[d.pace.line.length - 1], d.pace.typical[d.pace.typical.length - 1]] : [0, 0]
  const running = d.pace != null && d.pace.as_of_day < d.pace.line.length
  const trendMonths = d.months_12.filter(m => !m.future)
  const empty = d.txns.length === 0 && d.trend.every((t) => t.spending_cents === 0 && t.income_cents === 0) && d.planned_income_cents === 0

  const periodLabel = d.period === 'year' ? String(d.year) : d.period === 'all' ? 'All imported dates' : title(d.month)
  const periodQuery = d.period === 'all' ? 'all_dates=true' : d.period === 'year' ? `year=${d.year}` : `month=${d.month}`
  const jumpMonth = (ym: string) => { setPeriodParam(''); setYearParam(ym.slice(0, 4)); setMonth(ym) }
  const jumpYear = (y: number) => { setYearParam(String(y)); setMonth(`${y}-${d.month.slice(5, 7)}`) }

  // Build 2-tier Sankey data (Planned vs Actual: Groups → Items)
  const activeGroups = d.groups.filter((g) => g.kind === 'EXPENSE' || g.kind === 'ALLOCATION')
  const sankeyGroups: SankeyGroup[] = activeGroups.map((g) => {
    const items = d.categories
      .filter((c) => c.group_id === g.id)
      .map((c) => ({ label: c.name, value: Math.max(0, sankeyMode === 'plan' ? (c.target_cents ?? 0) : c.spent_cents) }))
    const val = items.reduce((a, it) => a + it.value, 0)
    return { id: g.id, name: g.name, color: g.color, value: val, items }
  })
  if (sankeyMode === 'actual' && d.unlabelled_spending_cents > 0) {
    sankeyGroups.push({ id: 'unlabelled', name: 'Needs review', color: GREY, value: d.unlabelled_spending_cents, items: [{ label: 'Unlabelled', value: d.unlabelled_spending_cents }] })
  }
  const available=d.income_cents-d.spending_cents-d.allocated_cents
  const income=sankeyMode==='plan'?d.planned_income_cents:d.income_cents
  const rest=income-sankeyGroups.reduce((sum,g)=>sum+g.value,0)
  if(rest>0) sankeyGroups.push({id:'remaining',name:'Still available',color:'#92a1ba',value:rest,items:[]})
  const top=Math.max(1,...trendMonths.flatMap(m=>[m.actual_expenses_cents,m.expense_target_cents,m.recorded_income_cents]))*1.08
  const line=(values:number[])=>values.map((v,i)=>[(i+.5)*100/values.length,100-v*100/top].join(',')).join(' ')

  return (
    <>
      <Heading title="Expenses" subtitle={periodLabel+(readOnly?' · Expenses demo':'')}>
      <div className="sub" aria-label="Spending views">
        {(['Overview','Budgets and labels','Transactions','Import'] as const).map(v=>
          <button key={v} aria-pressed={view===v} onClick={()=>setView(v)}>{v==='Budgets and labels'?'Budget':v}</button>)}
      </div>
      </Heading>
      {view === 'Import' ? <><BankImport readOnly={readOnly} onView={() => { setLedgerCategory(''); setView('Transactions') }} onDone={(latest) => { if (latest && latest !== month) { setPeriodParam(''); setMonth(latest) } else void load() }} />
      <article><h3>Remembered merchants · {d.rules.length}</h3>
      <p className="muted">Confirm assignments in Transactions. Manage saved rules in Budget.</p>
      {d.rules.map(r=><div key={r.id} className="between rule"><span>{r.keyword}</span><b>{name(r.category_id)}</b></div>)}</article></> :
      view === 'Budgets and labels' ? <BudgetsAndLabels key={d.month} month={d.month} changeMonth={jumpMonth} readOnly={readOnly} groups={d.groups} categories={d.categories} rules={d.rules} payroll={d.payroll} extraIncome={d.extra_income} onChange={reload} /> :
      view === 'Transactions' ? <TransactionsView readOnly={readOnly} d={d} initialCategory={ledgerCategory} groupColor={groupColor} onAddTxn={(body) => run(api('/api/spend/txns', 'POST', body), 'Added.')} onChange={reload} /> : <>

      <div className="expense">
      <div className="between">
        <div className="periods">{d.months_12.map((m,i)=>
          <button key={m.month} aria-pressed={d.period==='month' && d.month===m.month} onClick={()=>{jumpMonth(m.month);setView('Overview')}}>{MONTHS[i]}</button>)}</div>
        <div className="between">
          <button className="link" aria-label="Previous year" onClick={()=>jumpYear(d.year-1)}>‹</button>
          <select className="mini" aria-label="Tracking period" value={d.period} onChange={e=>{setPeriodParam(e.target.value==='month'?'':e.target.value);setYearParam(String(d.year))}}>
            <option value="month">{d.year}</option><option value="year">Full year ({d.year})</option><option value="all">All imported dates</option>
          </select>
          <button className="link" aria-label="Next year" onClick={()=>jumpYear(d.year+1)}>›</button>
        </div>
      </div>
      {empty && <section className="card muted">No spending recorded yet. Choose Import to upload a CSV or Excel statement.</section>}
      <article className="flowhead">
        <div><span>Net pay</span><b>{money(d.income_cents)}</b></div>
        <div><span>Spent</span><b>{money(d.spending_cents)}</b></div>
        <div><span>Saved &amp; invested</span><b>{money(d.allocated_cents)}</b></div>
        <div className={available<0?'bad':'good'}><span>Still available</span><b>{money(available)}</b></div>
      </article>
      <div className="expgrid">
        <article>
          <div className="between"><h3>Where the money goes</h3>
            <div className="pills"><button aria-pressed={sankeyMode==='actual'} onClick={()=>setSankeyMode('actual')}>Actual</button><button aria-pressed={sankeyMode==='plan'} onClick={()=>setSankeyMode('plan')}>Plan</button></div>
          </div>
          <div className="between flowlabel"><span>Net pay · {money(income)}</span><span>{sankeyMode==='plan'?'Planned':'Recorded'}</span></div>
          {sankeyGroups.some(g=>g.value>0)?<TwoTierSankey groups={sankeyGroups} detailed={sankeyDetail}/>:<p>No cash flows in this period.</p>}
          <div className="between"><button className="link" onClick={()=>setSankeyDetail(!sankeyDetail)}>{sankeyDetail?'By group':'Show line items'}</button>
            {d.coverage_date && <small>Latest transaction · {d.coverage_date}</small>}</div>
          {rest<0 && <p>Outflows exceed income by {money(-rest)}.</p>}
        </article>
        <article><div className="between"><h3>Actual vs budget</h3><button className="outline" onClick={()=>setView('Budgets and labels')}>Budget →</button></div>
          {activeGroups.filter(g=>g.spent_cents||g.target_cents).map(g=>
            <div key={g.id} className="bucket"><div className="between"><b>{g.name}</b><span>{money(g.spent_cents)} / {money(g.target_cents)}</span></div>
              <div className="track"><i style={{width:Math.max(0,Math.min(100,g.spent_cents/Math.max(1,g.target_cents)*100))+'%',background:g.color}}/></div>
              {g.spent_cents>g.target_cents && <small className="down">{money(g.spent_cents-g.target_cents)} over</small>}
            </div>)}
          {d.unlabelled>0 && <button className="link" onClick={()=>{setLedgerCategory('none');setView('Transactions')}}>{d.unlabelled} to review →</button>}
        </article>
      </div>
      {trendMonths.length>0 && <article><h3>Monthly spending · {d.year}</h3>
        <div className="trendkey"><span>Spending</span><span>Spending budget</span><span>Net income</span></div>
        <div className="trendplot">{trendMonths.map((m,i)=><button key={m.month} className="trendmonth" aria-pressed={m.month===d.month} onClick={()=>jumpMonth(m.month)} title={MONTHS[i]+' · '+money(m.actual_expenses_cents)+' spent · '+money(m.expense_target_cents)+' budget · '+money(m.recorded_income_cents)+' net'}>
          <i style={{bottom:0,height:Math.max(0,m.actual_expenses_cents/top*100)+'%'}}/><span>{MONTHS[i]}</span><b>{money(m.actual_expenses_cents)}</b></button>)}
          <svg viewBox="0 0 100 100" className="trendlines" preserveAspectRatio="none" fill="none" strokeWidth="2.5">
            <polyline vectorEffect="non-scaling-stroke" stroke="#c0541d" strokeDasharray="7 4" points={line(trendMonths.map(m=>m.expense_target_cents))}/>
            <polyline vectorEffect="non-scaling-stroke" stroke="#078467" points={line(trendMonths.map(m=>m.recorded_income_cents))}/>
          </svg></div>
        <small>Spending targets exclude savings and investments. Income reflects posted transactions.</small>
      </article>}
      <div className="cols">
      <div className="col">
      {!empty && <>
        <details><summary>Category breakdown</summary>
            {activeGroups.map((g) => {
              const items = d.categories.filter((c) => c.group_id === g.id && (c.spent_cents !== 0 || (c.budget_cents != null && c.budget_cents > 0)))
              if (items.length === 0 && g.target_cents === 0) return null
              return (
                <div key={g.id}>
                  <div className="group-head">
                    <b><i className="dot" style={k(g.color)} />{g.name} {g.kind === 'ALLOCATION' && <span className="tag">Allocation</span>}</b>
                    <span className="small">{money(g.spent_cents)}{g.target_cents > 0 && <span className="muted"> of {money(g.target_cents)}</span>}</span>
                  </div>
                  {items.map((c) => {
                    const target = c.target_cents ?? c.budget_cents
                    const over = c.kind === 'EXPENSE' && target != null && target > 0 && c.spent_cents > target
                    const width = target && target > 0 ? Math.min(100, (Math.max(0, c.spent_cents) / target) * 100) : (c.spent_cents > 0 ? 100 : 0)
                    return (
                      <button className="item plain" key={c.id} onClick={() => { setLedgerCategory(String(c.id)); setView('Transactions') }}>
                        <span className="avatar emoji" style={k(g.color)} aria-hidden="true">{emoji(c.name)}</span>
                        <span className="grow">
                          <span className="kv"><b>{c.name}{c.basis === 'PAYCHEQUE' && <span className="muted small"> · /pay</span>}</b><span className={over ? 'down' : ''}>{money(c.spent_cents)}{target != null && <span className="muted small"> of {money(target)}</span>}</span></span>
                          <span className={`bar thin ${over ? 'over' : ''}`} aria-hidden="true"><i style={{ ...k(g.color), width: `${width}%` }} /></span>
                          {over && <span className="small down">Over budget by {money(c.spent_cents - target!)}</span>}
                        </span>
                      </button>
                    )
                  })}
                </div>
              )
            })}
            {d.unlabelled > 0 && (
              <button className="pos plain" onClick={() => { setLedgerCategory('none'); setView('Transactions') }}>
                <div className="kv"><b className="warn">{d.unlabelled} without a label</b><span>{money(d.unlabelled_spending_cents)}</span></div>
              </button>
            )}
        </details>
          {d.pace && (
            <section className="card">
              <h3>Spending pace</h3>
              <span className="small">{running ? 'On track for' : 'Ended at'} <b>{money(paceEnd)}</b>, <span className={paceEnd > usualEnd ? 'down' : 'up'}>{money(Math.abs(paceEnd - usualEnd))} {paceEnd > usualEnd ? 'more' : 'less'}</span> than a typical month.</span>
              <AreaChart dates={d.pace.line.map((_, i) => `Day ${i + 1}`)} lines={[{ label: 'This month', values: d.pace.line, color: hue(1) }, { label: 'Typical month', values: d.pace.typical, color: GREY, dashed: true }]} />
              {running && <span className="muted small">After day {d.pace.as_of_day}, today, the line assumes the rest of the month goes the way it usually does.</span>}
            </section>
          )}

        </>}
      </div><div className="col">
      {d.recurring.items.length > 0 && (
        <section className="card">
          <h3>Upcoming bills &amp; subscriptions</h3>
          <strong className="big">{money(d.recurring.monthly_cents)} <span className="muted small">a month</span></strong>
          <Why label="How these are found">Charges that come back on a steady rhythm for a steady amount.</Why>
          {d.recurring.items.map((b) => (
            <div className="item" key={b.name}>
              <span className="avatar emoji" style={k(groupColor(d.categories.find((c) => c.id === b.category_id)?.group_id ?? null, name(b.category_id)))} aria-hidden="true">{emoji(name(b.category_id))}</span>
              <span className="grow">
                <span className="kv"><b>{b.name}</b><b>{exact(b.amount_cents)}</b></span>
                <span className="muted small">
                  {b.month_dates.length > 0
                    ? `Paid ${b.month_dates.join(', ')} · every ${b.every} · next ${b.next}`
                    : `Due ${b.next}${b.last_date ? ` · last ${b.last_date}` : ''} · every ${b.every}`}
                </span>
                {b.change_cents != null && <span className={`small ${b.change_cents > 0 ? 'down' : 'up'}`}>{b.change_cents > 0 ? 'Up' : 'Down'} {money(Math.abs(b.change_cents))} since {b.changed_on}</span>}
              </span>
            </div>
          ))}
        </section>
      )}

      {!empty && (
        <section className="card">
          <span className="label">Cash exclusions &amp; reconciliation</span>
          <div className="kv small"><span className="muted">Excluded card payments &amp; internal transfers</span><b>{exact(d.reconciliation.transfers_cents)}</b></div>
          <div className="kv small"><span className="muted">Unlabelled entries awaiting review</span><b>{d.reconciliation.unlabelled_count}</b></div>
          <span className="muted small">Transfers and card repayments are excluded from spending so purchases are not counted twice.</span>
        </section>
      )}
      </div>
      </div></div>
      </>}
    </>
  )
}

function TransactionsView({
  readOnly, d, initialCategory, groupColor, onAddTxn, onChange,
}: {
  readOnly: boolean
  d: Overview
  initialCategory: string
  groupColor: (gid: number | null, fallbackName: string) => string
  onAddTxn: (body: unknown) => Promise<boolean>
  onChange: () => void
}) {
  const [q, setQ] = useState('')
  const [source, setSource] = useState('')
  const [category, setCategory] = useState(initialCategory)
  const [allDates, setAllDates] = useState(false)
  const [page, setPage] = useState(1)
  const [applySimilar, setApplySimilar] = useState(true)
  const [data, setData] = useState<{ total: number; page: number; page_size: number; rows: Txn[] } | null>(null)
  const [note, setNote] = useState('')

  useEffect(() => { setCategory(initialCategory); setPage(1) }, [initialCategory])

  const catName = (id: number | null) => d.categories.find((c) => c.id === id)?.name ?? 'No label'
  const params = () => {
    const p = new URLSearchParams()
    if (q.trim()) p.set('q', q.trim())
    if (source) p.set('source', source)
    if (category) p.set('category', category)
    if (allDates) p.set('all_dates', 'true')
    else if (d.period === 'year') p.set('year', String(d.year))
    else p.set('month', d.month)
    p.set('page', String(page))
    return p
  }
  const loadList = () => api<{ total: number; page: number; page_size: number; rows: Txn[] }>('/api/spend/txns?' + params()).then(setData).catch((e) => setNote(e.message))
  useEffect(() => { void loadList() }, [q, source, category, allDates, page, d.month, d.period, d.year])

  const relabel = (t: Txn, value: string) => {
    const learn = applySimilar && !isGenericTransfer(t.description, t.detail)
    return api<{ keyword: string | null; also_updated: number }>(`/api/spend/txns/${t.id}`, 'PUT', { category_id: value ? Number(value) : null, apply_similar: learn })
      .then((r) => { setNote(r.keyword ? `Remembered "${r.keyword}" → ${catName(Number(value))}${r.also_updated ? ` (${r.also_updated} more updated)` : ''}.` : 'Updated this entry.'); loadList(); onChange() })
      .catch((e) => setNote(e.message))
  }

  const autoLabel = () =>
    api<{ updated: number }>('/api/spend/reclassify', 'POST')
      .then((r) => { setNote(r.updated ? `Auto-labelled ${r.updated} matching transaction${r.updated === 1 ? '' : 's'}.` : 'No additional unlabelled matches found.'); loadList(); onChange() })
      .catch((e) => setNote(e.message))

  const csvUrl = '/api/spend/txns.csv?' + params().toString()
  const xlsxUrl = '/api/spend/txns.xlsx?' + params().toString()
  return (
    <>
      <section className="card span">
        <div className="kv">
          <h3>Transactions · {data?.total ?? '…'}</h3>
          <span className="row tight">
            {!readOnly && d.unlabelled > 0 && <button type="button" className="btn sm" onClick={autoLabel}>Auto-label unlabelled</button>}
            <a className="btn sm ghost" href={csvUrl} download>Export CSV</a>
            <a className="btn sm ghost" href={xlsxUrl} download>Export Excel (.xlsx)</a>
          </span>
        </div>
        <div className="row">
          <input type="search" aria-label="Search merchant, detail, or date" placeholder="Search merchant, detail, or date…" value={q} onChange={(e) => { setQ(e.target.value); setPage(1) }} />
          <select aria-label="Filter source" value={source} onChange={(e) => { setSource(e.target.value); setPage(1) }}>
            <option value="">All accounts</option>
            {['Scotiabank', 'RBC', 'BMO', 'TD or CIBC', 'bank', 'manual', 'demo'].map((s) => <option key={s} value={s}>{s}</option>)}
          </select>
          <select aria-label="Filter category" value={category} onChange={(e) => { setCategory(e.target.value); setPage(1) }}>
            <option value="">All categories</option>
            <option value="none">Unlabelled / needs review</option>
            {d.categories.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
          </select>
        </div>
        <div className="kv small">
          <label><input type="checkbox" className="tick" checked={allDates} onChange={(e) => { setAllDates(e.target.checked); setPage(1) }} /> All dates</label>
          {!readOnly && <label><input type="checkbox" className="tick" checked={applySimilar} onChange={(e) => setApplySimilar(e.target.checked)} /> Remember merchant rule &amp; apply to future/similar</label>}
        </div>
        {note && <p className="small" role="status">{note}</p>}
        {data && (
          <>
            <div className="performance-table ledgerRows"><table><thead><tr><th>Date</th><th>Merchant</th><th>Source</th><th>Category</th><th>Amount</th></tr></thead><tbody>
            {data.rows.map((t) => {
              const cat = d.categories.find((c) => c.id === t.category_id)
              const labelText = cat?.name ?? 'No label'
              return (
                <tr key={t.id}>
                  <th>{t.date}</th>
                  <td data-label="Merchant"><b>{t.description}</b>{t.detail && <small> · {t.detail}</small>}</td>
                  <td data-label="Source">{t.source}{t.txn_type && ' · '+t.txn_type}</td>
                  <td data-label="Category">
                      {readOnly ? <span>{labelText}</span> : (
                        <span className="row tight">
                          <select aria-label={`Ledger label for ${t.description}`} className="mini" value={t.category_id ?? ''} onChange={(e) => relabel(t, e.target.value)}>
                            <option value="">No label</option>
                            {d.categories.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
                          </select>
                          <button className="link small" onClick={() => api(`/api/spend/txns/${t.id}`, 'DELETE').then(() => { loadList(); onChange() }).catch((e) => setNote(e.message))}>Delete</button>
                        </span>
                      )}
                  </td>
                  <td data-label="Amount" className={t.amount_cents>0?'up':''}>{exact(t.amount_cents)}</td>
                </tr>
              )
            })}
            </tbody></table></div>
            {data.total > data.page_size && (
              <div className="kv small">
                <button className="btn sm ghost" disabled={page <= 1} onClick={() => setPage(page - 1)}>Previous</button>
                <span>Page {page} of {Math.ceil(data.total / data.page_size)}</span>
                <button className="btn sm ghost" disabled={page * data.page_size >= data.total} onClick={() => setPage(page + 1)}>Next</button>
              </div>
            )}
          </>
        )}
      </section>
      {!readOnly && <AddByHand categories={d.categories} onAdd={async (body) => { const ok = await onAddTxn(body); if (ok) void loadList(); return ok }} />}
    </>
  )
}

function AddByHand({ categories, onAdd }: { categories: Category[]; onAdd: (body: unknown) => Promise<boolean> }) {
  const [busy, setBusy] = useState(false)
  const [f, setF] = useState({ date: today(), description: '', amount: '', category: '', income: false })
  return (
    <details className="card">
      <summary>Add one by hand</summary>
      <form className="stack" onSubmit={async (e) => { e.preventDefault(); setBusy(true); const saved = await onAdd({ date: f.date, description: f.description, amount: f.amount, income: f.income, category_id: f.category ? Number(f.category) : null }); setBusy(false); if (saved) setF({ ...f, description: '', amount: '' }) }}>
        <input aria-label="Description" placeholder="Description" value={f.description} onChange={(e) => setF({ ...f, description: e.target.value })} required maxLength={200} />
        <div className="row">
          <input aria-label="Amount" placeholder="Amount" inputMode="decimal" value={f.amount} onChange={(e) => setF({ ...f, amount: e.target.value })} required />
          <input aria-label="Date" type="date" value={f.date} onChange={(e) => setF({ ...f, date: e.target.value })} required />
        </div>
        <div className="row">
          <select aria-label="Label" value={f.category} onChange={(e) => setF({ ...f, category: e.target.value })}>
            <option value="">Guess the label</option>
            {categories.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
          </select>
          <label className="small"><input type="checkbox" className="tick" checked={f.income} onChange={(e) => setF({ ...f, income: e.target.checked })} /> Money in</label>
        </div>
        <button className="btn sm" disabled={busy}>Add</button>
      </form>
    </details>
  )
}

function BankImport({ readOnly, onDone, onView }: { readOnly: boolean; onDone: (month?: string) => void; onView: () => void }) {
  const [note, setNote] = useState('')
  const [account, setAccount] = useState('')
  const [sourceKind, setSourceKind] = useState<'auto' | 'bank' | 'credit'>('auto')
  const [file, setFile] = useState<File | null>(null)
  const [sheets, setSheets] = useState<string[]>([])
  const [sheet, setSheet] = useState('')
  const [busy, setBusy] = useState(false)
  const [finished, setFinished] = useState(false)
  const upload = async (e: FormEvent) => {
    e.preventDefault()
    if (readOnly || !file || busy) return
    setBusy(true); setNote(''); setFinished(false)
    try {
      const q = new URLSearchParams({ account, ...(sheet ? { sheet } : {}), ...(sourceKind !== 'auto' ? { source_kind: sourceKind } : {}) })
      const result = await api<{ sheets: string[] } | { read: number; imported: number; skipped: number; unlabelled: number; latest_month?: string }>('/api/spend/import-file?' + q, 'POST', file)
      if ('sheets' in result) { setSheets(result.sheets); setSheet(result.sheets[0]); setNote('Select the worksheet with your transactions, then import it.'); return }
      setNote(`${result.read} read. ${result.imported} added, ${result.skipped} already imported. ${result.unlabelled} need a label.`)
      setFinished(true); onDone(result.latest_month)
    } catch (err) { setNote((err as Error).message) } finally { setBusy(false) }
  }
  return <form className="card span stack" onSubmit={upload}>
    <h2>Import transactions (CSV or Excel)</h2>
    <p className="small muted">Upload a bank or credit card statement. Matching merchant rules are applied automatically and duplicate rows are skipped.</p>
    {readOnly && <div className="card alert"><span className="small">Demo account is read-only. Sign in with Google to upload CSV or Excel files into your account.</span></div>}
    <label>CSV or Excel file (.xlsx or .xls)
    <input type="file" disabled={readOnly || busy} required accept=".csv,.xlsx,.xls" onChange={(e) => { setFile(e.target.files?.[0] ?? null); setSheets([]); setSheet(''); setNote(''); setFinished(false) }} /></label>
    {sheets.length > 0 && <label>Transaction worksheet<select disabled={readOnly || busy} value={sheet} onChange={(e) => { setSheet(e.target.value); setFinished(false); setNote('') }}>{sheets.map((s) => <option key={s}>{s}</option>)}</select></label>}
    <div className="row">
      <label className="field small">Statement format<select disabled={readOnly || busy} value={sourceKind} onChange={(e) => setSourceKind(e.target.value as typeof sourceKind)}><option value="auto">Auto-detect</option><option value="bank">Bank account</option><option value="credit">Credit card</option></select></label>
      <label className="field small">Account nickname <small>(if no account #)</small><input disabled={readOnly || busy} value={account} maxLength={60} placeholder="e.g. Chequing or Visa" onChange={(e) => { setAccount(e.target.value); setFinished(false) }} /></label>
    </div>
    <small className="muted">Supports RBC, Scotiabank, BMO, TD, CIBC, multi-sheet Excel workbooks, or custom CSV/Excel tables (Date, Description/Item, Amount or Debit/Credit, plus optional Category &amp; Group columns). CAD amounts.</small>
    {!finished && <button className="btn" disabled={readOnly || busy || !file}>{busy ? 'Reading…' : 'Import transactions'}</button>}
    {note && <p role="status">{note}</p>}
    {finished && <button className="btn" type="button" onClick={onView}>View transactions</button>}
  </form>
}

function BudgetAmountInput({ id, valueCents, disabled, onSave }: { id: string; valueCents: number | null; disabled: boolean; onSave: (budget: string | null) => void }) {
  const fmt = (c: number | null) => (c == null ? '' : String(c / 100))
  const [draft, setDraft] = useState(fmt(valueCents))
  useEffect(() => { setDraft(fmt(valueCents)) }, [valueCents])
  const commit = () => {
    const trimmed = draft.trim()
    if (trimmed !== fmt(valueCents)) onSave(trimmed || null)
  }
  return (
    <input id={id} disabled={disabled} className="mini" inputMode="decimal" placeholder="none" value={draft}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); e.currentTarget.blur() } }} />
  )
}

export function BudgetsAndLabels({
  month, changeMonth, readOnly, groups, categories, rules, payroll, extraIncome, onChange,
}: {
  readOnly: boolean
  month: string
  changeMonth: (month:string) => void
  groups: CategoryGroup[]
  categories: Category[]
  rules: { id: number; keyword: string; category_id: number }[]
  payroll: Payroll
  extraIncome: ExtraIncome[]
  onChange: () => void
}) {
  const [note, setNote] = useState('')
  const [removing, setRemoving] = useState<{ id: number; name: string; dest: string } | null>(null)
  const [removingGroup, setRemovingGroup] = useState<{ id: number; name: string; count: number; dest: string } | null>(null)
  const [editingGroup, setEditingGroup] = useState<{ id: number; name: string; kind: 'EXPENSE' | 'ALLOCATION'; color: string } | null>(null)
  const [editingCat, setEditingCat] = useState<{ id: number; name: string; group_id: number; basis: 'MONTHLY' | 'PAYCHEQUE' } | null>(null)
  const [newGroup, setNewGroup] = useState({ name: '', kind: 'EXPENSE', color: '#2563eb' })
  const [newLabel, setNewLabel] = useState({ name: '', group_id: '', basis: 'MONTHLY' as 'MONTHLY' | 'PAYCHEQUE', budget: '' })
  const [newRule, setNewRule] = useState({ keyword: '', category_id: '' })
  const [pay, setPay] = useState({ frequency: payroll.frequency, amount: String(payroll.amount_cents / 100), anchor_date: payroll.anchor_date, first_day: String(payroll.first_day), second_day: String(payroll.second_day) })
  const [extra, setExtra] = useState({ date: today(), label: '', amount: '' })

  const run = (call: Promise<unknown>, done = '') => call.then(() => { setNote(done); onChange(); return true }).catch((e) => { setNote(e.message); return false })
  const name = (id: number) => categories.find((c) => c.id === id)?.name ?? 'No label'
  const [offset, setOffset] = useState('')
  const editableGroups = groups.filter((g) => g.kind === 'EXPENSE' || g.kind === 'ALLOCATION')

  return (
    <>
      <section className="card allocationHead">
        <h2>Monthly allocations</h2>
        <div className="calendar-fields">
          <label className="field small">Effective month<input type="month" value={month} onChange={e=>{if(e.target.value)changeMonth(e.target.value)}} /></label>
          <label className="field small">Balance amount changes against<select value={offset} disabled={readOnly} onChange={e=>setOffset(e.target.value)}>
            <option value="">No offset · allow overrun</option>
            {categories.filter(c=>c.kind==='EXPENSE'||c.kind==='ALLOCATION').map(c=><option key={c.id} value={c.id}>{c.name} · {c.basis==='MONTHLY'?'monthly':'per pay'}</option>)}
          </select></label>
        </div>
        <small className="muted">Amounts and frequency carry forward until the next saved change. Offsets move the difference between two lines of the same frequency. Category names and groups apply across years.</small>
      </section>
      <details className="card">
        <summary>Net payroll &amp; planned extra income</summary>
        <span className="muted small">Set expected take-home pay here for the budget. Bank deposits categorized as Income update recorded income and leave this schedule unchanged.</span>
        <form className="calendar-fields" onSubmit={(e) => { e.preventDefault(); run(api('/api/spend/payroll', 'PUT', { frequency: pay.frequency, amount: pay.amount || '0', anchor_date: pay.anchor_date, first_day: Number(pay.first_day), second_day: Number(pay.second_day) }), 'Pay schedule saved.') }}>
          <label className="field small">Frequency<select disabled={readOnly} value={pay.frequency} onChange={(e) => setPay({ ...pay, frequency: e.target.value as Payroll['frequency'] })}><option value="weekly">Weekly (7 days)</option><option value="biweekly">Biweekly (14 days)</option><option value="semimonthly">Semimonthly</option><option value="monthly">Monthly</option></select></label>
          <label className="field small">Net per paycheque ($)<input disabled={readOnly} inputMode="decimal" value={pay.amount} onChange={(e) => setPay({ ...pay, amount: e.target.value })} /></label>
          <label className="field small">Reference payday<input disabled={readOnly} type="date" value={pay.anchor_date} onChange={(e) => setPay({ ...pay, anchor_date: e.target.value })} /></label>
          {pay.frequency === 'semimonthly' && <>
            <label className="field small">First day<input disabled={readOnly} type="number" min={1} max={27} value={pay.first_day} onChange={(e) => setPay({ ...pay, first_day: e.target.value })} /></label>
            <label className="field small">Second day (31 = end)<input disabled={readOnly} type="number" min={2} max={31} value={pay.second_day} onChange={(e) => setPay({ ...pay, second_day: e.target.value })} /></label>
          </>}
          {!readOnly && <button className="btn sm">Save pay</button>}
        </form>
        <details className="rowform">
          <summary>Additional planned income ({extraIncome.length})</summary>
          {!readOnly && <form className="row" onSubmit={(e) => { e.preventDefault(); run(api('/api/spend/extra-income', 'POST', extra), 'Added extra income.').then((ok) => ok && setExtra({ ...extra, label: '', amount: '' })) }}>
            <input aria-label="Expected date" type="date" value={extra.date} onChange={(e) => setExtra({ ...extra, date: e.target.value })} required />
            <input aria-label="Description" placeholder="Bonus or reimbursement" value={extra.label} onChange={(e) => setExtra({ ...extra, label: e.target.value })} required maxLength={80} />
            <input aria-label="Net amount" placeholder="Amount $" inputMode="decimal" value={extra.amount} onChange={(e) => setExtra({ ...extra, amount: e.target.value })} required />
            <button className="btn sm">Add</button>
          </form>}
          {extraIncome.map((x) => (
            <div className="kv small" key={x.id}><span>{x.date} · {x.label}</span><span className="row tight"><b>{exact(x.amount_cents)}</b>{!readOnly && <button className="link small" onClick={() => run(api(`/api/spend/extra-income/${x.id}`, 'DELETE'))}>Remove</button>}</span></div>
          ))}
        </details>
      </details>

      <section className="card budgetGroups">
        <h3>Budget groups &amp; line items</h3>
        <span className="muted small">
          {readOnly
            ? 'Demo account is read-only. Sign in to add, rename, move, or remove budget groups and items.'
            : 'Add, rename, re-group, or remove groups and budget items safely — transactions and rules move with them.'}
        </span>
        {editableGroups.map((g) => {
          const items = categories.filter((c) => c.group_id === g.id)
          const isEditingGroup = editingGroup?.id === g.id
          const otherGroups = editableGroups.filter((o) => o.id !== g.id)
          return (
            <div key={g.id} className="pos">
              <div className="kv">
                <b><i className="dot" style={k(g.color)} />{g.name} <span className="tag">{g.kind === 'ALLOCATION' ? 'Allocation' : 'Expense'}</span></b>
                <span className="row tight">
                  <span className="small muted">{money(g.target_cents)}</span>
                  {!readOnly && (
                    <>
                      <button className="link small" onClick={() => setEditingGroup(isEditingGroup ? null : { id: g.id, name: g.name, kind: g.kind === 'ALLOCATION' ? 'ALLOCATION' : 'EXPENSE', color: g.color })}>{isEditingGroup ? 'Cancel' : 'Edit'}</button>
                      {(items.length === 0 || otherGroups.length > 0) && (
                        <button className="link small" onClick={() => {
                          if (items.length === 0) void run(api(`/api/spend/groups/${g.id}`, 'DELETE'), 'Group removed.')
                          else setRemovingGroup({ id: g.id, name: g.name, count: items.length, dest: String(otherGroups[0].id) })
                        }}>Delete group</button>
                      )}
                    </>
                  )}
                </span>
              </div>
              {isEditingGroup && editingGroup && (
                <form className="row" onSubmit={(e) => { e.preventDefault(); run(api(`/api/spend/groups/${g.id}`, 'PUT', { name: editingGroup.name, kind: editingGroup.kind, color: editingGroup.color }), 'Group saved.').then((ok) => ok && setEditingGroup(null)) }}>
                  <input aria-label="Edit group name" value={editingGroup.name} onChange={(e) => setEditingGroup({ ...editingGroup, name: e.target.value })} required maxLength={40} />
                  <select aria-label="Edit group type" value={editingGroup.kind} onChange={(e) => setEditingGroup({ ...editingGroup, kind: e.target.value as 'EXPENSE' | 'ALLOCATION' })}><option value="EXPENSE">Expense group</option><option value="ALLOCATION">Allocation group</option></select>
                  <input aria-label="Edit group color" type="color" className="color-pick" value={editingGroup.color} onChange={(e) => setEditingGroup({ ...editingGroup, color: e.target.value })} />
                  <button className="btn sm">Save group</button>
                </form>
              )}
              {removingGroup?.id === g.id && (
                <div className="card alert">
                  <span className="small">Move {removingGroup.count} item{removingGroup.count === 1 ? '' : 's'} from <b>{removingGroup.name}</b> to:</span>
                  <div className="row">
                    <select aria-label="Destination group for items" value={removingGroup.dest} onChange={(e) => setRemovingGroup({ ...removingGroup, dest: e.target.value })}>
                      {otherGroups.map((o) => <option key={o.id} value={o.id}>{o.name}</option>)}
                    </select>
                    <button className="btn sm" onClick={() => { const rg = removingGroup; setRemovingGroup(null); void run(api(`/api/spend/groups/${rg.id}?reassign_to=${encodeURIComponent(rg.dest)}`, 'DELETE'), 'Group deleted and items moved.') }}>Confirm delete</button>
                    <button className="btn sm ghost" onClick={() => setRemovingGroup(null)}>Cancel</button>
                  </div>
                </div>
              )}
              {items.map((c) => {
                const isEditingItem = editingCat?.id === c.id
                return (
                  <div key={c.id}>
                    <div className="kv budget">
                      <label htmlFor={`b${c.id}`}>{c.name}</label>
                      <span className="row tight">
                        <select aria-label={`${c.name} basis`} className="mini" disabled={readOnly} value={c.basis} onChange={(e) => run(api(`/api/spend/categories/${c.id}`, 'PUT', { month, budget:c.budget_cents == null ? null : String(c.budget_cents/100), basis: e.target.value }), 'Basis saved.')}>
                          <option value="MONTHLY">/ month</option>
                          <option value="PAYCHEQUE">/ pay</option>
                        </select>
                        <BudgetAmountInput id={`b${c.id}`} valueCents={c.budget_cents} disabled={readOnly}
                          onSave={(v) => run(api(`/api/spend/categories/${c.id}`, 'PUT', { month, budget: v, offset: offset ? Number(offset) : null }), 'Budget saved.')} />
                        {!readOnly && (
                          <>
                            <button className="link small" onClick={() => setEditingCat(isEditingItem ? null : { id: c.id, name: c.name, group_id: g.id, basis: c.basis })}>{isEditingItem ? 'Cancel' : 'Edit'}</button>
                            <button className="link small" onClick={() => setRemoving({ id: c.id, name: c.name, dest: String(categories.find((o) => o.id !== c.id)?.id ?? 'none') })}>Remove</button>
                          </>
                        )}
                      </span>
                    </div>
                    {isEditingItem && editingCat && (
                      <form className="row" onSubmit={(e) => { e.preventDefault(); run(api(`/api/spend/categories/${c.id}/meta`, 'PUT', { name: editingCat.name, group_id: editingCat.group_id, basis: editingCat.basis }), 'Item updated.').then((ok) => ok && setEditingCat(null)) }}>
                        <input aria-label="Rename item" value={editingCat.name} onChange={(e) => setEditingCat({ ...editingCat, name: e.target.value })} required maxLength={40} />
                        <select aria-label="Move to group" value={editingCat.group_id} onChange={(e) => setEditingCat({ ...editingCat, group_id: Number(e.target.value) })}>
                          {editableGroups.map((og) => <option key={og.id} value={og.id}>{og.name} ({og.kind === 'ALLOCATION' ? 'Allocation' : 'Expense'})</option>)}
                        </select>
                        <button className="btn sm">Save</button>
                      </form>
                    )}
                  </div>
                )
              })}
            </div>
          )
        })}

        {removing && (
          <div className="card alert">
            <span className="small">Move any transactions &amp; rules from <b>{removing.name}</b> to:</span>
            <div className="row">
              <select aria-label="Destination category" value={removing.dest} onChange={(e) => setRemoving({ ...removing, dest: e.target.value })}>
                <option value="none">Leave unlabelled</option>
                {categories.filter((c) => c.id !== removing.id).map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </select>
              <button className="btn sm" onClick={() => { const r = removing; setRemoving(null); run(api(`/api/spend/categories/${r.id}?reassign_to=${encodeURIComponent(r.dest)}`, 'DELETE'), 'Category removed and entries reassigned.') }}>Confirm remove</button>
              <button className="btn sm ghost" onClick={() => setRemoving(null)}>Cancel</button>
            </div>
          </div>
        )}

        <form className="row" onSubmit={(e: FormEvent<HTMLFormElement>) => {
          e.preventDefault()
          if (readOnly) return
          run(api('/api/spend/categories', 'POST', {
            month, name: newLabel.name,
            ...(newLabel.group_id ? { group_id: Number(newLabel.group_id) } : {}),
            basis: newLabel.basis,
            ...(newLabel.budget.trim() ? { budget: newLabel.budget.trim() } : {}),
          }), 'Label added.').then((saved) => { if (saved) setNewLabel({ ...newLabel, name: '', budget: '' }) })
        }}>
          <input name="name" aria-label="New label" placeholder="New label" value={newLabel.name} onChange={(e) => setNewLabel({ ...newLabel, name: e.target.value })} disabled={readOnly} required maxLength={40} />
          <select aria-label="Destination group" value={newLabel.group_id} disabled={readOnly} onChange={(e) => setNewLabel({ ...newLabel, group_id: e.target.value })}>
            <option value="">Default group</option>
            {editableGroups.map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
          </select>
          <select aria-label="Target cadence" value={newLabel.basis} disabled={readOnly} onChange={(e) => setNewLabel({ ...newLabel, basis: e.target.value as 'MONTHLY' | 'PAYCHEQUE' })}>
            <option value="MONTHLY">/ month</option>
            <option value="PAYCHEQUE">/ pay</option>
          </select>
          <input aria-label="Starting budget" inputMode="decimal" placeholder="Budget $" value={newLabel.budget} disabled={readOnly} onChange={(e) => setNewLabel({ ...newLabel, budget: e.target.value })} />
          <button className="btn sm" disabled={readOnly}>Add label</button>
        </form>
        <form className="row" onSubmit={(e) => { e.preventDefault(); if (!readOnly) run(api('/api/spend/groups', 'POST', newGroup), 'Group added.').then((ok) => ok && setNewGroup({ ...newGroup, name: '' })) }}>
          <input aria-label="New group name" placeholder="New group name" value={newGroup.name} disabled={readOnly} onChange={(e) => setNewGroup({ ...newGroup, name: e.target.value })} required maxLength={40} />
          <select aria-label="Group type" value={newGroup.kind} disabled={readOnly} onChange={(e) => setNewGroup({ ...newGroup, kind: e.target.value })}><option value="EXPENSE">Expense group</option><option value="ALLOCATION">Allocation group</option></select>
          <input aria-label="Group color" type="color" className="color-pick" value={newGroup.color} disabled={readOnly} onChange={(e) => setNewGroup({ ...newGroup, color: e.target.value })} />
          <button className="btn sm ghost" disabled={readOnly}>Add group</button>
        </form>

        <div className="pos">
          <div className="kv">
            <span className="label">Remembered merchants ({rules.length})</span>
            {!readOnly && (
              <button type="button" className="link small" onClick={() => api<{ updated: number }>('/api/spend/reclassify', 'POST').then((r) => { setNote(r.updated ? `Auto-labelled ${r.updated} matching transaction${r.updated === 1 ? '' : 's'}.` : 'No additional unlabelled matches found.'); onChange() }).catch((e) => setNote(e.message))}>Auto-label unlabelled</button>
            )}
          </div>
          <span className="muted small">Keywords matched automatically against description and bank sub-description on every import or hand-entered row.</span>
          {!readOnly && (
            <form className="row" onSubmit={(e) => {
              e.preventDefault()
              const cid = Number(newRule.category_id)
              if (!cid) return
              api<{ keyword: string; also_updated: number }>('/api/spend/rules', 'POST', { keyword: newRule.keyword, category_id: cid, apply_existing: false })
                .then((r) => { setNote(`Saved rule "${r.keyword}"${r.also_updated ? ` (${r.also_updated} unlabelled matched)` : ''}.`); setNewRule({ keyword: '', category_id: '' }); onChange() })
                .catch((err) => setNote(err.message))
            }}>
              <input aria-label="Merchant keyword" placeholder="Keyword (e.g. costco, wyse)" value={newRule.keyword} onChange={(e) => setNewRule({ ...newRule, keyword: e.target.value })} required maxLength={60} />
              <select aria-label="Rule destination category" value={newRule.category_id} onChange={(e) => setNewRule({ ...newRule, category_id: e.target.value })} required>
                <option value="">Choose category…</option>
                {categories.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
              </select>
              <button className="btn sm ghost">Save rule</button>
            </form>
          )}
          {rules.map((r) => (
            <div className="kv small" key={r.id}><span>"{r.keyword}" → {name(r.category_id)}</span>{!readOnly && <button className="link small" onClick={() => run(api(`/api/spend/rules/${r.id}`, 'DELETE'))}>Forget</button>}</div>
          ))}
        </div>
        {note && <p className="small" role="status">{note}</p>}
      </section>
    </>
  )
}
