import Heading,{dateLabel} from './Heading'
import { FormEvent, useEffect, useRef, useState } from 'react'
import { api, compact, exact, money } from './api'
import { useParam, useView } from './navigation'
import SavedPlan, {type Revision} from './SavedPlan'
import { KIND_COLOR, Ring, k } from './viz'

type Line = { room: number; used: number; remaining: number }
type Buckets = { tfsa: number; fhsa: number; rrsp: number; rrsp_employer: number; dcpp: number; non_sheltered: number }
type Summary = {
  year: number
  rrsp_tax_year: number
  tfsa: Line; fhsa_yearly: Line; fhsa_lifetime: Line; rrsp: Line
  contributions: Buckets
  withdrawals: Buckets
  penalty: { rrsp_excess: number; rrsp_monthly: number; tfsa_excess: number; tfsa_monthly: number; tfsa_tax_to_date: number; fhsa_excess: number; fhsa_monthly: number; total_monthly: number }
  assumptions: { fhsa_open: boolean; gross_income: number; marginal_tax_rate: string; new_tfsa_room: number; fhsa_annual_limit: number; rrsp_annual_cap: number; employer_dcpp_annual: number }
}
type Settings = { province: string; pay_periods: number; plan_per_pay_cents: number; fill_order: string; base_year: number; tfsa_cents: number; fhsa_yearly_cents: number; fhsa_lifetime_cents: number; rrsp_cents: number; gross_income_cents: number; marginal_tax_rate: string; employer_dcpp_cents: number; annual_bonus_cents: number; refund_to_tfsa: boolean; employer_rrsp_pct: string; rrsp_reserve: string; bonus_at_source: boolean; bonus_to: string; tfsa_since: number | null; fhsa_since: number | null; fhsa_last_year: number | null; tfsa_before_cents: number; fhsa_before_cents: number }
type Parts = { fhsa: number; rrsp: number; tfsa: number; pension: number; non_reg: number }
type YearRow = Parts & { annual_only?:boolean; year: number; kind: 'actual' | 'partial' | 'projected'; total: number
  /** The plan's fixed target for the year, the part of it due by now, and running totals. Missing for years the plan does not cover. */
  target?: Parts; target_total?: number; due?: Parts; due_total?: number; gap?: number; cum_total?: number; cum_target?: number
}
export type RoomData = {
  transfer_review:number; as_of:string; today?:string; configured:boolean; this_year:number; until:number; year:number; first_year:number; history_start:number|null
  tracked:boolean; tracked_tfsa:boolean; tracked_fhsa:boolean
  settings:Settings; summary:Summary
  months:(Parts & {month:string})[]
  schedules: Revision[]; scheduled_years: number[]
  progress: {date:string;scheduled:number[];recorded:number[]; target:number; actual:number; planned:number; posted:number}[]
  years: YearRow[]
  totals: Parts & { total: number; withdrawn: number; net: number; refund: number; due_total: number; gap: number }
  nonresident:boolean
}

const dollars = (cents: number | null | undefined) => (cents == null ? '' : String(cents / 100))
const pct = (rate: string | null | undefined) => (rate == null ? '' : String(+(Number(rate) * 100).toFixed(2)))
/** Whole dollars, for tables too narrow for cents. */
export const whole = money
const frac = (percent: string) => String(Number(percent) / 100)
const VIEWS = ['Year', 'Schedule', 'All years'] as const
const viewLabel = { Year:'Overview', Schedule:'Saved plan', 'All years':'Across years' }

