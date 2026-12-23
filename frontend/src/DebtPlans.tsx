import { useEffect, useState } from 'react'
import { exact, money } from './api'
import { Loan, Forecast, cents, forecast, sum, basis } from './debt'
import { Line, PayoffChart } from './DebtCharts'

function Rows({rows}:{rows:Forecast['rows']}){
  return <div className="wrapTable"><table className="records"><thead><tr>
    <th>Date</th><th>Payment</th><th>Principal</th><th>Interest</th><th>Remaining</th>
  </tr></thead><tbody>{rows.map(r=><tr key={r.date}>
    <td>{r.date}</td><td>{exact(r.paid)}</td><td>{exact(r.paid-r.interest)}</td><td>{exact(r.interest)}</td><td>{exact(r.closing)}</td>
  </tr>)}</tbody></table></div>
}

export function Payoff({account:a}:{account:Loan}){
  const t=a.terms
  const [payment,setPayment]=useState(String(t.payment/100))
  const [extra,setExtra]=useState('100')
  const [renewal,setRate]=useState('')
  const [result,set]=useState<{base:Forecast;plan:Forecast}>()
  const [error,fail]=useState('')
  useEffect(()=>{
    let active=true
    set(undefined)
    fail('')
    const timer=setTimeout(()=>{
      forecast(a,'?payment='+cents(payment)+'&extra='+cents(extra)+(renewal?'&renewal='+Number(renewal):''))
        .then(data=>{if(active)set(data)}).catch(e=>{if(active)fail(e.message)})
    },220)
    return ()=>{active=false;clearTimeout(timer)}
  },[a,payment,extra,renewal])
  const {base,plan}=result??{}
  if(!a.amount_cents)return <article>Paid off · no balance remaining.</article>
  return <div className="splitPane">
    <article>
      <h3>Compare payments</h3>
      <p>{exact(a.amount_cents)} owed · {t.rate==null?'Rate unknown':t.rate+'% annually'} · {basis[t.basis]}</p>
      <div className="formgrid">
        <label>Base payment ($)<input type="number" min="0" step=".01" value={payment} onChange={e=>setPayment(e.target.value)}/></label>
        <label>Extra per payment ($)<input type="number" min="0" step=".01" value={extra} onChange={e=>setExtra(e.target.value)}/></label>
        {t.term && <label className="full">Proposed annual rate after {t.term} (%)<input type="number" min="0" max="100" step=".01" placeholder="Keep current rate" value={renewal} onChange={e=>setRate(e.target.value)}/></label>}
      </div>
      <p className="small">Estimates assume {t.frequency} payments per year with no new borrowing or fees. Rates stay constant unless you model a new rate from the first payment after term end. Daily interest uses actual days. Other methods use one full period per payment. Check the lender’s prepayment rules.</p>
      {error && <p role="alert">{error}</p>}
      {base && plan && <div aria-live="polite">
        <Line label="Base payoff">{base.error??(base.rows.at(-1)?.date+' · '+base.rows.length+' payments')}</Line>
        <Line label="Proposed payoff">{plan.error??(plan.rows.at(-1)?.date+' · '+plan.rows.length+' payments')}</Line>
        {!base.error && !plan.error && <>
          <Line label="Base interest">{exact(base.cost)}</Line>
          <Line label="Proposed interest">{exact(plan.cost)}</Line>
          <Line label={base.cost>=plan.cost?'Interest saved':'Extra interest'}>{exact(Math.abs(base.cost-plan.cost))}</Line>
        </>}
      </div>}
    </article>
    <article><h3>Projected balance</h3>
      {base && plan && !base.error && !plan.error?<PayoffChart account={a} base={base} plan={plan}/>:<p>{plan?.error??base?.error??error}</p>}
      {plan && !plan.error && <details><summary>Proposed payment schedule</summary><Rows rows={plan.rows}/></details>}
    </article>
  </div>
}

export function Schedule({loans,today,record}:{loans:Loan[];today:string;record?:(a:Loan)=>void}){
  const [days,change]=useState(31)
  const [filter,choose]=useState(0)
  const [schedules,set]=useState<{a:Loan;f:Forecast}[]>()
  const [error,fail]=useState('')
  useEffect(()=>{
    let active=true
    Promise.all(loans.filter(a=>a.amount_cents).map(async a=>({a,f:(await forecast(a)).base})))
      .then(data=>{if(active)set(data)}).catch(e=>{if(active)fail(e.message)})
    return ()=>{active=false}
  },[loans])
  const within=(day:string)=>Date.parse(day)-Date.parse(today)<=days*86400000
  const active=(schedules??[]).filter(s=>!filter || s.a.id===filter)
  const rows=active.flatMap(({a,f})=>f.rows.filter(r=>within(r.date)).map((r,i)=>({...r,a,first:i===0})))
    .sort((a,b)=>a.date.localeCompare(b.date))
  return <article>
    <div className="between"><h3>Scheduled payments</h3><div className="tools">
      <select aria-label="Schedule account" value={filter} onChange={e=>choose(+e.target.value)}><option value={0}>All accounts</option>
        {loans.map(a=><option key={a.id} value={a.id}>{a.name}</option>)}</select>
      <select aria-label="Schedule period" value={days} onChange={e=>change(+e.target.value)}>{[31,60,90,365].map(n=><option key={n} value={n}>Next {n} days</option>)}</select>
    </div></div>
    <p>Estimated at current rates, including unrecorded past dates. Payments only post when confirmed.</p>
    {error && <p role="alert">{error}</p>}
    {!error && !schedules && <p>Loading…</p>}
    {active.map(({a,f})=><div key={a.id}>
      {a.terms.term && within(a.terms.term) && <p>{a.name} · term ends {a.terms.term}. Review the renewal rate in Payoff.</p>}
      {f.error && <p>{a.name} · {a.terms.due??'Date unknown'} · {money(a.terms.payment)} · {f.error}</p>}
    </div>)}
    {schedules && (rows.length?<><Line label={rows.length+' estimated payments'}>{exact(sum(rows,r=>r.paid))}</Line>
      <div className="phoneSchedule">{rows.map(r=><details key={r.a.id+'-'+r.date}>
        <summary>{r.date}{r.date<today?' · past due':''} · {r.a.name} · {exact(r.paid)}</summary>
        <Line label="Principal">{exact(r.paid-r.interest)}</Line>
        <Line label="Interest">{exact(r.interest)}</Line>
        <Line label="Remaining">{exact(r.closing)}</Line>
        {record && r.first && <button onClick={()=>record(r.a)}>Record</button>}
      </details>)}</div>
      <div className="wrapTable desktopSchedule"><table className="records"><thead><tr>
        <th>Due</th><th>Account</th><th>Payment</th><th>Principal</th><th>Interest</th><th>Remaining</th>{record && <th>Action</th>}
      </tr></thead><tbody>{rows.map(r=><tr key={r.a.id+'-'+r.date}>
        <td>{r.date}{r.date<today?' · past due':''}</td><td>{r.a.name}</td><td>{exact(r.paid)}</td>
        <td>{exact(r.paid-r.interest)}</td><td>{exact(r.interest)}</td><td>{exact(r.closing)}</td>
        {record && <td>{r.first && <button onClick={()=>record(r.a)}>Record</button>}</td>}
      </tr>)}</tbody></table></div></>:<p>No projected payments in this period.</p>)}
  </article>
}
