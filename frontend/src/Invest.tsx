import Heading,{dateLabel} from './Heading'
import { ChangeEvent, FormEvent, useEffect, useRef, useState } from 'react'
import Exposure from './Exposure'
import { useView, useParam } from './navigation'
import { Dividends, Performance, useInsights } from './Insights'
import { ACCOUNT_KINDS, Account, Holdings, Questrade, Txn, api, compact, exact, money, monthName, percent, signed, today } from './api'
import { AreaChart, Chip, DonutCard, GREY, KIND_COLOR, Legend, Spark, Split, Why, hue, hueOf, k, paint } from './viz'

const TXN_COLOR: Record<string, string> = { BUY: hue(0), WITHDRAWAL: hue(1), DEPOSIT: hue(2), DIVIDEND: hue(5), SELL: hue(6), FEE: hue(7) }

// What you own and how it is doing first; the records last.
const VIEWS = ['Performance', 'Holdings', 'Exposure', 'Transactions', 'Accounts'] as const

export default function Invest({ readOnly }: { readOnly: boolean }) {
  const [view, setView] = useView('invest', VIEWS)
  return (
    <>
      <Heading title="Investments" subtitle={(readOnly?'Questrade demo':'Questrade')+' · '+dateLabel(today())}>
      <div className="sub" role="tablist" aria-label="Investment views">
        {VIEWS.map((v) => <button key={v} role="tab" aria-selected={v === view} className={v === view ? 'on' : ''} onClick={() => setView(v)}>{v==='Accounts'?'Questrade sync':v}</button>)}
      </div>
      </Heading>
      <div className="portfolio">
      {view === 'Accounts' ? <AccountsView readOnly={readOnly} /> : view === 'Holdings' ? <HoldingsView readOnly={readOnly} /> : view === 'Transactions' ? <TransactionsView readOnly={readOnly} /> : view === 'Exposure' ? <Exposure /> : <InsightsView />}</div>
    </>
  )
}

type ManagedAccount = Account & {brokerage:boolean; entries:number; hidden:boolean}

