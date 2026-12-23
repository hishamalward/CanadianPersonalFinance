import { useEffect, useState } from 'react'
import { Holdings, Me, Questrade, api, today, percent, exact, money, monthName, signed } from './api'
import { Book, position } from './debt'
import Heading, {dateLabel} from './Heading'
import { type RoomData } from './Room'
import { useInsights } from './Insights'
import { KIND_COLOR, Spark, k } from './viz'

type Spend = { groups: {name:string;kind:string;spent_cents:number;target_cents:number}[]; months_12: {month:string;actual_expenses_cents:number;expense_target_cents:number}[]; planned_expenses_cents: number; unlabelled: number; month: string; spending_cents: number; income_cents: number; saved_cents: number; savings_rate: number | null; trend: { month: string; spending_cents: number; income_cents: number }[] }
type Go = (tab: 'Invest' | 'Room' | 'Spend' | 'Debts', payday?:string) => void

export default function Home({ me, go }: { me: Me; go: Go }) {
  const [privateView, setPrivateView] = useState(false)
  const [h, setH] = useState<Holdings | null>(null)
  const [book,setBook] = useState<Book|null>(null)
  const [spend, setSpend] = useState<Spend | null>(null)
  const [room, setRoom] = useState<RoomData | null>(null)
  const [sync, setSync] = useState<Questrade | null>(null)
  const [note, setNote] = useState('')
  const { d: insights } = useInsights('?period=1Y')

  useEffect(() => {
    api<Holdings>('/api/holdings').then(setH).catch((e) => setNote(e.message))
    api<Book>('/api/debts').then(setBook).catch(()=>setNote('Net worth could not be loaded.'))
    api<Spend>('/api/spend').then(setSpend).catch(() => setNote('Spending could not be loaded.'))
    if (!me.is_demo) api<Questrade>('/api/questrade').then(setSync).catch(() => setNote('Sync status could not be loaded.'))
    api<RoomData>('/api/room?tracking=true').then(setRoom).catch(() => setNote('Contribution room could not be loaded.'))
  }, [])

  const invested=h?.total_cents??0
  const active = room?.configured ? room.years.find(y => y.year === room.year) : undefined
  const planned = (room?.scheduled_years?.includes(room.year)) && active?.target_total != null
  const nextEvent = planned && room?.progress.find(p=>p.date>room.as_of && p.target>0)
  const history = insights?.points ?? []
  const period=insights?.returns.one_year==null?'since inception':'1 year'
  const net=insights ? insights.deposited_cents-insights.opening_cents : 0
  const flow = room?.configured ? room.progress.filter(r => r.date <= room.as_of) : []
  const review: [string, string][] = []
  const totals=book && h && position(book,invested)
  if (totals && book) {
    const upcoming=totals.loans.flatMap(a=>a.amount_cents ? [
      {date:a.terms.due,text:a.name+' · '+(a.terms.payment?money(a.terms.payment)+' due':'payment due')},
      {date:a.terms.term,text:a.name+' · term ends'}
    ] : []).filter(e=>e.date && Date.parse(e.date)-Date.parse(book.today)<=31*86400000)
    upcoming.sort((a,b)=>a.date!.localeCompare(b.date!)).forEach(e=>review.push([e.text+' · '+e.date,'?tab=Debts&debt=Schedule']))
    if(totals.incomplete) review.push(['Add a property value to complete net worth','?tab=Debts&debt=Net+worth'])
  }
  if (room?.transfer_review) review.push([room.transfer_review + ' transfer or journal entries need classification', '?tab=Invest&invest=Transactions&review=1'])
  if (spend?.unlabelled) review.push([`${spend.unlabelled} uncategorized · ${spend.month}`, '?tab=Spend&spend=Transactions'])
  if (spend && spend.planned_expenses_cents > 0 && spend.spending_cents > spend.planned_expenses_cents) {
    review.push([`${money(spend.spending_cents - spend.planned_expenses_cents)} over budget · ${spend.month}`, '?tab=Spend&spend=Overview'])
  }
  const over=spend?.groups.filter(g=>g.kind==='EXPENSE' && g.target_cents>0 && g.spent_cents>g.target_cents)??[]
  if(over.length) review.push([over.map(g=>g.name).join(', ')+' over allocation','?tab=Spend&spend=Overview'])
  if (sync?.connected) {
    const delayed = sync.last_sync && Date.parse(today()) - Date.parse(sync.last_sync) >= 2 * 86400000
    if (sync.last_error || delayed || !sync.last_sync || sync.last_warning) {
      const status = sync.last_error ? 'Sync failed' : delayed ? 'Sync delayed' : !sync.last_sync ? 'First sync pending' : 'Sync warning'
      review.push([status + (sync.last_sync ? ' · Last sync ' + sync.last_sync : ''), '?tab=Invest&invest=Accounts'])
    }
  }

  const rooms = room?.configured ? [
    {name:'FHSA',line:room.tracked_fhsa && room.summary.fhsa_yearly,color:KIND_COLOR.FHSA},
    {name:'RRSP',line:room.tracked && room.summary.rrsp,color:KIND_COLOR.RRSP},
    {name:'TFSA',line:room.tracked_tfsa && room.summary.tfsa,color:KIND_COLOR.TFSA},
    {name:'FHSA lifetime',line:room.tracked_fhsa && room.summary.fhsa_lifetime,color:KIND_COLOR.FHSA}
  ] : []
  rooms.forEach(({name,line},i)=>{
    if(!line || !room) return
    let left=line.remaining
    if(left<0 || (line.room>0 && left<=line.room*.1)) review.push([name+' · '+money(left)+' room remaining','?tab=Room&room=Year'])
    if(!planned) return
    const breach=room.progress.find(e=>{
      if(e.date<=room.as_of) return false
      const amount=e.scheduled[i===3?0:i]
      left-=amount
      return amount>0 && left<0
    })
    if(breach) review.push([name+' · scheduled amount exceeds room on '+breach.date,'?tab=Room&room=Schedule'])
  })
  const due = active?.due_total
  const spending = spend?.months_12.filter(m=>m.month<=spend.month).slice(-6) ?? []
  const months = room?.months?.slice(0,12).filter(m=>m.month<=room.as_of.slice(0,7)).slice(-6) ?? []
  const gap = spend ? spend.planned_expenses_cents-spend.spending_cents : 0
  const show = (n?:number)=>privateView?'••••':n==null?'—':money(n)
  return (
    <>
      <Heading title="Home" subtitle={(me.is_demo?'Demo · ':'')+dateLabel(room?.today??today())}>
        <button className="outline" onClick={()=>setPrivateView(!privateView)}>{privateView?'Show amounts':'Hide amounts'}</button>
      </Heading>
      <div className="homeDash">
      <div className="homeTiles withDebt">
        <article>
          <div className="between"><h3>Contributions</h3><button aria-label="Open contributions" onClick={()=>go('Room')}>↗</button></div>
          <strong className="homeAmount">{show(active?.total)}</strong>
          {!privateView && <>{planned ? 'of '+money(active!.target_total!)+' planned for '+room?.year : 'No annual target'}
          <Bars rows={months.map(m=>({month:m.month,parts:[m.fhsa,m.rrsp,m.tfsa,m.pension,m.non_reg],target:flow.filter(p=>p.date.startsWith(m.month)).reduce((s,p)=>s+p.target,0)}))}/>
          {active?.annual_only && active.target_total!=null && active.gap==null && <div className="homeFoot"><b>{money(Math.abs(active.target_total-active.total))}</b> {active.total>active.target_total?'above target':'remaining'} · Annual only</div>}
          {planned && active?.gap!=null && <div className="homeFoot"><b>{active.gap===0?'On plan':(Math.abs(active.gap)<100?exact:money)(Math.abs(active.gap))+(active.gap<0?' behind':' ahead')}</b> · {money(due??0)} due to date</div>}</>}
        </article>
        <article>
          <div className="between"><h3>Expenses</h3><button aria-label="Open expenses" onClick={()=>go('Spend')}>↗</button></div>
          <strong className="homeAmount">{show(spend?.spending_cents)}</strong>
          {!privateView && spend && <>{monthName(spend.month)} · {money(spend.planned_expenses_cents)} budget
          <Bars rows={spending.map(m=>({month:m.month,parts:[m.actual_expenses_cents],target:m.expense_target_cents}))}/>
          <div className="homeFoot"><b style={{color:gap<0?'#ad4315':'#007962'}}>{money(Math.abs(gap))} {gap<0?'over':'under'} budget</b> · {money(spend.income_cents)} net pay</div></>}
        </article>
        <article>
          <div className="between"><h3>Investments</h3><button aria-label="Open investments" onClick={()=>go('Invest')}>↗</button></div>
          <strong className="homeAmount">{show(h?.total_cents)}</strong>
          {!privateView && insights && <><b className={insights.gain_cents>=0?'up':'down'}>{signed(insights.gain_cents)} · {percent(insights.returns.all)}</b> {period==='1 year'?'over 1 year':period}
          {history.length>1 && <div className="homeLine"><Spark values={history.map(p=>p.value)} base={history.map(p=>p.deposited)} color="#147155" label="Value and net deposits over the last year" /><div className="between">{[history[0],history[Math.floor(history.length/2)],history[history.length-1]].map((p,i)=><span key={i}>{monthName(p.date.slice(0,7))}</span>)}</div></div>}
          <div className="homeFoot"><b>{signed(net)}</b> net deposits · {period}</div></>}
        </article>
        <article>
          <div className="between"><h3>Net worth</h3><button aria-label="Open net worth" onClick={()=>go('Debts','Net worth')}>↗</button></div>
          <strong className="homeAmount">{!privateView && totals?.incomplete?'Incomplete':show(totals?.net)}</strong>
          {!privateView && totals && <>Assets less debts
            <div className="comparisonBars">{([['Assets',totals.owned,'#16684f'],['Debts',totals.owed,'#ad4a21']] as const).map(([label,n,color])=>
              <div key={label}><div className="compareLegend"><span>{label}</span><b>{money(n)}</b></div>
                <div className="rail"><i style={{width:100*Math.max(0,n)/Math.max(1,totals.owned,totals.owed)+'%',background:color}}/></div></div>)}</div>
            <div className="homeFoot">{totals.incomplete?'Property value missing':<>Cash included · <b>{money(totals.cash.reduce((s,a)=>s+a.amount_cents,0))}</b></>}</div>
          </>}
        </article>
      </div>
      {!privateView && <>
      <div className="chartNote"><Keys/>　━ Monthly target　 <span style={{color:'#b5480d'}}>┄ Opening value + net deposits</span></div>
      {nextEvent && <article className="homePay">
        <div>Next payday · {dateLabel(nextEvent.date,'short')}<strong>{money(nextEvent.target)}</strong></div>
        <div>
          <div className="paySplit">{nextEvent.scheduled.map((n,i)=><i key={i} style={{flex:n,background:colors[i]}}/>)}</div>
          <div className="payLabels"><Keys amounts={nextEvent.scheduled}/></div></div>
        <button onClick={()=>go('Room',nextEvent.date)}>View payday →</button>
      </article>}
      {note && <p className="error small" role="alert">{note}</p>}
      <div className="homeBottom">
        <article><div className="between"><h3>Contribution room</h3><button onClick={()=>go('Room')}>Details →</button></div>
          <div className="homeRooms">{rooms.map(({name,line,color})=>{
            if(!line) return null
            const used=line.room>0 ? Math.max(0,line.used/line.room*100) : line.used>0?100:0
            return <div key={name}><b>{name}</b><div className="miniRoom" style={{background:'conic-gradient('+color+' '+Math.min(100,used)+'%,#ececf7 0)'}}><span>{+used.toFixed(1)}%</span></div><strong>{money(line.remaining)}</strong>left</div>
          })}</div>{rooms.length?'Rings show room used. Both FHSA limits apply to the same deposits.':'Set up contribution room to see your limits.'}
        </article>
        <article><div className="between"><h3>Review</h3><span className="alertCount">{review.length} active</span></div>
          <div className="homeActions">{review.map(([message,href])=><button key={message} onClick={()=>location.assign(href)}><i className="dot" style={k('var(--accent)')}/><span><b>{message}</b><span>{href.includes('Debts')?(href.includes('Schedule')?'Review debt schedule':'Review net worth'):href.includes('Room')?'Check contribution room':href.includes('Spend')?'Review spending':'Open investment records'}</span></span><span>→</span></button>)}</div>
          {!review.length && <p>Nothing needs review.</p>}
          <details><summary>Alert rules · 5</summary><ul><li>Room at 10% or less, or a scheduled deposit would exceed a limit.</li><li>Spending above the monthly target or a category allocation.</li><li>Unresolved investment transfers and journal entries.</li><li>Uncategorized payments.</li><li>Delayed or interrupted sync.</li></ul></details>
        </article>
      </div>
      </>}</div>
    </>
  )
}

