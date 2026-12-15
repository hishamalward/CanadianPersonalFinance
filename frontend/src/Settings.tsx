import {useState} from 'react'
import Heading from './Heading'
import {Me} from './api'

const exportsByType={
  'Full account':[['Excel workbook (.xlsx)','/api/export.xlsx'],['Full backup (.json)','/api/export'],['Full ledger (.csv)','/api/export.csv']],
  'Spending':[['Download CSV','/api/spend/txns.csv?all_dates=true'],['Download XLSX','/api/spend/txns.xlsx?all_dates=true']]
}

export default function Account({me,signOut}:{me:Me;signOut:()=>void}){
  const [dataset,choose]=useState<keyof typeof exportsByType>('Full account')
  return <>
    <Heading title="Settings" subtitle="Account &amp; data"/>
    <article className="stack">
      <h3>Data exports</h3>
      <p className="muted">Keep these unencrypted downloads private. {me.is_demo?'This account contains sample data only.':''}</p>
      <label className="field">Dataset<select value={dataset} onChange={e=>choose(e.target.value as keyof typeof exportsByType)}>
        {Object.keys(exportsByType).map(label=><option key={label}>{label}</option>)}
      </select></label>
      <div className="pills">{exportsByType[dataset].map(([label,path])=><a key={path} className="outline" download href={path}>{label}</a>)}</div>
    </article>
    <article className="between"><div><h3>{me.display_name}</h3>{me.email}</div><button className="outline" onClick={signOut}>Sign out</button></article>
  </>
}