function AccountsView({ readOnly }: { readOnly: boolean }) {
  const [all, setAccounts] = useState<ManagedAccount[]>([])
  const [error, setError] = useState('')
  const [edit,setEdit]=useState<number|null>(null)
  const [busy,setBusy]=useState(false)
  const accounts=all.filter(a=>!a.hidden)
  const hidden=all.filter(a=>a.hidden)
  const load = () => api<ManagedAccount[]>('/api/accounts/manage').then(a => { setAccounts(a); setError('') }).catch(e => setError(e.message))
  async function change(path:string, data:object) {
    setBusy(true)
    try {
      await api('/api/accounts'+path,path?'PUT':'POST',data)
      setEdit(null)
      await load()
    } catch(err) { setError((err as Error).message) }
    finally { setBusy(false) }
  }
  function editor(a?:ManagedAccount) {
    return <form className="accountEditor" onSubmit={e=>{
      e.preventDefault()
      const data=new FormData(e.currentTarget)
      const name=String(data.get('name')).trim()
      void change(a?'/'+a.id+'/profile':'',a?{name}:{name,kind:data.get('kind')})
    }}>
      <input aria-label="Display name" name="name" defaultValue={a?.name} placeholder="Account name" required maxLength={60}/>
      {!a && <select aria-label="Manual account type" name="kind">{Object.entries(ACCOUNT_KINDS).map(([k,v])=><option value={k} key={k}>{v}</option>)}</select>}
      <button disabled={busy}>{a?'Save name':'Create account'}</button>
      <button className="link" type="button" onClick={()=>setEdit(null)}>Cancel</button>
    </form>
  }
  useEffect(() => { void load() }, [])
  return <>
    {readOnly ? <article className="portTotal"><h3>Questrade sync</h3><p>Demo · Sample accounts only. No live brokerage connection.</p></article> : <QuestradeCard onChange={load}/>}
    <div className="pipeline">{['Accounts & positions','Transactions','Contribution deposits'].map((name,i)=><div key={name}>0{i+1}<b>{name}</b></div>)}</div>
    <article className="between"><div><h3>From deposits to Contributions</h3><p className="muted">Check transfer classifications and open the contribution year from each deposit.</p></div><a href="?tab=Invest&amp;invest=Transactions" className="outline">View transactions →</a></article>
    <section className="card">
      <div className="between"><h2>Investment accounts</h2>
        {!readOnly && <button className="outline" onClick={()=>setEdit(0)}>+ Add manual account</button>}</div>
      {!readOnly && <small className="muted">Questrade matches accounts by number during sync or file import. Changing a name keeps that link. Manual accounts have no live connection.</small>}
      {error && <p role="alert">{error} <button onClick={load}>Retry</button></p>}
      {edit===0 && editor()}
      {!accounts.length && <small>No active accounts.</small>}
      {accounts.map(a => <div className="accountRow" key={a.id}>
        <div><strong>{a.name}</strong><small className="muted">{readOnly?'Demo':a.brokerage?'Questrade · number linked':'Manual'} · {a.entries} {a.entries===1?'transaction':'transactions'}</small></div>
        <select aria-label={a.name + ' account type'} disabled={readOnly||busy} value={a.kind} onChange={e=>change('/'+a.id+'/kind',{kind:e.target.value})}>
          {Object.entries(ACCOUNT_KINDS).map(([k,v])=><option value={k} key={k}>{v}</option>)}</select>
        {!readOnly && <div className="accountActions">
          <button className="link" onClick={()=>setEdit(a.id)}>Rename</button>
          {!a.entries && <button disabled={busy} className="link" onClick={()=>change('/'+a.id+'/profile',{hidden:true})}>Hide empty account</button>}
        </div>}
        {edit===a.id && editor(a)}
      </div>)}
      {!!hidden.length && !readOnly && <details><summary>Hidden accounts ({hidden.length})</summary>
        <small>New transactions automatically bring an account back. Hiding keeps the connection intact.</small>
        {hidden.map(a=><div className="between" key={a.id}>{a.name}<button disabled={busy} className="link" onClick={()=>change('/'+a.id+'/profile',{hidden:false})}>Restore</button></div>)}
      </details>}
    </section>
    {!readOnly && <ImportFile accounts={accounts} onChange={load} />}
  </>
}

function InsightsView() {
  const [account, setAccount] = useState('')
  const [period, setPeriod] = useState('1Y')
  // Match the date limit enforced by the insights API, even outside Toronto.
  const marketDate = new Date().toLocaleDateString('en-CA', { timeZone: 'America/Toronto' })
  const [start,setStart]=useState(marketDate.slice(0,4)+'-01-01')
  const [end,setEnd]=useState(marketDate)
  const custom=period==='Custom'
  const invalid=custom && (!start || !end || start>end || end>marketDate || start<'1900-01-01')
  const [accounts,setAccounts] = useState<Account[]>([])
  useEffect(()=>{ api<Account[]>('/api/accounts').then(setAccounts).catch(()=>setAccounts([])) },[])
  const params = new URLSearchParams(custom?{period,start,end}:{period})
  if (account) params.set('account',account)
  const query = '?'+params
  return <>
    <div className="investmentFilters">
      <label>Account
        <select aria-label="Performance account" value={account} onChange={e=>setAccount(e.target.value)}>
          <option value="">All accounts</option>
          {accounts.map(a=><option key={a.id} value={a.id}>{a.name}</option>)}
        </select>
      </label>
      <label>Period
        <select aria-label="Performance period" value={period} onChange={e=>setPeriod(e.target.value)}>
          {['1D','1W','1M','3M','6M','YTD','1Y','All','Custom'].map(p=>
            <option key={p} value={p}>{p==='Custom'?'Custom date':p}</option>)}
        </select>
      </label>
    </div>
    {custom && <div className="rangeFields">
      <label>From<input type="date" min="1900-01-01" max={marketDate} value={start} onChange={e=>setStart(e.target.value)}/></label>
      <label>Through<input type="date" min={start} max={marketDate} value={end} onChange={e=>setEnd(e.target.value)}/></label>
      <small>Includes both dates. The previous close is the starting value.</small></div>}
    {invalid?<p role="alert">Choose dates in order, ending no later than today.</p>:<PerformanceData key={query} query={query} period={period} />}
  </>
}

