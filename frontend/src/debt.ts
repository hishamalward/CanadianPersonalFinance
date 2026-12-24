import { api } from './api'

export type Terms = {
  comments?:string
  fx?:{currency:string,micros:number,quoted:string,balance:number,initial:number|null,payment:number}
  category:'Loan'|'Mortgage'|'Line of credit'
  initial:number|null
  rate:number|null
  variable:boolean
  frequency:number
  basis:number
  payment:number
  due:string|null
  term:string|null
}
export type Balance = {
  id:number
  name:string
  kind:'ASSET'|'DEBT'
  amount_cents:number
  asset_type:'Cash'|'Property'|'Other'|null
  updated_on:string
  opened:string|null
  version:number
  terms:Terms|null
}
export type Loan = Balance & { terms:Terms }
export type Entry = {
  id:number
  balance_id:number
  cash_id:number|null
  posted:string
  paid:number
  interest:number
  draw:number
  fees:number
  closing:number
  undoable:boolean
}
export type Book = {today:string,accounts:Balance[],activity:Entry[]}
export type Forecast = {error:string|null,cost:number,rows:{date:string,paid:number,interest:number,closing:number}[]}
export const forecast = (a:Loan, params='') => api<{base:Forecast,plan:Forecast}>('/api/debts/'+a.id+'/forecast'+params)
export const sum = <T,>(rows:T[],value:(row:T)=>number) => rows.reduce((s,row)=>s+value(row),0)
export const principal = (e:Entry) => e.paid-e.interest-e.fees
export const frequency:Record<number,string> = {12:'Monthly',26:'Biweekly',52:'Weekly'}
export const basis:Record<number,string> = {0:'Annual rate ÷ periods',2:'Semi-annual compounding',12:'Monthly compounding',365:'Daily simple / 365'}
export const cents = (dollars:string) => Math.round(Number(dollars)*100)
export function position(book:Book,invested:number) {
  const assets=book.accounts.filter(a=>a.kind==='ASSET')
  const debts=book.accounts.filter(a=>a.kind==='DEBT')
  const loans=debts.filter((a):a is Loan=>a.terms!==null)
  const amount=(a:Balance)=>a.amount_cents
  const cash=assets.filter(a=>a.asset_type==='Cash')
  const property=sum(assets.filter(a=>a.asset_type==='Property'),amount)
  const mortgages=sum(loans.filter(a=>a.terms.category==='Mortgage'),amount)
  const owned=sum(assets,amount)+invested, owed=sum(debts,amount)
  return {assets,debts,loans,cash,property,mortgages,owned,owed,net:owned-owed,incomplete:!property && mortgages>0}
}
export type Position = ReturnType<typeof position>

export function months(book:Book,loans:Loan[]) {
  const now=new Date(book.today.slice(0,7)+'-01T12:00:00')
  const ids=new Set(loans.map(a=>a.id))
  const activity=book.activity.filter(r=>ids.has(r.balance_id))
  return Array.from({length:6},(_,i)=>{
    const date=new Date(now.getFullYear(),now.getMonth()-5+i,1,12)
    const key=date.getFullYear()+'-'+String(date.getMonth()+1).padStart(2,'0')
    const active=loans.filter(a=>a.opened && a.opened.slice(0,7)<=key)
    const entries=activity.filter(r=>r.posted.startsWith(key))
    const paid=sum(entries,r=>r.paid),cost=sum(entries,r=>r.interest+r.fees),draw=sum(entries,r=>r.draw)
    const net=paid-cost-draw
    // Work back from the current balance, including all later payments and draws.
    const closing=(a:Loan,includeMonth:boolean)=>a.amount_cents+sum(activity.filter(r=>r.balance_id===a.id &&
      (includeMonth ? r.posted.slice(0,7)>=key : r.posted.slice(0,7)>key)),r=>principal(r)-r.draw)
    const close=active.length?sum(active,a=>closing(a,false)):null
    const added=sum(active.filter(a=>a.opened?.startsWith(key)),a=>closing(a,true))
    return {key,label:date.toLocaleDateString('en-CA',{month:'short'}).slice(0,3),close,paid,cost,draw,net,added,
      opening:(close??0)+net-added}
  })
}
