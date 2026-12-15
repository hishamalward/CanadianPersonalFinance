import { FormEvent, useState, useEffect } from 'react'
import { api, exact, money } from './api'
import type { RoomData } from './Room'
import { KIND_COLOR, k } from './viz'

type Settings = { first: string; method: 'priority' | 'proportional' | 'fixed'; cents: number[]; order: number[] }
type Annual = {year:number;cents:number[]}
type Pay = { date: string; amounts: number[] }
export type Revision = { id: number; year: number; saved_at: string; settings: Settings|Annual; pays: Pay[] }
const names = ['FHSA','RRSP','TFSA']
const orders = ['012','021','102','120','201','210']
const total = (pays: Pay[], i?:number) => pays.reduce((sum,p)=>sum+(i==null ? p.amounts.reduce((a,b)=>a+b,0) : p.amounts[i]),0)

function goal(v:Revision,i?:number){
  return 'year' in v.settings ? i==null?v.settings.cents.reduce((a,b)=>a+b,0):v.settings.cents[i] : total(v.pays,i)
}
function inherited(previous: Settings|Annual, year: number) {
  if('year' in previous) return {...previous,year}
  const date = new Date(previous.first+'T00:00:00Z')
  while (date.getUTCFullYear() < year) date.setUTCDate(date.getUTCDate()+14)
  return {...previous,first:date.toISOString().slice(0,10)}
}

