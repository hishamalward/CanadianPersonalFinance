import type { ReactNode } from 'react'
import { today } from './api'

export function dateLabel(day:string, month:'short'|'long'='long'){
  return new Date(day+'T12:00:00').toLocaleDateString('en-US',{month,day:'numeric',year:'numeric'})
}

export default function Heading({title,subtitle=dateLabel(today()),children}:{title:string;subtitle?:string;children?:ReactNode}){
  return <div className="between title6">
    <div><h1>{title}</h1><p>{subtitle}　·　CAD</p></div>
    {children}
  </div>
}