function PerformanceData({query,period}:{query:string;period:string}) {
  const { d, error } = useInsights(query)
  if (!d) return <section className="card muted">{error || 'Loading…'}</section>
  return <Performance d={d} period={period} />
}

const HOLDINGS = ['Positions', 'Gain history', 'Income', 'By account'] as const
function HoldingsView({ readOnly }: { readOnly: boolean }) {
  const [holdings, setHoldings] = useState<Holdings | null>(null)
  const [error, setError] = useState('')
  const [mode, setMode] = useView('holdings', HOLDINGS)
  const insights = useInsights()

  const load = () => api<Holdings>('/api/holdings').then(setHoldings).catch((e) => setError(e.message))
  useEffect(() => {
    load()
  }, [])

  if (!holdings) return <section className="card muted">{error || 'Loading…'}</section>
  const empty = holdings.accounts.length === 0
  const controls = <div className="pills" aria-label="Holdings views">{HOLDINGS.map(label =>
    <button key={label} className={mode === label ? 'on' : ''} aria-pressed={mode === label} onClick={() => setMode(label)}>{label}</button>)}</div>
  const quote = (p: Holdings['accounts'][number]['positions'][number]) => p.native_price == null ? 'No quote' : p.currency + ' ' + Number(p.native_price).toLocaleString('en-CA',{minimumFractionDigits:2,maximumFractionDigits:4})
  const {total_cents:value,book_cents:book,gain_cents:gain}=holdings
  const positions=new Map<string,Holdings['accounts'][number]['positions'][number]>()
  for(const account of holdings.accounts) for(const p of account.positions){
    const key=p.symbol+'-'+p.currency
    const row=positions.get(key)
    if(!row) positions.set(key,{...p})
    else {
      row.units=String(Number(row.units)+Number(p.units))
      row.market_cents+=p.market_cents
      row.book_cents+=p.book_cents
      row.gain_cents+=p.gain_cents
    }
  }
  if (mode === 'Positions') return <>
    <article><div className="between"><h3>Holdings</h3><a href="?tab=Invest&amp;invest=Exposure" className="outline">View exposure →</a></div>
    <div className="portStrip"><div className="rule">Market value<b>{money(value)}</b></div><div className="rule">Book cost<b>{money(book)}</b></div><div className="rule">Unrealized gain<b>{signed(gain)}</b></div></div>
    {controls}
    <p className="muted">Quotes in trading currency · values and unrealized gains in CAD</p>
    {holdings.accounts.some(a=>a.positions.some(p=>p.currency==='USD')) && <small className={holdings.fx_as_of?'muted':'warn'}>{holdings.fx_as_of?'USD/CAD rate · '+holdings.fx_as_of:'USD values are estimated at par until a rate is available.'}</small>}
    <div className="performance-table"><table>
    <thead><tr><th>Symbol</th><th>Units</th><th scope="col">Quote</th><th>Book cost</th><th>Value</th><th>Gain</th><th>Weight</th></tr></thead>
    <tbody>{Array.from(positions.values()).sort((a,b)=>b.market_cents-a.market_cents).map(p=>
      <tr key={p.symbol+'-'+p.currency}><th>{p.symbol}</th><td data-label="Units">{Number(p.units).toLocaleString('en-CA',{maximumFractionDigits:10})}</td><td data-label="Quote">{quote(p)}</td><td data-label="Book cost">{money(p.book_cents)}</td><td data-label="Value">{money(p.market_cents)}</td><td data-label="Gain">{signed(p.gain_cents)}</td><td data-label="Weight">{value?<><div className="weight"><i style={{width:100*p.market_cents/value+'%'}}/></div>{(100*p.market_cents/value).toFixed(1)}%</>:'—'}</td></tr>)}</tbody>
    </table></div>{!positions.size && <p>No positions yet.</p>}</article></>
  if (mode === 'Income' || mode === 'Gain history') {
    const data = insights.d
    return <>{controls}{!data ? <p>{insights.error || 'Loading…'}</p> : mode === 'Income' ? <Dividends d={data} /> :
      <section className="card span"><h2>Gain history</h2><p className="muted small">Market value less cumulative net deposits, including cash and distributions.</p>
      {data.points.length ? <AreaChart dates={data.points.map(p=>p.date)} lines={[{label:'Investment gain',values:data.points.map(p=>p.value-p.deposited),color:hue(2)}]} /> : <p>No history yet.</p>}
      </section>}</>
  }

  // An account wears its type's colour everywhere on the screen; a second account of the same type gets its own.
  const tint = (i: number) => { const a = holdings.accounts[i]; return holdings.accounts.findIndex((x) => x.kind === a.kind) === i ? KIND_COLOR[a.kind] ?? hue(i + 5) : hue(i + 5) }
  return (
    <>
      {controls}
      {holdings.accounts.some(a=>a.kind==='REVIEW') && <p className="card warn">An account needs a type in <a href="?tab=Invest&amp;invest=Accounts">Investments → Questrade sync</a> to classify deposits correctly.</p>}
      {empty && <section className="card muted">No accounts yet. Connect Questrade or import an activity file under Investments → Questrade sync, or add a transaction by hand under Transactions.</section>}

      {holdings.accounts.map((a, i) => {
        const points = insights.d?.accounts.find(row => row.id === a.id)?.points ?? []
        const book = a.invested_cents - a.gain_cents
        return (
        <section className="card" key={a.id}>
          <div className="kv"><strong><i className="dot" style={k(tint(i))} />{a.name}{a.name !== (ACCOUNT_KINDS[a.kind] ?? a.kind) && <> <span className="badge" style={k(KIND_COLOR[a.kind] ?? GREY)}>{ACCOUNT_KINDS[a.kind] ?? a.kind}</span></>}</strong><strong>{money(a.total_cents)}</strong></div>
          <div className="kv small"><span className="muted">{holdings.total_cents > 0 && `${((a.total_cents / holdings.total_cents) * 100).toFixed(0)}% of your portfolio · `}cash {money(a.cash_cents)}</span>{a.invested_cents > 0 && <span className={a.gain_cents < 0 ? 'down' : 'up'}>{a.gain_cents < 0 ? '▼' : '▲'} {signed(a.gain_cents)}{book > 0 && ` · ${percent(a.gain_cents / book)}`}</span>}</div>
          {points.length > 1 && <Spark values={points.map((p) => p.value)} base={points.map((p) => p.deposited)} color={tint(i)} label={`${a.name} over the last 12 months: value, and dashed, what you had put in`} />}
          {points.length > 1 && i === 0 && <span className="muted small">Last 12 months · dashed: what you had put in</span>}
          {a.positions.map((p) => (
            <div className="item" key={p.symbol}>
              <span className="avatar" style={k(hueOf(p.symbol))} aria-hidden="true">{p.symbol.replace(/\..*/, '').slice(0, 4)}</span>
              <span className="grow"><b>{p.symbol}</b><span className="muted small">{Number(p.units)} units · {quote(p)}{p.name && p.name !== p.symbol && ` · ${p.name}`}</span></span>
              <span className="grow" style={{ flex: 'none', alignItems: 'flex-end' }}>
                <span><b>{money(p.market_cents)}</b><small className="muted">{p.quote_date ?? 'Estimated from purchase history'}</small></span>
                {p.is_cash_equiv ? <span className="muted small">counted as cash</span> : <span className={`small ${p.gain_cents < 0 ? 'down' : 'up'}`}>{p.gain_cents < 0 ? '▼' : '▲'} {signed(p.gain_cents)}{p.book_cents > 0 && ` · ${percent(p.gain_cents / p.book_cents)}`}</span>}
              </span>
            </div>
          ))}
        </section>
        )
      })}

    </>
  )
}

