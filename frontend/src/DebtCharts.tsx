import { CSSProperties, ReactNode, useState } from 'react'
import { exact, money, monthName } from './api'
import { Book, Forecast, Loan, months } from './debt'

type Series=ReturnType<typeof months>
const green='#16684f', rust='#ad4a21'
export function Line({label,children}:{label:string;children:ReactNode}){
  return <div className="debtLine"><span>{label}</span><b>{children}</b></div>
}

function Frame({low,high,kind,children}:{low:number;high:number;kind:string;children:(y:(n:number)=>number)=>ReactNode}){
  if(low===high){
    const pad=Math.max(3,Math.round(high*.05))
    low=Math.max(0,low-pad)
    high+=pad
  }
  const unit=10**Math.floor(Math.log10((high-low)/3.5))
  const step=[1,1.5,2,2.5,3,4,5,6,8,10,15,20].map(n=>Math.max(1,Math.round(n*unit)))
    .find(n=>Math.ceil(high/n)-Math.floor(low/n)<=4)??Math.ceil(high-low)
  const start=Math.floor(low/step)*step,end=Math.ceil(high/step)*step
  const ticks=Array.from({length:1+(end-start)/step},(_,i)=>start+i*step)
  const labels=ticks.map(step%100?exact:money)
  const y=(n:number)=>(n-start)*100/(end-start)
  return <div className={'chartFrame '+kind} style={{'--scale':'calc('+Math.max(...labels.map(x=>x.length))+'ch + 9px)'} as CSSProperties}>
    {ticks.map((t,i)=><div key={t} aria-hidden className={'gridY '+(t?'':'zeroline')} style={{bottom:y(t)+'%'}}><span>{labels[i]}</span></div>)}
    {children(y)}
  </div>
}

export function Monthly({data,index,select,bars=false}:{data:Series;index:number;select:(i:number)=>void;bars?:boolean}){
  const values=data.map(m=>m.close==null?null:bars?m.paid:m.close)
  const known=values.filter((v):v is number=>v!==null)
  if(!known.length)return <p>No balances recorded.</p>
  const x=(i:number)=>bars?(i+.5)*100/6:i*20
  return <Frame low={bars?0:Math.min(...known)} high={Math.max(...known)} kind={bars?'columns':'balance'}>{y=><>
    {!bars && <><div className="cursor" style={{left:x(index)+'%'}}/>
      <svg className="trace" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden>
        <polyline stroke={green} points={values.map((v,i)=>v==null?'':x(i)+','+(100-y(v))).join(' ')}/>
      </svg></>}
    {data.map((m,i)=>{
      const v=values[i],hot=i===index?' hot':'',left=x(i)+'%'
      const msg=monthName(m.key)+' · '+(v===null?'No history':bars?exact(v)+' paid, '+exact(v-m.cost)+' principal, '+exact(m.cost)+' interest and fees':exact(v)+' owed')
      return <div key={m.key}>
        <span aria-hidden className={'monthLabel'+hot} style={{left}}>{m.label}</span>
        {v!==null && <>
          {bars?<div aria-hidden className={'atMonth'+hot} style={{left:i*100/6+'%',width:100/6+'%'}}>
            <i style={{height:y(v)+'%'}}><b style={{flex:v-m.cost,background:green}}/><b style={{flex:m.cost,background:rust}}/></i>
          </div>:<i className={'marker'+hot} style={{left,bottom:y(v)+'%'}}/>}
          <button className="hit" aria-label={msg} title={msg} aria-pressed={index===i} onClick={()=>select(i)}
            style={{left,width:bars?'16.66%':i===0||i===5?'min(20%,30px)':'20%'}}/>
        </>}
      </div>
    })}
  </>}</Frame>
}

