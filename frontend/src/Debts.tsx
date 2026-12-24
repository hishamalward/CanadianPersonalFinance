import { useEffect, useMemo, useState } from 'react'
import { api, exact, Holdings, money, monthName } from './api'
import Heading, { dateLabel } from './Heading'
import { useView } from './navigation'
import { Balance, Book, Loan, basis, frequency, months, position, principal } from './debt'
import { Line, Monthly, Overview } from './DebtCharts'
import DebtForms, { Editor } from './DebtForms'
import { Schedule, Payoff } from './DebtPlans'

const pages=['Overview','Accounts','Schedule','Activity','Payoff','Net worth'] as const
const colors={'Loan':'#16684f','Mortgage':'#665c96','Line of credit':'#ad4a21'}

export default function Debts({readOnly}:{readOnly:boolean}){
  const [data,set]=useState<{book:Book;invested:number}>()
  const [error,fail]=useState('')
  const [rev,reload]=useState(0)
  const [page,go]=useView('debt',pages)
  const [selected,pick]=useState(0)
  const [editor,edit]=useState<Editor>()
  const [period,month]=useState('')
  const [filter,choose]=useState(0)
  const [index,select]=useState(5)
  const [notice,message]=useState('')
  useEffect(()=>{
    let active=true
    Promise.all([api<Book>('/api/debts'),api<Holdings>('/api/holdings')])
      .then(([book,h])=>{if(active)set({book,invested:h.total_cents})})
      .catch(e=>{if(active)fail(e.message)})
    return ()=>{active=false}
  },[rev])
  const totals=useMemo(()=>data && position(data.book,data.invested),[data])
  function refresh(){
    fail('')
    set(undefined)
    reload(n=>n+1)
  }
  if(error)return <p role="alert">{error} <button onClick={refresh}>Reload balances</button></p>
  if(!data || !totals)return <p>Loading balances…</p>
  const {book,invested}=data
  const {loans,debts,assets,owned,owed,net,incomplete,property,mortgages}=totals
  const a=loans.find(x=>x.id===selected)??loans[0]
  const t=a?.terms
  const pickAccount=(id:number)=>{pick(id);select(5)}
  const inspect=(key:string,id=0)=>{month(key);choose(id);go('Activity')}
  const record=(account:Loan)=>edit({mode:'post',account})
  const history=a?months(book,[a]):[]
  const records=book.activity.filter(r=>(!filter||r.balance_id===filter) && r.posted.startsWith(period))
  const accountName=(id:number|null)=>book.accounts.find(x=>x.id===id)?.name
  const add=!readOnly && <button className="primary" onClick={()=>edit({mode:'loan'})}>Add debt</button>
  const editBalance=(b:Balance)=>!readOnly && <button className="flat" onClick={()=>edit({mode:b.kind==='ASSET'?'asset':'loan',account:b})}>{b.kind==='DEBT' && !b.terms?'Add terms':'Edit'}</button>
  const progress=t?.initial?100*(t.category==='Line of credit'?a.amount_cents/t.initial:1-a.amount_cents/t.initial):0
  const amount=incomplete?'Incomplete':exact(net)
  const accountPicker=a && <label>Account <select value={a.id} onChange={e=>pickAccount(+e.target.value)}>
    {loans.map(x=><option value={x.id} key={x.id}>{x.name}</option>)}</select></label>
  const balances=(rows:Balance[])=>rows.map(b=><div key={b.id} className="debtLine">
    <span>{b.name} {editBalance(b)}<small>{b.asset_type??b.terms?.category??'Other balance'} · {b.updated_on}</small></span>
    <b>{exact(b.amount_cents)}</b>
  </div>)
  const entries=(recent=false)=>{
    const rows=recent?book.activity.filter(r=>r.balance_id===a.id).slice(0,4):records
    return rows.length?rows.map(r=><details key={r.id}>
      <summary>{r.posted} · {accountName(r.balance_id)} · {r.paid>0?exact(r.paid)+' paid ':''}{r.draw>0?exact(r.draw)+' drawn':''}</summary>
      <Line label="Opening balance">{exact(r.closing+principal(r)-r.draw)}</Line>
      <Line label="Principal repaid">{exact(principal(r))}</Line>
      <Line label="Interest">{exact(r.interest)}</Line><Line label="Fees">{exact(r.fees)}</Line>
      <Line label="New borrowing">{exact(r.draw)}</Line><Line label="Closing balance">{exact(r.closing)}</Line>
      <Line label={accountName(r.cash_id)??'Cash change'}>{exact(r.draw-r.paid)}</Line>
      {!readOnly && r.undoable && <button onClick={async()=>{
        if(!confirm('Reverse this entry and its cash movement?'))return
        try{await api('/api/debts/activity/'+r.id,'DELETE');message('Activity reversed.');refresh()}
        catch(e){fail((e as Error).message)}
      }}>Undo this activity</button>}
    </details>):<p>No activity for this selection.</p>
  }
  return <div className="debtWorkspace">
    <Heading title="Debts" subtitle={dateLabel(book.today)}>
      <nav className="debtnav sub" aria-label="Debt views">{pages.map(p=><button key={p} aria-pressed={page===p} aria-current={page===p?'page':undefined} onClick={()=>go(p)}>{p}</button>)}</nav>
      {add}
    </Heading>
    <div className="homeDash">
      {notice && <div role="status" className="between">{notice}<button className="flat" onClick={()=>message('')}>Dismiss</button></div>}
      {page!=='Net worth' && debts.length>loans.length && <div className="small">{exact(owed-loans.reduce((s,x)=>s+x.amount_cents,0))} in other liabilities also counts toward <button className="flat" onClick={()=>go('Net worth')}>Net worth →</button></div>}
      {!a && page!=='Net worth'?<article><h3>Start with a loan, line of credit or mortgage</h3>
        <p>Add the balance from your latest statement. Add a cash account in Net worth to record payments.</p>
        <button onClick={()=>go('Net worth')}>Manage assets and liabilities →</button></article>:<>
        {page==='Overview' && <Overview book={book} loans={loans} inspect={inspect}/>}
        {(page==='Overview'||page==='Accounts') && <div className="splitPane">
          {page==='Overview'?<article className="sheet">
            <div className="cap"><h3>Accounts</h3><button onClick={()=>inspect('')}>Activity</button></div>
            {loans.map(x=><button className="account" key={x.id} aria-pressed={x===a} onClick={()=>pickAccount(x.id)}>
              <i style={{background:colors[x.terms.category]}}/><span><b>{x.name}</b><small>{x.terms.rate==null?'Rate unknown':x.terms.rate+'% '+(x.terms.variable?'variable':'fixed')}</small></span>
              <span>{x.terms.payment && x.amount_cents?money(x.terms.payment):'—'}<small>{frequency[x.terms.frequency]}</small></span>
              <span><span className="figure">{money(x.amount_cents)}</span><small>{x.terms.fx && x.terms.fx.currency+' · '}{x.updated_on}</small></span><span>›</span>
            </button>)}
            <div className="inner"><Line label="Net worth">{amount}</Line>
              <div className="between"><span className="small">{money(owned)} assets less {money(owed)} debts</span><button className="flat" onClick={()=>go('Net worth')}>Details →</button></div>
            </div>
          </article>:<article>
            <div className="between"><h3>Balance owed</h3>{accountPicker}</div>
            <Line label={monthName(history[index].key)}>{exact(history[index].close??0)}</Line>
            <Monthly data={history} index={index} select={select}/>
            <p className="small">From {a.opened}. Months without new activity carry the last recorded balance forward.</p>
            <div className="between"><h3>Recent activity</h3><button onClick={()=>inspect('',a.id)}>All activity</button></div>{entries(true)}
          </article>}
          <article className="sheet">
            <div className="cap"><h3>{a.name}</h3><div className="tools">{page==='Overview' && <button onClick={()=>go('Accounts')}>Details →</button>}{editBalance(a)}</div></div>
            <div className="inner">
              <div className="keyval"><div><small>{t.category} balance</small><div className="num">{exact(a.amount_cents)}</div></div>
                <div><small>{t.variable?'Variable':'Fixed'} annual rate</small><div className="num">{t.rate==null?'Unknown':t.rate+'%'}</div></div></div>
              {t.fx && <p className="small">Entered {(t.fx.balance/100).toFixed(2)} {t.fx.currency} · 1 {t.fx.currency} = {t.fx.micros/1e6} CAD on {t.fx.quoted}</p>}
              {t.comments && <p className="comments">{t.comments}</p>}
              {t.initial!=null && <><div className="rail"><i style={{background:colors[t.category],width:progress+'%'}}/></div>
                <div className="progressMeta"><span>{+progress.toFixed(1)}% {t.category==='Line of credit'?'used':'repaid'}</span><span>{t.category==='Line of credit'?'Limit':'Original'} {money(t.initial)}</span></div>
                {t.category==='Line of credit' && <Line label="Available credit">{exact(t.initial-a.amount_cents)}</Line>}</>}
              <Line label={t.due??'Planned payment'}>{!a.amount_cents?'No balance':t.payment?exact(t.payment)+' · '+frequency[t.frequency]:'Not set'}</Line>
              <Line label="Interest">{basis[t.basis]}</Line>
              {t.term && <Line label="Term ends">{t.term}</Line>}
              {t.category==='Mortgage' && <Line label="Combined property equity">{incomplete?'Property value missing':exact(property-mortgages)}</Line>}
              <div className="tools divider">
                {!readOnly && (totals.cash.length?<button className="action" onClick={()=>record(a)}>{t.category==='Line of credit'?'Payment or draw':'Record payment'}</button>:
                  <button onClick={()=>edit({mode:'asset'})}>Add cash to record payments</button>)}
                <button onClick={()=>go('Payoff')}>{t.term?'Payoff & renewal':'Plan payoff'}</button>
              </div>
            </div>
          </article>
        </div>}
        {page==='Activity' && <article>
          <div className="between"><h3>Posted activity</h3><div className="tools">
            <select aria-label="Activity account" value={filter} onChange={e=>choose(+e.target.value)}><option value={0}>All accounts</option>
              {loans.map(x=><option key={x.id} value={x.id}>{x.name}</option>)}</select>
            <select aria-label="Activity month" value={period} onChange={e=>month(e.target.value)}><option value="">All months</option>
              {[...new Set([period,...book.activity.map(r=>r.posted.slice(0,7))])].filter(Boolean).sort().reverse().map(m=><option key={m} value={m}>{monthName(m)}</option>)}</select>
          </div></div>{entries()}</article>}
        {page==='Schedule' && <Schedule loans={loans} today={book.today} record={readOnly?undefined:record}/>}
        {page==='Payoff' && <>{accountPicker}<Payoff key={a.id} account={a}/></>}
        {page==='Net worth' && <>
          <article><div className="between"><h3>Assets less debts</h3><span className="num">{amount}</span></div>
            <p>{exact(owned)} in assets − {exact(owed)} in liabilities</p>
            {incomplete && <p className="error">Add the full property value to complete net worth.</p>}
            {property>0 && <p>Combined property equity {exact(property-mortgages)} · already included once.</p>}
          </article>
          <div className="splitPane">
            <article><div className="between"><h3>Assets · {money(owned)}</h3>{!readOnly && <button onClick={()=>edit({mode:'asset'})}>Add asset</button>}</div>
              <Line label="Investments · linked">{exact(invested)}</Line>{balances(assets)}
              <p className="small">Include cash before recording payments. Omit assets already held in Investments.</p>
            </article>
            <article><h3>Debts · {money(owed)}</h3>{balances(debts)}<p className="small">Only outstanding balances count. Future interest and unused credit are excluded.</p></article>
          </div>
        </>}
      </>}
      {editor && !readOnly && <DebtForms {...{book,totals,editor}} close={()=>edit(undefined)} done={id=>{
        if(editor.mode!=='asset')pickAccount(id)
        message(editor.mode==='post'?'Activity recorded. Cash and debt updated.':id?'Balance saved.':'Balance removed.')
        edit(undefined)
        refresh()
      }}/>}
    </div>
  </div>
}