function TransactionsView({ readOnly }: { readOnly: boolean }) {
  const [holdings, setHoldings] = useState<Holdings | null>(null)
  const [txns, setTxns] = useState<Txn[]>([])
  const [shown, setShown] = useState(50)
  const [error, setError] = useState('')

  const [filter, setFilter] = useState({symbol:'',start:'',end:''})
  const [kind,setKind]=useState('All activity')
  const [account,setAccount]=useState('')
  const [review, setReview] = useParam('review')
  const [more, setMore] = useState(false)
  const [busy, setBusy] = useState(false)
  const sequence = useRef(0)
  const load = async (older = false) => {
    const version = ++sequence.current
    setBusy(true)
    const q = new URLSearchParams({review: String(review === '1')})
    for (const [key, value] of Object.entries(filter)) if (value) q.set(key, value)
    if (older && txns.length) {
      const last = txns[txns.length-1]
      q.set('before',last.date); q.set('id',String(last.id))
    }
    try {
      const [h, rows] = await Promise.all([api<Holdings>('/api/holdings'), api<Txn[]>('/api/transactions?'+q)])
      if (version !== sequence.current) return
      setHoldings(h); setTxns(prev => older ? [...prev,...rows] : rows)
      setMore(rows.length === 500); setShown(older ? shown + 100 : 50); setError('')
    } catch (e) { if (version === sequence.current) setError((e as Error).message) }
    finally { if (version === sequence.current) setBusy(false) }
  }
  useEffect(() => { void load(); return () => { sequence.current++ } }, [review, filter])

  if (!holdings) return <section className="card muted">{error || 'Loading…'}{error && <button onClick={() => load()}>Retry</button>}</section>
  const kinds:Record<string,string[]>={'All activity':[],Deposits:['DEPOSIT'],Withdrawals:['WITHDRAWAL'],Trades:['BUY','SELL'],Income:['DIVIDEND','INTEREST']}
  const rows=txns.filter(t=>(!account||t.account===account)&&(!kinds[kind].length||kinds[kind].includes(t.kind)))
  const visible=rows.slice(0,shown)
  const months=[...new Set(visible.map(t=>t.date.slice(0,7)))]
  return (
    <>
      <div className="investmentFilters">
        <label>Account
          <select aria-label="Transaction account" value={account} onChange={e=>setAccount(e.target.value)}>
            <option value="">All accounts</option>
            {holdings.accounts.map(a=><option key={a.id} value={a.name}>{a.name}</option>)}
          </select>
        </label>
      </div>
      <article>
      <h3>Account activity</h3>
      <form className="activitySearch" key={JSON.stringify(filter)} onSubmit={e => {
        e.preventDefault()
        const fields = new FormData(e.currentTarget)
        const start = String(fields.get('start')), end = String(fields.get('end'))
        if (start && end && start > end) { setError('Start date must be on or before the end date.'); return }
        setTxns([]); setMore(false)
        setFilter({symbol:String(fields.get('symbol')).trim(),start,end})
      }}>
        <div className="calendar-fields">
          <label className="field">Symbol<input name="symbol" defaultValue={filter.symbol} placeholder="All symbols" maxLength={40} /></label>
          <label className="field">From<input type="date" name="start" defaultValue={filter.start} /></label>
          <label className="field">Through<input type="date" name="end" defaultValue={filter.end} /></label>
        </div>
        <div className="row"><button className="btn sm" disabled={busy}>Search transactions</button><button type="reset" className="btn sm ghost" onClick={()=>setFilter({symbol:'',start:'',end:''})}>Clear filters</button></div>
      </form>
      {(review === '1' || txns.some(t => t.room_treatment === 'review')) && (
        <label className="card small"><span><input className="tick" type="checkbox" checked={review === '1'} onChange={e => setReview(e.target.checked ? '1' : '')} /> Only entries awaiting classification</span></label>
      )}
      <div className="between filters"><div className="pills">{Object.keys(kinds).map(label=><button key={label} aria-pressed={kind===label} onClick={()=>setKind(label)}>{label}</button>)}</div>
        <small>{rows.length} matches in {txns.length} loaded transactions</small></div>
      {!busy && !rows.length && <p>No matches in loaded transactions.</p>}
      {months.map(month=><details key={month} className="activityMonth" open>
        <summary>{monthName(month)} · {visible.filter(t=>t.date.startsWith(month)).length}</summary>
        {visible.filter(t=>t.date.startsWith(month)).map(t=>(
            <div className="pos" key={t.id}>
              <div className="kv"><span><span className="badge" style={k(TXN_COLOR[t.kind] ?? GREY)}>{t.kind}</span> <b>{t.symbol}</b> {t.units && <span className="muted small">{Number(t.units)} units</span>}</span><span>{t.amount_cents > 0 ? '+' : ''}{exact(t.amount_cents)}{t.currency === 'USD' ? ' USD' : ''}</span></div>
              <div className="kv muted small">
                <span>{t.date} · {t.account}{t.notes && <> · {t.notes}</>}{t.source === 'manual+questrade' && <> · Manual receipt matched to Questrade {!readOnly && <button className="link small" onClick={() => api('/api/transactions/'+t.id+'/split-match','POST').then(() => load()).catch(e => setError(e.message))}>Count as two separate receipts</button>}</>}</span>
                {['DEPOSIT','WITHDRAWAL'].includes(t.kind) && (
                  <span className="row tight">
                    <span className="tag">{t.room_treatment === 'review' ? 'Needs review' : t.room_treatment === 'direct' ? 'Excluded (direct transfer)' : t.room_treatment === 'rrsp_to_fhsa' ? 'RRSP rollover' : t.kind === 'DEPOSIT' ? 'Normal contribution' : 'Cash withdrawal'}</span>
                    {t.kind === 'DEPOSIT' && t.room_treatment === 'cash' && ['TFSA','FHSA','RRSP'].includes(t.account_kind) && <a href={'?tab=Room&room=Year&year='+t.date.slice(0,4)}>View in Contributions →</a>}
                    <label className="small"><input type="checkbox" className="tick" checked={t.room_treatment === 'direct'} disabled={readOnly} onChange={e => api('/api/transactions/'+t.id+'/room-treatment','PUT',{treatment:e.target.checked ? 'direct' : 'cash'}).then(() => load()).catch(err => setError(err.message))} /> Exclude transfer</label>
                    {t.kind === 'DEPOSIT' && t.room_treatment !== 'direct' && t.room_treatment !== 'rrsp_to_fhsa' && ['RRSP', 'FHSA', 'REGISTERED', 'REVIEW'].includes(t.account_kind) && (
                      <label className="small"><input type="checkbox" className="tick" checked={t.employer} disabled={readOnly} onChange={e => api('/api/transactions/'+t.id+'/employer','PUT',{employer:e.target.checked}).then(() => load()).catch(err => setError(err.message))} /> Refund already reduced</label>
                    )}
                    {t.account_kind === 'FHSA' && t.kind === 'DEPOSIT' && t.room_treatment !== 'direct' && (
                    <label className="small"><input type="checkbox" className="tick" checked={t.room_treatment === 'rrsp_to_fhsa'} disabled={readOnly} onChange={e => api('/api/transactions/'+t.id+'/room-treatment','PUT',{treatment:e.target.checked ? 'rrsp_to_fhsa' : 'cash'}).then(() => load()).catch(err => setError(err.message))} /> RRSP rollover</label>
                    )}
                  </span>
                )}
                {!readOnly && <button className="link small" onClick={() => api(`/api/transactions/${t.id}`, 'DELETE').then(() => load()).catch((e) => setError(e.message))}>Delete</button>}
              </div>
            </div>
          ))}
        </details>)}
          {rows.length <= shown && more && <button className="btn sm ghost" disabled={busy} onClick={() => load(true)}>Load older transactions</button>}
          {rows.length > shown && <button className="btn sm ghost" onClick={() => setShown(shown + 100)}>Show more</button>}
          {error && <p className="error small" role="alert">{error}</p>}
      </article>
      {!readOnly && <AddTransaction accounts={holdings.accounts} onChange={load} />}
    </>
  )
}

