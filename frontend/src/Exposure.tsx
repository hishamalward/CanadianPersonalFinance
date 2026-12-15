import { useEffect, useState } from 'react'
import { api, money, exact } from './api'
import { Donut, GREY, k, paint } from './viz'

type Source = { symbol:string; cents:number }
type Part = { name:string; cents:number; share:number }
type Stock = Part & { symbol:string; via:Source[]; rest:boolean }
type Split = Record<string,Record<string,number>>
type Data = {
  total_cents:number; pending:number; companies:number; seen_share:number; top10_share:number
  stocks:Stock[]; sectors:Part[]; countries:Part[]; held:Record<string,number>
  sector_sources:Split; country_sources:Split
}
const pct=(v:number)=>v>0 && v<.0005?'<0.1%':(v*100).toLocaleString('en-CA',{maximumFractionDigits:1})+'%'
const cad=(n:number)=>Math.abs(n)<100?exact(n):money(n)

function Breakdown({label,part,sources,data,color}:{label:string;part:Part;sources:Source[];data:Data;color:string}){
  return <details className="exLine">
    <summary><i className="dot" style={k(color)}/>{label}
      <span>{pct(part.share)} · {cad(part.cents)}</span>
      <div className="exTrack"><i style={{background:color,width:Math.min(100,Math.max(0,part.share*100))+'%'}}/></div>
    </summary>
    {sources.slice().sort((a,b)=>b.cents-a.cents).map(({symbol,cents})=>
      <div className="between rule" key={symbol}>
        <span>{symbol}{data.held[symbol] ? ' × '+pct(cents/data.held[symbol]):''}</span>
        <b>{cad(cents)} · {pct(cents/data.total_cents)}</b>
      </div>)}
  </details>
}

export default function Exposure(){
  const [d,setD]=useState<Data|null>(null)
  const [error,setError]=useState('')
  const [mode,setMode]=useState('Sector')
  const [all,setAll]=useState(false)
  const [overlap,setOverlap]=useState(false)
  useEffect(()=>void api<Data>('/api/exposure').then(setD).catch(e=>setError(e.message)),[])
  if(!d) return <section className="card muted">{error||'Loading…'}</section>
  if(!d.total_cents) return <section className="card muted">Nothing invested yet.</section>
  const companies=d.stocks.filter(s=>!s.rest && (!overlap||s.via.length>1))
  const rest=d.stocks.filter(s=>s.rest)
  const [rows,sources]=mode==='Sector'?[d.sectors,d.sector_sources] as const:[d.countries,d.country_sources] as const
  const parts=paint(rows.map(p=>({label:p.name,value:p.cents})),7)
  return <article>
    <div className="between"><h3>Exposure</h3><div className="pills">{['Sector','Geography','Company'].map(m=>
      <button key={m} aria-pressed={m===mode} onClick={()=>setMode(m)}>{m}</button>)}</div></div>
    {d.pending>0 && <p>{d.pending} holdings awaiting classification. Funds without holdings data appear under their own symbols.</p>}
    {mode==='Company'?<>
      <div className="portStrip">
        <div className="rule">Companies<b>{d.companies}</b></div>
        <div className="rule">Your 10 largest<b>{pct(d.top10_share)}</b></div>
        <div className="rule">Seen company by company<b>{pct(d.seen_share)}</b></div>
      </div>
      <div className="between"><h3>Largest companies</h3>
        <label className="overlap"><input type="checkbox" className="tick" checked={overlap} onChange={e=>{setOverlap(e.target.checked);setAll(false)}}/> Multiple holdings only</label></div>
      {(all?companies:companies.slice(0,10)).map(s=><Breakdown key={s.symbol} label={s.name||s.symbol} part={s} sources={s.via} data={d} color="#584bd4"/>)}
      {!companies.length && <p>No companies held through multiple positions.</p>}
      {companies.length>10 && <button className="link" onClick={()=>setAll(!all)}>{all?'Show fewer':'Show '+(companies.length-10)+' more'}</button>}
      {rest.length>0 && <details><summary>Undisclosed fund holdings</summary>
        {rest.map(s=><Breakdown key={s.symbol} label={'Rest of '+s.symbol} part={s} sources={s.via} data={d} color={GREY}/>)}</details>}
    </>:<div className="accountPerf">
      <Donut parts={parts} label={mode}><b>{money(d.total_cents)}</b></Donut>
      <div>{rows.map(p=><Breakdown key={mode+p.name} label={p.name} part={p} data={d}
        sources={Object.entries(sources[p.name]??{}).map(([symbol,cents])=>({symbol,cents}))}
        color={parts.find(c=>c.label===p.name)?.color??GREY}/>)}</div>
    </div>}
    <p className="muted">Expand a row to see the weight within each holding and its share of the invested portfolio. Fund weights may use index proxies. {mode==='Geography' && 'Undisclosed countries are estimated from disclosed holdings.'}</p>
  </article>
}