const colors=[KIND_COLOR.FHSA,KIND_COLOR.RRSP,KIND_COLOR.TFSA,'#eba314','#db7ab4']
function Keys({amounts}:{amounts?:number[]}){
  return <>{['FHSA','RRSP','TFSA','Pension','Non-registered'].slice(0,amounts?.[4]?5:amounts?.[3]?4:3).map((name,i)=><span key={name}><span style={{color:colors[i]}}>■</span> {name}{amounts && <b>{money(amounts[i])}</b>}</span>)}</>
}

function Bars({rows}:{rows:{month:string;parts:number[];target:number}[]}){
  const totals=rows.map(r=>r.parts.reduce((a,b)=>a+b,0))
  const top=Math.max(1,...totals,...rows.map(r=>r.target))*1.1
  return <div className="homeBars">{rows.map(({month,parts,target},i)=>
    <div key={month} title={monthName(month)+' · '+money(totals[i])+' / '+money(target)}>
      <i style={{height:Math.max(0,totals[i])/top*100+'%'}}>{parts.map((n,j)=><b key={j} style={{flex:n,background:parts.length>1?colors[j]:n>target?'#dd794d':i===rows.length-1?'#16684f':'#b5cfc0'}}/>)}</i>
      {target>0 && <em style={{bottom:target/top*100+'%'}}/>}<span>{monthName(month).slice(0,3)}</span>
    </div>)}</div>
}
