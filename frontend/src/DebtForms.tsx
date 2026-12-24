import { FormEvent, useEffect, useRef, useState } from 'react'
import { api, exact } from './api'
import { Balance, Book, Loan, Position, Terms, basis, cents, frequency } from './debt'
import { Line } from './DebtCharts'

export type Editor={mode:'asset'|'loan';account?:Balance}|{mode:'post';account:Loan}
type Props={book:Book;totals:Position;editor:Editor;close:()=>void;done:(id:number)=>void}
const dollars=(n?:number|null)=>n==null?'':String(n/100)
const currency={type:'number',min:0,max:1000000000,step:'0.01'}
const choices=(map:Record<number,string>)=>Object.entries(map).map(([k,v])=><option key={k} value={k}>{v}</option>)

export default function DebtForms({book,totals,editor,close,done}:Props){
  const dialog=useRef<HTMLDialogElement>(null)
  const [error,setError]=useState('')
  const [busy,setBusy]=useState(false)
  const a=editor.account,t=a?.terms
  const post=editor.mode==='post',asset=editor.mode==='asset'
  const [category,choose]=useState<Terms['category']>(t?.category??'Loan')
  const [date,setDate]=useState(post && t?.due && t.due<book.today?t.due:book.today)
  const [paid,pay]=useState(dollars(t?.payment??0))
  const [interest,charge]=useState('')
  const [manual,setManual]=useState(false)
  const [paymentEdited,setPaymentEdited]=useState(false)
  const [fees,fee]=useState('0')
  const [draw,borrow]=useState('0')
  const [end,statement]=useState('')
  const [cashId,from]=useState(totals.cash[0]?.id)
  const cash=totals.cash.find(c=>c.id===cashId)
  const history=book.activity.some(r=>r.balance_id===a?.id)
  const fx=t?.fx
  const [unit,setUnit]=useState(fx?.currency??'CAD')
  const [balance,setBalance]=useState(dollars(fx?.balance??a?.amount_cents))
  const [rate,setRate]=useState(fx?String(fx.micros/1e6):'')
  const [quoted,setQuoted]=useState(fx?.quoted??book.today)
  const [loading,setLoading]=useState(false)
  const [rateError,setRateError]=useState('')
  const foreign=unit!=='CAD'
  const micros=Math.round(Number(rate)*1e6)
  const cad=micros>0 && micros<=1e7 && cents(balance)>=0 && cents(balance)<=1e11
    ?Number((BigInt(cents(balance))*BigInt(micros)+500000n)/1000000n):0
  async function convert(code:string){
    setUnit(code)
    setRateError('')
    if(code!==unit)setRate('')
    if(code==='CAD')return
    setLoading(true)
    try{
      const quote=await api<{rate:string,quoted:string}>('/api/debts/rates/'+code)
      setRate(quote.rate)
      setQuoted(quote.quoted)
    }catch(e){setRateError((e as Error).message)}
    finally{setLoading(false)}
  }
  const linked=history || book.activity.some(r=>r.cash_id===a?.id)
  const principal=cents(paid)-cents(interest)-cents(fees)
  const closing=(a?.amount_cents??0)-principal+cents(draw)
  const remaining=(cash?.amount_cents??0)+cents(draw)-cents(paid)
  const diff=end!=='' && cents(end)!==closing
  const warning=!cash?'Add cash in Net worth before recording activity.':
    diff?'Expected '+exact(closing)+'. Difference of '+exact(Math.abs(closing-cents(end)))+'.':
    principal<0?'Interest and fees exceed this payment.':closing<0?'Payment exceeds principal and costs.':
    remaining<0?'Insufficient cash. Update your cash balance in Net worth.':
    t?.initial && t.category==='Line of credit' && cents(draw)+(a?.amount_cents??0)>t.initial?'Draw exceeds available credit.':''
  useEffect(()=>{
    const el=dialog.current!
    el.showModal()
    return ()=>el.close()
  },[])
  useEffect(()=>{
    if(!post || !a || manual || !date || date<a.updated_on || date>book.today)return
    let active=true
    charge('')
    api<{interest:number|null}>('/api/debts/'+a.id+'/forecast?posted='+date).then(r=>{
      if(active){
        charge(dollars(r.interest))
        if(!paymentEdited && t && r.interest!=null) pay(dollars(Math.min(t.payment,a.amount_cents+r.interest)))
      }
    }).catch(()=>{if(active)setError('Estimate unavailable. Enter the lender’s actual interest.')})
    return ()=>{active=false}
  },[a,post,date,manual,paymentEdited])
  async function run(request:()=>Promise<number>){
    if(busy || loading)return
    setBusy(true)
    setError('')
    try{done(await request())}catch(e){setError((e as Error).message);setBusy(false)}
  }
  function submit(e:FormEvent<HTMLFormElement>){
    e.preventDefault()
    const data=new FormData(e.currentTarget)
    const get=(key:string)=>String(data.get(key)??'')
    if(post && a){
      if(warning || !cash)return
      return run(()=>api('/api/debts/'+a.id+'/activity','POST',{posted:date,version:a.version,cash_id:cash.id,cash_version:cash.version,
        paid:cents(paid),interest:cents(interest),fees:cents(fees),draw:cents(draw),closing}))
    }
    const initial=get('initial')?cents(get('initial')):null
    const terms=asset?null:{category,initial,frequency:+get('frequency'),comments:get('comments'),
      fx:foreign?{currency:unit,micros,quoted,balance:cents(balance),initial,payment:cents(get('payment'))}:null,
      payment:cents(get('payment')),due:get('due')||null,term:get('term')||null,variable:get('rateType')==='Variable',
      rate:get('rate')===''?null:+get('rate'),basis:+get('basis')}
    run(()=>api('/api/debts','PUT',{id:a?.id,version:a?.version,name:get('name'),amount_cents:history?a!.amount_cents:foreign?cad:cents(balance),
      updated_on:get('date'),asset_type:get('type')||null,terms}))
  }
  const title=post?'Record activity · '+a!.name:(a?'Edit ':'Add ')+(asset?'asset':'debt')
  return <dialog ref={dialog} aria-labelledby="debtTitle" onCancel={e=>{e.preventDefault();if(!busy)close()}}>
    <div className="cap"><h2 id="debtTitle">{title}</h2><button disabled={busy} onClick={close} aria-label="Close">×</button></div>
    <form className="box" onSubmit={submit}>
      <div className="formgrid">
        {post && a?<><p className="full">{fx && 'Record all activity in CAD. '}Opening balance {exact(a.amount_cents)} on {a.updated_on}. Verify estimated interest against the statement. Use the cash balance before this transaction.</p>
          <label>Posting date<input required type="date" min={a.updated_on} max={book.today} value={date} onChange={e=>setDate(e.target.value)}/></label>
          <label>Cash account<select required value={cashId} onChange={e=>from(+e.target.value)}>{totals.cash.map(c=><option key={c.id} value={c.id}>{c.name} · {exact(c.amount_cents)}</option>)}</select></label>
          <label>Payment from cash ($)<input {...currency} required value={paid} onChange={e=>{pay(e.target.value);setPaymentEdited(true)}}/></label>
          <label>Interest paid ($)<input {...currency} required value={interest} onChange={e=>{charge(e.target.value);setManual(true)}}/></label>
          <label>Fees paid ($)<input {...currency} required value={fees} onChange={e=>fee(e.target.value)}/></label>
          {category==='Line of credit' && <><label>Draw into cash ($)<input {...currency} required value={draw} onChange={e=>borrow(e.target.value)}/></label>
            <button type="button" onClick={()=>{setManual(true);pay('0');charge('0');fee('0')}}>Draw only · clear payment</button></>}
          <label>Statement balance ($) · optional<input {...currency} value={end} onChange={e=>statement(e.target.value)}/></label>
          <div className="full" aria-live="polite">{warning?<p className="error">{warning}</p>:<>
            <Line label="Principal repaid">{exact(principal)}</Line><Line label="New balance">{exact(closing)}</Line>
            <Line label="Cash after activity">{exact(remaining)}</Line>
            <Line label="Net worth after activity">{totals.incomplete?'Incomplete':exact(totals.net-cents(interest)-cents(fees))}</Line></>}</div>
          <p className="full">This updates cash and debt together. It creates no expense or bank transfer.</p>
        </>:<>
          <label>Name<input name="name" required maxLength={60} defaultValue={a?.name}/></label>
          {asset?<label>Asset type<select name="type" defaultValue={a?.asset_type??'Cash'}><option>Cash</option><option>Property</option><option>Other</option></select></label>:
            <label>Debt type<select value={category} onChange={e=>choose(e.target.value as Terms['category'])}><option>Loan</option><option>Line of credit</option><option>Mortgage</option></select></label>}
          {!asset && <label className="full">Currency<select disabled={history || loading} value={unit} onChange={e=>convert(e.target.value)}>
            <option value="CAD">CAD · Canadian dollar</option><option value="MYR">MYR (RM) · Malaysian ringgit</option>
            <option value="CNY">CNY (RMB) · Chinese yuan</option><option value="EUR">EUR · Euro</option><option value="AUD">AUD · Australian dollar</option>
          </select></label>}
          <label>Current balance ({history?'CAD':unit})<input name="balance" {...currency} required readOnly={history} value={history?dollars(a?.amount_cents):balance} onChange={e=>setBalance(e.target.value)}/></label>
          <label>Balance as of<input name="date" type="date" min="1900-01-01" max={book.today} required readOnly={history} defaultValue={a?.updated_on??book.today}/></label>
          {asset?<p className="full">Add only values outside Investments. Enter the full property value before subtracting mortgages.</p>:<>
            {foreign && <>
              <label>CAD per 1 {unit}<input required type="number" min="0.000001" max="10" step="0.000001" readOnly={history || loading} value={rate}
                onChange={e=>{setRate(e.target.value);setQuoted(book.today);setRateError('')}}/></label>
              {!history && <button type="button" disabled={loading} onClick={()=>convert(unit)}>{loading?'Getting rate…':'Use latest Bank of Canada rate'}</button>}
              {rateError && <p className="full" role="alert">{rateError}</p>}
              {rate && <p className="full" aria-live="polite">{history?'Entered '+balance+' '+unit+' as ':'Balance in CAD · '}{exact(cad)} CAD at the rate dated {quoted}. {history?'Rate locked after activity.':'You can update the rate until the first activity.'} Record activity in CAD. Forecasts use CAD.</p>}
            </>}
            <label>{category==='Line of credit'?'Credit limit':'Original principal'} ({unit})<input name="initial" {...currency} defaultValue={dollars(fx?.initial??t?.initial)}/></label>
            <label>Annual rate (%)<input name="rate" type="number" step="0.0001" min={0} max={100} defaultValue={t?.rate??''} placeholder="Blank if unknown"/></label>
            <label>Rate type<select name="rateType" defaultValue={t?.variable?'Variable':'Fixed'}><option>Fixed</option><option>Variable</option></select></label>
            <label>Interest calculation<select name="basis" key={category} defaultValue={t?.basis??(category==='Mortgage'?2:category==='Line of credit'?365:0)}>{choices(basis)}</select></label>
            <label>Regular payment ({unit})<input {...currency} name="payment" defaultValue={dollars(fx?.payment??t?.payment)}/></label>
            <label>Frequency<select name="frequency" defaultValue={t?.frequency??12}>{choices(frequency)}</select></label>
            <label>Next payment<input name="due" type="date" defaultValue={t?.due??''}/></label>
            <label>Term end / maturity<input name="term" type="date" defaultValue={t?.term??''}/></label>
            <label className="full">Comments (optional)<textarea name="comments" rows={3} maxLength={4000} defaultValue={t?.comments}/></label>
            <p className="full">Use 0 for an interest-free loan. Projections need a rate, payment and next date. {history && 'Use Record activity to change a posted balance.'}</p>
          </>}
        </>}
      </div>
      {error && <p className="error" role="alert">{error}</p>}
      <div className="buttons">
        {a && !linked && !post && <button type="button" disabled={busy} onClick={()=>{
          if(confirm('Remove '+a.name+' from net worth?'))run(async()=>{await api('/api/balances/'+a.id,'DELETE');return 0})
        }}>Remove</button>}
        <button type="button" disabled={busy} onClick={close}>Cancel</button>
        <button className="primary" disabled={busy || loading || (post && !!warning)}>{busy?'Saving…':post?'Confirm activity':asset?'Save asset':'Save debt'}</button>
      </div>
    </form>
  </dialog>
}