export default function Room({readOnly}:{readOnly:boolean}) {
  const [setup,setSetup]=useState(false)
  const [d, setD] = useState<RoomData | null>(null)
  const [yearParam, updateYear] = useParam('year')
  const year = Number(yearParam) || null
  const setYear = (v: number | null) => updateYear(v ? String(v) : '')
  const [asOfParam, updateAsOf] = useParam('as_of')
  const [error, setError] = useState('')
  const [view,setView]=useView('room',VIEWS)
  const [tick, setTick] = useState(0)

  const latest = useRef(0)
  const load = () => {
    const request=++latest.current
    const query=new URLSearchParams({tracking:'true'})
    if(year) query.set('year',String(year))
    if(asOfParam) query.set('as_of',asOfParam)
    return api<RoomData>('/api/room?'+query).then(r=>{
      if(request===latest.current){ setD(r); setError('') }
    }).catch(e=>{if(request===latest.current) setError(e.message)})
  }
  useEffect(()=>{
    void load()
    return ()=>{latest.current++}
  },[year,asOfParam,tick])

  if (!d) return <section className="card muted">{error || 'Loading…'}{error && <button onClick={() => load()}>Retry</button>}</section>
  if (!d.configured) return <><Heading title="Contributions"/>
    {readOnly ? <section className="card muted">Opening room has not been entered.</section> : <section className="card span">
      <strong>Set your starting room</strong><small className="muted">Enter January opening amounts from your CRA records to start a plan.</small>
      <SettingsForm thisYear={d.this_year} onSaved={() => load()} /></section>}
  </>

  const earliest=d.history_start ?? Math.min(2009,d.first_year)
  const s = d.summary
  const p = s.penalty
  const row = d.years.find((y) => y.year === d.year)
  const adopted=d.scheduled_years.includes(d.year)
  const lastYear=Math.max(d.this_year,d.year,...d.scheduled_years)
  const ahead = d.year > d.this_year
  return (
    <>
      <Heading title="Contributions" subtitle={dateLabel(d.as_of)}>
        <div className="sub" role="tablist" aria-label="Room views">
          {VIEWS.map(v=><button key={v} role="tab" aria-selected={v===view} onClick={()=>{setSetup(false);setView(v)}}>{viewLabel[v]}</button>)}
        </div>
      </Heading>
      {error && <p role="alert">{error}</p>}
      {!readOnly && <div className="historyStart">
        <label>Show contributions from <select value={d.history_start??''} onChange={async e=>{
          const start=Number(e.target.value)||null
          try {
            await api('/api/room/history','PUT',{start})
            if(start && year && year<start) setYear(start)
            else await load()
          } catch(err){ setError((err as Error).message) }
        }}>
          <option value="">Automatic · {d.first_year}</option>
          {Array.from({length:d.this_year-2008},(_,i)=><option key={i}>{d.this_year-i}</option>)}
        </select></label>
        <small className="muted">Earlier activity still counts toward room. Set opening balances in Overview → Opening room.</small>
      </div>}
      {view!=='All years' && <div className="between">
        <div className="switch7">
          <button disabled={d.year<=earliest} onClick={()=>setYear(d.year-1)} aria-label="Previous year">‹</button>
          {d.years.filter(y=>(y.year===d.year||y.year>=(d.history_start ?? 2026)||d.scheduled_years.includes(y.year)) && y.year<=lastYear).map(y=><button key={y.year} aria-pressed={y.year===d.year} onClick={()=>setYear(y.year)}>{y.year}</button>)}
          <button disabled={d.year>=d.until} onClick={()=>setYear(d.year+1)} aria-label="Next year">›</button>
          {view==='Schedule' && earliest<d.this_year && <select className="mini" aria-label="Plan year" value="" onChange={e=>setYear(Number(e.target.value))}>
            <option value="" disabled>Earlier year…</option>
            {Array.from({length:d.this_year-earliest},(_,i)=>d.this_year-1-i).map(y=><option key={y}>{y}</option>)}
          </select>}
          {lastYear<d.until && <button className="add8" onClick={()=>{setYear(lastYear+1);setView('Schedule')}}>+ Add {lastYear+1}</button>}
        </div>
        <div className="between"><details><summary className="muted">Through {dateLabel(d.as_of,'short')} · {row?.annual_only?'Annual only':d.progress.filter(p=>p.date<=d.as_of && p.target>0).length+' scheduled pays'}</summary>
          <input aria-label="Actuals through" type="date" value={asOfParam||d.as_of} onChange={e=>updateAsOf(e.target.value)}/>
          {asOfParam && <button className="link" onClick={()=>updateAsOf('')}>Use today</button>}</details>
          {!readOnly && <button className="link" aria-expanded={setup} onClick={()=>setSetup(!setup)}>Opening room</button>}</div>
      </div>}
      {setup && !readOnly && <section className="card">
        <h2>Opening contribution room</h2>
        <SettingsForm thisYear={d.this_year} current={d.settings} onSaved={()=>{setSetup(false);void load()}}/>
      </section>}
      {view === 'Year' && !d.tracked && <section className="card muted small">RRSP room is tracked from {d.settings.base_year}, the starting year in Opening room. {d.tracked_tfsa || d.tracked_fhsa ? `For ${d.year} the ${[d.tracked_tfsa && 'TFSA', d.tracked_fhsa && 'FHSA'].filter(Boolean).join(' and ')} room is counted; the RRSP shows deposits only.` : `For ${d.year} this shows your deposits only. Name the year your TFSA room started and your FHSA opened in Opening room to count them from the beginning.`}</section>}

      {view === 'Year' && row && <>
        {d.transfer_review > 0 && <p className="span warn">{d.transfer_review} transfer or journal entries await classification in <a href="?tab=Invest&amp;invest=Transactions&amp;review=1">Investments → Transactions</a>. The totals exclude them until classified.</p>}
        {d.tracked_tfsa && !ahead && p.tfsa_tax_to_date > 0 && <section className="card alert" role="alert"><strong>Estimated TFSA excess tax through {d.year===d.this_year ? d.as_of : d.year}</strong><b>{exact(p.tfsa_tax_to_date)}</b><small>1% of each month’s highest excess, including a month when the excess was withdrawn.</small></section>}
        {d.tracked && !ahead && p.total_monthly > 0 && (
          <section className="card alert" role="alert">
            <strong>Over-contributed: about {money(p.total_monthly)} a month in penalty tax</strong>
            {p.tfsa_excess > 0 && <span className="small">TFSA is {money(p.tfsa_excess)} over. Withdrawing the excess stops the penalty.</span>}
            {p.fhsa_excess > 0 && <span className="small">FHSA is {money(p.fhsa_excess)} over this year's room.</span>}
            {p.rrsp_monthly > 0 && <span className="small">RRSP is {money(p.rrsp_excess)} over.</span>}
          </section>
        )}

        {d.nonresident && row.tfsa > 0 && <p className="span warn">TFSA deposits were recorded in a nonresident year. Check these receipts against your CRA assessment.</p>}
        {!ahead && <RoomRings d={d} />}
        {ahead && <p className="muted small">{d.year} has not started: confirm opening room before making deposits.</p>}
        {adopted && row.target_total!=null && (row.annual_only?
          <article className="lifetime"><div><div className="eyeline">Annual target · {d.year}</div><strong>{money(row.target_total)}</strong></div>
            {!ahead && <div>{money(row.total)} recorded · {money(Math.abs(row.target_total-row.total))} {row.total>row.target_total?'above target':'remaining'}</div>}
          </article>:<PaydayProgress key={d.year} d={d} row={row}/>)}
        <section className="card">
          <h3>Contributions by account</h3>
          <div className="tablewrap"><table className="table room-table mobile-summary">
            <thead><tr><th>Account</th><th className={ahead ? 'forecast' : 'recorded'}>{ahead ? 'Forecast' : 'Recorded'}</th><th className="planned">Plan for year</th>{!ahead && (!row.annual_only||row.due!=null) && <><th className="planned">Plan to date</th><th>Gap to date</th></>}</tr></thead>
            <tbody>{[...PART_NAMES, ['total', 'Total', ''] as const].map(([key, name, color]) => {
              const amount = key === 'total' ? row.total : row[key]
              const target = !adopted ? null : key === 'total' ? row.target_total : row.target?.[key]
              const due = !adopted ? null : key === 'total' ? row.due_total : row.due?.[key]
              return <tr key={key}><th scope="row">{color && <i className="dot" style={k(color)} />}{name}</th>
                <AmountCell label={ahead ? 'Forecast' : 'Recorded'} value={ahead ? target : amount} tone={ahead ? 'forecast' : 'recorded'} /><AmountCell label="Annual target" value={target} tone="planned" />
                {!ahead && (!row.annual_only||row.due!=null) && <><AmountCell label="Due to date" value={due} tone="planned" /><Gap cents={due == null ? null : amount - due} /></>}</tr>
            })}</tbody>
          </table></div>
          {(!adopted || row.target == null) && <small className="muted">No saved plan for this year. Recorded deposits still count toward your total.</small>}

        </section>
      </>}

      {view === 'Schedule' && <SavedPlan key={d.year+'-'+d.schedules[0]?.id} d={d} readOnly={readOnly} refresh={()=>setTick(t=>t+1)} />}
      {view === 'All years' && <AllYears d={d} open={(y) => { setYear(y); setView('Year') }} />}

    </>
  )
}

function PaydayProgress({ d, row }: { d: RoomData; row: YearRow }) {
  const [selected,select]=useState(()=>new URLSearchParams(location.search).get('payday')??'')
  const events=d.progress
  const last=events.filter(e=>e.date<=d.as_of)
  const current=events.find(e=>e.date===selected)??last[last.length-1]??events[0]
  const max=Math.max(1,...events.flatMap(e=>[e.actual,e.target]))*1.1
  const columns=PART_NAMES.map(([,name,color],i)=>({name,color,i})).filter(({i})=>i<3||events.some(e=>e.scheduled[i]||e.recorded[i]))
  return <>
    <article>
      <div className="between"><h3>Dollars · {row.gap && Math.abs(row.gap)<100?exact(row.gap):money(row.gap??0)} vs plan</h3><small>{money(row.total)} recorded of {money(row.due_total??0)} due</small></div>
      <div className="monthCells">{d.months.slice(0,12).filter(m=>m.month<=d.as_of.slice(0,7)).map(m=>{
        const entries=last.filter(e=>e.date.startsWith(m.month))
        const amount=entries.reduce((sum,e)=>sum+e.actual,0)
        const gap=amount-entries.reduce((sum,e)=>sum+e.target,0)
        return <div key={m.month} className={gap<0?'behind':gap>0?'ahead':''}>{monthName(m.month).slice(0,3)}<b>{money(amount)}</b>{money(gap)}</div>
      })}</div>
      <p className="muted">Recorded amounts and gaps by posting month. Peach is below plan, green is above.</p>
    </article>
    <article>
      <div className="book"><div style={{minWidth:0}}>
        <div className="between"><h3>Where each pay goes</h3><div className="key6">{columns.map(c=><span key={c.name}><i className="dot" style={k(c.color)}/>{c.name}</span>)}</div></div>
        <p className="muted">Solid bars show posted deposits. Stripes show upcoming transfers. The dark mark is the target.</p>
        <div className="tablewrap"><div className="plot6" style={{gridTemplateColumns:'repeat('+Math.max(1,events.length)+',minmax(12px,1fr))'}}>
          {events.map((e,index)=>{
            const future=e.date>d.as_of
            return <button key={e.date} className={e===current?'sel':''} onClick={()=>select(e.date)} aria-label={e.date+' '+money(future?e.target:e.actual)}>
              {columns.map(({name,i,color})=><i key={name} style={{height:(future?e.scheduled:e.recorded)[i]/max*100+'%',backgroundColor:color,backgroundImage:future?'repeating-linear-gradient(135deg,transparent 0 3px,#ffffff99 3px 6px)':undefined}}/>)}
              {e.target>0 && <em style={{bottom:e.target/max*100+'%'}}/>}
              {(index===0||events[index-1].date.slice(0,7)!==e.date.slice(0,7)) && <span>{monthName(e.date.slice(0,7)).slice(0,1)}</span>}
            </button>})}
        </div></div>
      </div>
      {current && <div className="ticket"><div className="between"><b>{dateLabel(current.date,'short')}</b><span className="stamp">{current.date>d.as_of?'Planned':'Recorded'}</span></div>
        <strong className="cash">{money(current.date>d.as_of?current.target:current.actual)}</strong>
        {columns.map(({name,color,i})=><div className="between rule" key={name}><span><i className="dot" style={k(color)}/>{name}</span><b>{money((current.date>d.as_of?current.scheduled:current.recorded)[i])}</b></div>)}
        <p>Target · {money(current.target)}</p>
      </div>}</div>
    <details><summary>Scheduled and posted amounts · {d.year}</summary>
      <div className="tablewrap"><table className="table room-table"><thead><tr><th>Date</th><th>Scheduled</th><th>Posted</th><th>Running gap</th></tr></thead>
        <tbody>{d.progress.map(r => <tr key={r.date}><th>{r.date}</th><td>{exact(r.target)}</td><td>{r.date <= d.as_of ? exact(r.actual) : '—'}</td><td>{r.date <= d.as_of ? exact(r.posted-r.planned) : '—'}</td></tr>)}</tbody>
      </table></div>
    </details>
  </article></>
}

const monthName = (month: string) => new Date(`${month}-01T12:00:00`).toLocaleString('en-CA', { month: 'short', year: 'numeric' })
const PART_NAMES = [['fhsa', 'FHSA', KIND_COLOR.FHSA], ['rrsp', 'RRSP', KIND_COLOR.RRSP], ['tfsa', 'TFSA', KIND_COLOR.TFSA], ['pension', 'Pension', KIND_COLOR.DCPP], ['non_reg', 'Non-registered', KIND_COLOR.NON_REG]] as const

function AllYears({ d, open }: { d: RoomData; open: (year: number) => void }) {
  const [focus,setFocus]=useState('')
  const t = d.totals
  const history=d.years.filter(y=>y.year<=d.this_year || d.scheduled_years.includes(y.year))
  const columns = PART_NAMES.filter(([key]) => key === 'tfsa' || key === 'fhsa' || key === 'rrsp' || history.some(y => y[key] !== 0))
  const max = Math.max(1, ...history.map(y => Math.max(y.total, y.target_total ?? 0)))
  return <>
    <article className="lifetime"><div><h2 className="eyeline">Total actual contributions</h2><strong>{money(t.total)}</strong></div><span className="period">{d.first_year} through {d.as_of}</span></article>
    <article>
      <div className="between"><div><h3>Plan vs actual</h3><p className="muted">One annual target, with deposits grouped by account.</p></div>
      <div className="pills">{columns.map(([key,name,color])=><button key={key} aria-pressed={focus===key} onClick={()=>setFocus(key)}><i className="dot" style={k(color)}/>{name}</button>)}
        <button aria-pressed={!focus} onClick={()=>setFocus('')}>All accounts</button></div></div>
      <div className="tablewrap"><div className="stacks9" style={{minWidth:history.length*166}}>
        {history.map(y=>{
          const height=(n:number)=>n*100/max+'%'
          return <button key={y.year} className="pair9" onClick={()=>open(y.year)}>
            <span className="column9"><b style={{bottom:height(y.target_total??0)}}>{y.target_total==null?'—':money(y.target_total)}</b>
              <i className="fill9 plan10" style={{height:height(y.target_total??0)}}/><span className="barlabel9">Plan</span></span>
            <span className="column9"><b style={{bottom:height(y.total)}}>{y.kind==='projected'?'—':money(y.total)}</b>
              <span className="fill9" style={{height:height(y.total)}}>{columns.map(([key,name,color])=><i key={key} title={name+' · '+exact(y[key])} style={{flex:y[key],background:color,opacity:!focus||focus===key?1:.2}}/>)}</span>
              <span className="barlabel9">Actual</span></span>
            <span className="year9">{y.year}</span>
          </button>})}
      </div></div>
      <small>Select an account to highlight deposits or a year to open its overview.</small>
    </article>
    <section className="card detail9"><h3>Contributions by year</h3>
      <div className="tablewrap"><table className="table room-table mobile-summary">
        <thead><tr><th>Year</th><th>Plan</th>{columns.map(([key,name]) => <th key={key}>{name}</th>)}<th>Total actual</th></tr></thead>
        <tbody>{history.map(y => <tr key={y.year}><th scope="row"><button className="link" onClick={() => open(y.year)}>{y.year}</button></th>
          <AmountCell label="Plan" value={y.target_total} tone="planned" />
          {columns.map(([key,name]) => <AmountCell key={key} label={name} value={y.kind === 'projected' ? null : y[key]} tone="" />)}
          <AmountCell label="Total actual" value={y.kind === 'projected' ? null : y.total} tone="recorded" />
        </tr>)}</tbody>
        <tfoot><tr><th>To date</th><td>—</td>{columns.map(([key,name]) => <AmountCell key={key} label={name} value={t[key]} tone="" />)}<AmountCell label="Total actual" value={t.total} tone="recorded" /></tr></tfoot>
      </table></div>
    </section>
  </>
}

function AmountCell({ value, tone, label }: { label: string; value?: number | null; tone: string }) {
  return <td data-label={label} className={value == null ? 'muted' : tone}>{value == null ? '—' : exact(value)}</td>
}

function Gap({ cents }: { cents?: number | null }) {
  return <td data-label="Gap to date">{cents == null ? '—' : <span className={`gap-pill ${cents < 0 ? 'behind' : 'on-plan'}`}>{cents === 0 ? 'On target' : `${exact(Math.abs(cents))} ${cents < 0 ? 'behind' : 'ahead'}`}</span>}</td>
}

export function RoomRings({ d }: { d: RoomData }) {
  const s = d.summary
  const row=d.years.find(y=>y.year===d.year)
  const pending=(key:'tfsa'|'fhsa'|'rrsp')=>row?.target && (d.scheduled_years.includes(d.year))?Math.max(0,row.target[key]-row[key]):undefined
  if (!d.tracked && !d.tracked_tfsa && !d.tracked_fhsa) return null
  return (
    <div className="roomgrid span">
      {d.tracked_tfsa && <RoomCard title="TFSA" color={KIND_COLOR.TFSA} line={s.tfsa} pending={pending('tfsa')} />}
      {d.tracked_fhsa && <RoomCard title="FHSA · This year" color={KIND_COLOR.FHSA} line={s.fhsa_yearly} pending={pending('fhsa')} />}
      {d.tracked_fhsa && !s.assumptions.fhsa_open && <p className="card muted">FHSA participation is closed for {d.year}.</p>}
      {d.tracked_fhsa && s.assumptions.fhsa_open && <RoomCard title="FHSA · Lifetime" color={KIND_COLOR.FHSA} line={s.fhsa_lifetime} pending={pending('fhsa')} />}
      {d.tracked && <RoomCard title="RRSP" color={KIND_COLOR.RRSP} line={s.rrsp} pending={pending('rrsp')} />}
    </div>
  )
}

function RoomCard({ title, line, color, pending }: { pending?:number; title: string; line: Line; color: string }) {
  const over = line.used > line.room
  return (
    <section className="card">
      <span className="label">{title}</span>
      <Ring used={line.used} room={line.room} color={color} />
      <strong className={over ? 'down' : ''}>{over ? `${whole(line.used - line.room)} over` : `${money(line.remaining)} left`}</strong>
      <span className="muted small">{money(line.used)} used of {money(line.room)}</span>
      {pending!=null && <small className="roomNotice">{money(line.remaining-pending)} left after plan</small>}
      {!over && line.room > 0 && line.remaining <= line.room / 10 && <b className="warn small">{line.remaining === 0 ? 'At limit' : '10% or less left'}</b>}
    </section>
  )
}

export function Field({ label, value, onChange, placeholder, required }: { label: string; value: string; onChange: (v: string) => void; placeholder?: string; required?: boolean }) {
  return (
    <label className="field small">{label}
      <input inputMode="decimal" value={value} placeholder={placeholder} required={required} onChange={(e) => onChange(e.target.value)} />
    </label>
  )
}

function useForm<T extends Record<string, string>>(initial: T, send: (f: T) => Promise<unknown>, onSaved: () => void) {
  const [f, setF] = useState(initial)
  const [note, setNote] = useState('')
  const bind = (k: keyof T) => ({ value: f[k], onChange: (v: string) => setF({ ...f, [k]: v }) })
  const submit = (e: FormEvent) => {
    e.preventDefault()
    send(f).then(() => { setNote('Saved.'); onSaved() }).catch((err) => setNote(err.message))
  }
  return { bind, submit, note }
}

export function SettingsForm({ thisYear, current, onSaved }: { thisYear: number; current?: Settings; onSaved: () => void }) {
  const { bind, submit, note } = useForm(
    {
      base_year: String(current?.base_year ?? thisYear), tfsa: dollars(current?.tfsa_cents), fhsa_yearly: dollars(current?.fhsa_yearly_cents), fhsa_lifetime: dollars(current?.fhsa_lifetime_cents ?? 4000000),
      tfsa_since: String(current?.tfsa_since ?? ''), fhsa_last_year: String(current?.fhsa_last_year ?? ''), fhsa_since: String(current?.fhsa_since ?? ''), tfsa_before: dollars(current?.tfsa_before_cents ?? 0), fhsa_before: dollars(current?.fhsa_before_cents ?? 0),
      rrsp: dollars(current?.rrsp_cents), gross_income: dollars(current?.gross_income_cents), rate: pct(current?.marginal_tax_rate), employer_dcpp: dollars(current?.employer_dcpp_cents ?? 0), province: current?.province ?? '',
    },
    // A room edit must preserve all unrelated settings on the server.
    (f) => api('/api/room/settings', 'PUT', {
      base_year: Number(f.base_year), tfsa: f.tfsa || '0', fhsa_yearly: f.fhsa_yearly || '0', fhsa_lifetime: f.fhsa_lifetime || '0', rrsp: f.rrsp || '0', gross_income: f.gross_income || '0', marginal_tax_rate: frac(f.rate || '0'), employer_dcpp: f.employer_dcpp || '0', province: f.province,
      tfsa_since: f.tfsa_since ? Number(f.tfsa_since) : null, fhsa_last_year: f.fhsa_last_year ? Number(f.fhsa_last_year) : null, fhsa_since: f.fhsa_since ? Number(f.fhsa_since) : null, tfsa_before: f.tfsa_before || '0', fhsa_before: f.fhsa_before || '0',
      ...(current && { pay_periods: current.pay_periods, plan_per_pay: dollars(current.plan_per_pay_cents), fill_order: current.fill_order, annual_bonus: dollars(current.annual_bonus_cents), refund_to_tfsa: current.refund_to_tfsa, employer_rrsp_pct: current.employer_rrsp_pct, rrsp_reserve: current.rrsp_reserve, bonus_at_source: current.bonus_at_source, bonus_to: current.bonus_to }),
    }),
    onSaved,
  )
  const [tfsaCounted, fhsaCounted] = [bind('tfsa_since').value !== '', bind('fhsa_since').value !== '']
  return (
    <form className="stack" onSubmit={submit}>
      <div className="row"><Field label="TFSA room started in (year)" placeholder="Blank: type the room" {...bind('tfsa_since')} /><Field label="FHSA opened in (year)" placeholder="Blank: type the room" {...bind('fhsa_since')} /></div>
      <span className="muted small">TFSA room starts the year you turned 18 or became a resident, 2009 at the earliest. With a year, room is counted from every deposit on record, so earlier years are part of the math.</span>
      <div className="row">
        {tfsaCounted ? <Field label="TFSA deposits before your records begin, less withdrawals" {...bind('tfsa_before')} /> : <Field label="TFSA room on Jan 1 of the starting year" {...bind('tfsa')} />}
        {fhsaCounted && <Field label="FHSA deposits before your records begin" {...bind('fhsa_before')} />}
      </div>
      <Field label="Last FHSA participation year, if known" placeholder="Earlier closure or age 71" {...bind('fhsa_last_year')} />
      {!fhsaCounted && <div className="row"><Field label="FHSA room in the starting year" {...bind('fhsa_yearly')} /><Field label="FHSA lifetime room left" {...bind('fhsa_lifetime')} /></div>}
      <div className="row"><Field label="Starting year, for RRSP room" required {...bind('base_year')} /><Field label="RRSP room on Jan 1 of that year" {...bind('rrsp')} /></div>
      <button className="btn sm">Save</button>
      {note && <p className="small" role="status">{note}</p>}
    </form>
  )
}