/** For accounts that cannot connect, such as a workplace plan: upload the activity file downloaded from the brokerage. */
export function ImportFile({ accounts, onChange }: { accounts: Account[]; onChange: () => void }) {
  const [account, setAccount] = useState('')
  const [note, setNote] = useState('')
  const upload = async (e: ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0]
    if (!file) return
    setNote('Importing…')
    try {
      const r = await api<{ accounts: number; imported: number; skipped: number; unread: number }>(`/api/questrade/import${account ? `?account_id=${account}` : ''}`, 'POST', file)
      setNote(`${r.imported} added across ${r.accounts} ${r.accounts === 1 ? 'account' : 'accounts'}, ${r.skipped} already here${r.unread ? `, ${r.unread} rows left out (types that are not tracked, like currency conversions)` : ''}.`)
      onChange()
    } catch (err) {
      setNote((err as Error).message)
    }
    e.target.value = ''
  }
  return (
    <section className="card">
      <label className="label" htmlFor="activity-file">Import an activity file</label>
      <span className="muted small">For accounts that cannot connect, like a workplace plan. Download your account activity from Questrade as Excel or CSV and choose it here. Importing the same file twice is safe.</span>
      <div className="stack">
        <select aria-label="Account to import into" value={account} onChange={(e) => setAccount(e.target.value)}>
          <option value="">Use the accounts named in the file</option>
          {accounts.map((a) => <option key={a.id} value={a.id}>Put everything in {a.name}</option>)}
        </select>
        <input id="activity-file" type="file" accept=".xlsx,.csv,text/csv" onChange={upload} />
      </div>
      {note && <p className="small" role="status">{note}</p>}
    </section>
  )
}