export function Overview({book,loans,inspect}:{book:Book;loans:Loan[];inspect:(month:string)=>void}){
  const [index,select]=useState(5)
  const [open,toggle]=useState(false)
  const data=months(book,loans),m=data[index],label=monthName(m.key)
  const header=(title:string,amount:number,sub:string,click:()=>void)=><>
    <div className="between"><h3>{title}</h3><button aria-label={'Explore '+title} onClick={click}>↗</button></div>
    <strong className="homeAmount">{money(amount)}</strong><div className="chartSub">{sub}</div></>
  const show=()=>inspect(m.key)
  return <>
    <div className="debtMetrics">
      <article>{header('How much is owed?',m.close??0,label+' · tracked loan balance',()=>toggle(!open))}
        <Monthly {...{data,index,select}}/>
        <div className="homeFoot">Opening <b>{money(m.opening)}</b> · {m.added?'New accounts '+money(m.added):'Closing '+exact(m.close??0)}</div>
      </article>
      <article>{header('Where did payments go?',m.paid,label+' · payments recorded',show)}
        <Monthly {...{data,index,select}} bars/>
        <div className="homeFoot chartMiniKey"><span><i className="badgeDot" style={{background:green}}/>Principal <b>{money(m.paid-m.cost)}</b></span>
          <span><i className="badgeDot" style={{background:rust}}/>Interest &amp; fees <b>{money(m.cost)}</b></span></div>
      </article>
      <article>{header('What changed the balance?',Math.abs(m.net),label+' · '+(m.net<0?'net borrowing':'net paydown'),show)}
        <div className="whyChange">
          <Line label="Payments">{exact(m.paid)}</Line><Line label="Less interest and fees">− {exact(m.cost)}</Line>
          <Line label="Principal repaid">{exact(m.paid-m.cost)}</Line><Line label="Less new borrowing">− {exact(m.draw)}</Line>
          <Line label={m.net<0?'Increase from borrowing':'Net reduction'}>{exact(Math.abs(m.net))}</Line>
        </div>
        <div className="homeFoot">{m.added?'Newly tracked balances are separate from borrowing.':'Only principal reduces what you owe.'}</div>
      </article>
    </div>
    <div className="timeControls"><label>Inspect month<select value={index} onChange={e=>select(+e.target.value)}>
      {data.map((r,i)=><option key={i} value={i} disabled={r.close===null}>{monthName(r.key)}</option>)}</select></label>
      <span className="small">Pick a dot or bar to inspect a month. Accounts below stay current.</span>
      <button className="flat" aria-expanded={open} onClick={()=>toggle(!open)}>Monthly figures {open?'↑':'↓'}</button>
    </div>
    {open && <article>{data.filter(r=>r.close!==null).reverse().map(r=><details key={r.key} open={m===r}>
      <summary>{monthName(r.key)} · {exact(r.close!)} owed</summary>
      <Line label="Opening debt">{exact(r.opening)}</Line><Line label="New accounts">{exact(r.added)}</Line>
      <Line label="New borrowing">{exact(r.draw)}</Line><Line label="Less principal repaid">{exact(r.paid-r.cost)}</Line>
      <button onClick={()=>inspect(r.key)}>View activity →</button>
    </details>)}<p>Closing debt includes newly tracked accounts and draws, less principal repaid. Balances carry forward until the next statement.</p></article>}
  </>
}

export function PayoffChart({account,base,plan}:{account:Loan;base:Forecast;plan:Forecast}){
  const [step,set]=useState(1)
  const n=Math.max(base.rows.length,plan.rows.length),i=Math.min(step,n)
  const value=(f:Forecast,k:number)=>k===0?account.amount_cents:f.rows[k-1]?.closing??0
  const date=(k:number)=>k===0?account.updated_on:(base.rows[k-1]??plan.rows[k-1]).date
  return <>
    <Frame low={0} high={account.amount_cents} kind="isPayoff">{y=><>
      <svg className="trace" viewBox="0 0 100 100" preserveAspectRatio="none" aria-label="Projected balance after each payment" role="img">
        {[base,plan].map((f,j)=><polyline key={j} stroke={j?green:rust} strokeDasharray={j?'':'6 5'}
          points={Array.from({length:n+1},(_,k)=>100*k/n+','+(100-y(value(f,k)))).join(' ')}/>)}
      </svg>
      <div className="cursor" style={{left:100*i/n+'%'}}/>
      {[0,...(n>2?[Math.round(n/2)]:[]),n].map(k=><span key={k} className={'monthLabel '+(!k?'firstX':k===n?'lastX':'')} style={{left:100*k/n+'%'}}>{date(k).slice(0,7)}</span>)}
    </>}</Frame>
    <label>Payment {i} of {n} · {date(i)}<input type="range" min="0" max={n} value={i} onChange={e=>set(+e.target.value)}/></label>
    <div className="chartMiniKey"><span><i className="dashKey"/>Base {exact(value(base,i))}</span><span><i/>Proposed {exact(value(plan,i))}</span></div>
  </>
}