export default function SavedPlan({d, readOnly, refresh}:{d:RoomData; readOnly:boolean; refresh:()=>void}) {
  const versions = d.schedules.filter(v=>v.year===d.year)
  const current = versions[0]
  const prior = d.schedules.find(v=>v.year===d.year-1)
  const past=d.year<d.this_year || d.year<d.settings.base_year
  const initial:Settings|Annual=current?.settings ?? (past ? {year:d.year,cents:[0,0,0]} : prior?inherited(prior.settings,d.year):{
    first:'',method:'proportional',order:[0,1,2],cents:[0,0,0]
  })
  const [settings,set]=useState(initial)
  const annual='year' in settings
  const [pays,setPays] = useState<Pay[]|null>(current?.pays ?? null)
  const [message,note] = useState('')
  const [busy,working] = useState(false)
  const [draft,dirty] = useState(false)
  useEffect(()=>{
    if (!draft) return
    const warn = (e:BeforeUnloadEvent) => { e.preventDefault(); e.returnValue = '' }
    window.addEventListener('beforeunload',warn)
    return ()=>window.removeEventListener('beforeunload',warn)
  },[draft])
  const locked = readOnly || (past && !annual)
  const fixed = !annual && settings.method === 'fixed'
  function edit(next:Settings|Annual) { set(next); dirty(true); setPays(null); note('') }
  async function submit(e:FormEvent<HTMLFormElement>) {
    e.preventDefault()
    if (busy || locked || (!annual && !settings.first.startsWith(d.year+'-'))) return
    const save = annual || (!!pays && draft)
    working(true)
    try {
      const result = await api<Pay[]>('/api/room/schedule',save?'PUT':'POST',{settings,revision:current?.id ?? null})
      setPays(result)
      if (save) { dirty(false); refresh() }
      note(save?'Saved.':'Review the amounts below, then save this schedule.')
      if (!save) dirty(true)
    } catch (err) { note((err as Error).message) }
    finally { working(false) }
  }
  const limits = [Math.min(d.summary.fhsa_yearly.room,d.summary.fhsa_lifetime.remaining+d.summary.fhsa_yearly.used),d.summary.rrsp.room,d.summary.tfsa.room]
  if (locked && !current) return <section className="card span"><h2>Saved plan · {d.year}</h2><p>No plan has been saved for this year.</p></section>
  return <>
    {versions.length>0 && <article>
      <h3>Plan history · {versions.length} {versions.length===1?'version':'versions'}</h3>
      <p className="muted">Earlier revisions keep their original targets. Recorded deposits stay in place.</p>
      <div className="tablewrap"><table className="table room-table mobile-summary revisions"><thead><tr><th>Revision</th>{names.map(n=><th key={n}>{n}</th>)}<th>Annual</th><th/></tr></thead>
      <tbody>{versions.map((v,i)=><tr key={v.id}><th>{'year' in v.settings?'Annual · ':'Biweekly · '}{i===0?'Current · ':''}{i===versions.length-1?'Original · ':''}{new Date(v.saved_at).toLocaleString('en-CA')}</th>
        {names.map((name,j)=><td key={name} data-label={name}>{money(goal(v,j))}</td>)}<td data-label="Annual">{money(goal(v))}</td>
        <td>{!readOnly && i>0 && (!past || 'year' in v.settings) && <button className="outline" disabled={busy} onClick={()=>edit(v.settings)}>Open as draft</button>}</td></tr>)}</tbody></table></div>
    </article>}
    <form className="card savedSchedule" onSubmit={submit}>
      <div className="between"><h2>{annual?'Annual targets':'Biweekly schedule'} · {d.year}</h2>
        <b>{current?money(goal(current))+' saved':prior&&!past?'Defaults from last year':'New plan'}</b></div>
      {!readOnly && <div className="pills" aria-label="Plan type">
        <button type="button" disabled={busy||past} aria-pressed={!annual} onClick={()=>{
          if(annual) edit({first:'',method:'proportional',order:[0,1,2],cents:settings.cents})
        }}>Biweekly</button>
        <button type="button" disabled={busy} aria-pressed={annual} onClick={()=>{
          if(!annual) edit({year:d.year,cents:fixed?names.map((_,i)=>pays?total(pays,i):0):settings.cents})
        }}>Annual only</button>
      </div>}
      <small className="muted">{annual?'Set one target per account. Only the year-end total is due. No paydays or fill order.':'Saving preserves previously scheduled paydays through today.'} Recorded deposits stay unchanged.</small>
      {annual && current && !('year' in current.settings) && <small>Saving will replace the active schedule for {d.year}. Its paydays remain in plan history.</small>}
      <fieldset className="plain" disabled={locked || busy}>
        {!annual && <div className="calendar-fields">
          <label className="field">First payday<input type="date" required min={d.year+'-01-01'} max={d.year+'-12-31'} value={settings.first} onChange={e=>edit({...settings,first:e.target.value})}/></label>
          <label className="field">Distribution<select value={settings.method} onChange={e=>edit({...settings,method:e.target.value as Settings['method'],cents:(e.target.value==='fixed')!==fixed?[0,0,0]:settings.cents})}>
            <option value="proportional">Proportional split</option><option value="priority">Priority order</option><option value="fixed">Fixed per account</option>
          </select></label>
          {settings.method==='priority' && <label className="field">Fill order<select value={settings.order.join('')} onChange={e=>edit({...settings,order:e.target.value.split('').map(Number)})}>
            {orders.map(order=><option value={order} key={order}>{order.split('').map(i=>names[Number(i)]).join(' → ')}</option>)}
          </select></label>}
        </div>}
        <div className="calendar-fields">
          {names.map((name,i)=><label className="field" key={name}><span><i className="dot" style={k(KIND_COLOR[name])}/>{name} · {fixed?'per pay':'annual'} ($)</span>
            <input type="number" step="0.01" min="0" max="10000000" required value={Number.isNaN(settings.cents[i])?'':settings.cents[i]/100}
              onChange={e=>{const value=Math.round(e.target.valueAsNumber*100); edit({...settings,cents:settings.cents.map((x,j)=>i===j?value:x)})}}/>
          </label>)}
        </div>
        <strong>{fixed?'Per payday':'Annual target'} · {exact(settings.cents.reduce((a,b)=>a+(b||0),0))}</strong>
        {!locked && <div className="row"><button className="btn" disabled={!!current && !draft}>{busy?'Working…':annual?'Save annual plan':pays && draft?'Save schedule':'Preview schedule'}</button>
          {draft && <button type="button" className="btn ghost" onClick={()=>{set(initial);dirty(false);setPays(current?.pays??null);note('')}}>Discard draft</button>}</div>}
      </fieldset>
      <span role="status">{message}</span>
      {!annual && pays && <><h3>{pays.length} paydays · {exact(total(pays))}</h3>
        <div className="tiles auto">{names.map((name,i)=><div className="tile" key={name}><small>{name}</small><b>{exact(total(pays,i))}</b>
          {d.year===d.this_year && [d.tracked_fhsa,d.tracked,d.tracked_tfsa][i] && total(pays,i)>limits[i] && <span className="down">Check opening room</span>}</div>)}</div>
        <div className="tablewrap"><table className="table room-table"><thead><tr><th>Payday</th>{names.map(n=><th key={n}>{n}</th>)}<th>Total</th></tr></thead>
          <tbody>{pays.map(p=><tr key={p.date}><th>{p.date}</th>{p.amounts.map((a,i)=><td key={i}>{exact(a)}</td>)}<td>{exact(total([p]))}</td></tr>)}</tbody>
        </table></div></>}
    </form>
  </>
}