export function QuestradeCard({ onChange }: { onChange: () => void }) {
  const [q, setQ] = useState<Questrade | null>(null)
  const [token, setToken] = useState('')
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState('')

  const load = () => api<Questrade>('/api/questrade').then(setQ).catch(e => setNote(e.message))
  useEffect(() => void load(), [])

  const run = (call: Promise<{ imported?: number } | null>) => {
    setBusy(true); setNote('')
    call
      .then((r) => { setNote(r?.imported != null ? `Synced. ${r.imported} new transactions.` : ''); setToken(''); onChange() })
      .catch((e) => setNote(e.message))
      .finally(() => { setBusy(false); load() })
  }

  if (!q) return <section className="card muted">{note || 'Loading Questrade…'}{note && <button onClick={load}>Retry</button>}</section>
  return (
    <article className="portTotal syncStatus">
      <small className="stamp">Questrade · Read-only connection</small>
      <h3>{q.connected ? q.last_error?'Sync failed':q.last_warning?'Partial update':'Connected':'Connect Questrade'}</h3>
      {q.connected ? (
        <>
          <span>Connected. {q.last_sync ? `Last synced ${q.last_sync}.` : 'Not synced yet.'} It syncs by itself every morning.</span>
          {q.last_warning && <p className="warn" role="status">{q.last_warning}</p>}
          {q.last_error && <p className="error small" role="alert">{q.last_error}</p>}
          <div className="row">
            <button className="btn sm" disabled={busy} onClick={() => run(api('/api/questrade/sync', 'POST'))}>{busy ? 'Syncing…' : 'Sync now'}</button>
            <button className="btn sm ghost" disabled={busy} onClick={() => run(api('/api/questrade', 'DELETE'))}>Disconnect</button>
          </div>
        </>
      ) : q.available === false ? (
        <span className="muted">Brokerage connections are not set up on this server yet.</span>
      ) : (
        <form className="stack" onSubmit={(e: FormEvent) => { e.preventDefault(); run(api('/api/questrade/connect', 'POST', { refresh_token: token })) }}>
          <span className="muted small">In Questrade, open API centre → Personal apps → generate a token for manual authorization, then paste it here. It is stored encrypted and used only to read your activity.</span>
          <label className="small" htmlFor="qt-token">Questrade token</label>
          <input id="qt-token" type="password" autoComplete="off" value={token} onChange={(e) => setToken(e.target.value)} required />
          <button className="btn sm" disabled={busy}>{busy ? 'Connecting… the first sync can take a few minutes' : 'Connect and sync'}</button>
        </form>
      )}
      {note && <p className="small" role="status">{note}</p>}
    </article>
  )
}

function AddTransaction({ accounts, onChange }: { accounts: Account[]; onChange: () => void }) {
  const [f, setF] = useState({ account: '', newName: '', newKind: 'TFSA', date: today(), kind: 'DEPOSIT', symbol: '', units: '', amount: '', currency: 'CAD' })
  const [note, setNote] = useState('')
  const [busy, setBusy] = useState(false)
  const [created, setCreated] = useState<Account | null>(null)
  if (created && !accounts.some(a=>a.id===created.id)) accounts = [...accounts,created]
  const set = (k: keyof typeof f) => (e: { target: { value: string } }) => setF({ ...f, [k]: e.target.value })
  const trade = f.kind === 'BUY' || f.kind === 'SELL'
  const creating = accounts.length === 0 || f.account === 'new'

  const submit = async (e: FormEvent) => {
    e.preventDefault()
    if (busy) return
    setBusy(true); setNote('')
    try {
      let account_id = Number(f.account || accounts[0]?.id)
      if (creating) {
        const a = await api<Account>('/api/accounts','POST',{name:f.newName,kind:f.newKind})
        account_id = a.id; setCreated(a); setF({...f,account:String(a.id),newName:''})
      }
      await api('/api/transactions', 'POST', { account_id, date: f.date, kind: f.kind, symbol: f.symbol || null, units: trade ? f.units : null, amount: f.amount, currency: f.currency })
      setF({ ...f, account: String(account_id), newName: '', symbol: '', units: '', amount: '' })
      setNote('Added.')
      onChange()
    } catch (err) {
      setNote((err as Error).message)
    } finally { setBusy(false) }
  }

  return (
    <details className="card">
      <summary>Add a transaction by hand</summary>
      <form className="stack" onSubmit={submit}>
        {accounts.length > 0 && (
          <>
            <label className="small" htmlFor="tx-account">Account</label>
            <select id="tx-account" value={f.account} onChange={set('account')}>
              {accounts.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}
              <option value="new">New account…</option>
            </select>
          </>
        )}
        {creating && (
          <div className="row">
            <input aria-label="New account name" placeholder="Account name" value={f.newName} onChange={set('newName')} required />
            <select aria-label="New account type" value={f.newKind} onChange={set('newKind')}>
              {Object.entries(ACCOUNT_KINDS).map(([k, v]) => <option key={k} value={k}>{v}</option>)}
            </select>
          </div>
        )}
        <div className="row">
          <select aria-label="Type" value={f.kind} onChange={set('kind')}>
            {['DEPOSIT', 'WITHDRAWAL', 'BUY', 'SELL', 'DIVIDEND', 'FEE'].map((k) => <option key={k}>{k}</option>)}
          </select>
          <input aria-label="Date" type="date" value={f.date} onChange={set('date')} required />
        </div>
        {(trade || f.kind === 'DIVIDEND') && (
          <div className="row">
            <input aria-label="Symbol" placeholder="Symbol, e.g. VFV.TO" value={f.symbol} onChange={set('symbol')} required={trade} />
            {trade && <input aria-label="Units" placeholder="Units" inputMode="decimal" value={f.units} onChange={set('units')} required />}
          </div>
        )}
        <div className="row">
          <input aria-label="Total amount" placeholder="Total amount" inputMode="decimal" value={f.amount} onChange={set('amount')} required />
          <select aria-label="Currency" value={f.currency} onChange={set('currency')}><option>CAD</option><option>USD</option></select>
        </div>
        <button className="btn sm" disabled={busy}>Add</button>
        {note && <p className="small" role="status">{note}</p>}
      </form>
    </details>
  )
}
