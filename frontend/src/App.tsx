import Brand from './Brand'
import { useEffect, useState } from 'react'
import { Me } from './api'
import Debts from './Debts'
import Home from './Home'
import Invest from './Invest'
import Room from './Room'
import { useView } from './navigation'
import Settings from './Settings'
import Spend from './Spend'
import Welcome from './Welcome'

const ERRORS: Record<string, string> = {
  not_allowed: 'That Google account is not on the invite list.',
  cancelled: 'Sign-in was cancelled.',
  state: 'Sign-in expired. Please try again.',
  google: 'Google did not respond. Please try again.',
  google_off: 'Google sign-in is not configured on this server yet.',
  server: 'Something went wrong on our side. Please try again.',
}

const TABS = ['Home', 'Invest', 'Room', 'Spend', 'Debts', 'Account'] as const
const labels = { Home: 'Home', Invest: 'Investments', Room: 'Contributions', Spend: 'Expenses', Debts: 'Debts', Account: 'Settings' }
export default function App() {
  // undefined = still checking, null = signed out
  const [me, setMe] = useState<Me | null | undefined>(undefined)
  const [tab, setTab] = useView('tab', TABS)
  const [failure, setFailure] = useState('')
  const error = new URLSearchParams(location.search).get('error')

  const load = () =>
    fetch('/api/me')
      .then((r) => { if (r.status === 401) return null; if (!r.ok) throw Error(); return r.json() })
      .then((u) => { setFailure(''); setMe(u) })
      .catch(() => setFailure('Could not reach Maple Stash. Please try again.'))
  useEffect(() => void load(), [])

  const post = (url: string) => fetch(url, { method: 'POST' }).then(r => { if (!r.ok) throw Error(); return load() }).catch(() => setFailure('The account request failed. Please try again.'))

  if (failure) return <main className="center"><p role="alert">{failure}</p><button className="btn" onClick={load}>Retry</button></main>
  if (me === undefined) return <main className="center muted">Loading…</main>

  if (me === null) return <Welcome error={error ? (ERRORS[error] ?? 'Sign-in failed.') : undefined} onDemo={() => post('/auth/demo')} />

  return (
    <main className="six"><div className="app">
        <header className="shellbar">
          <Brand />
          <nav className="links" aria-label="Sections">
            {TABS.map(t => <button key={t} aria-label={labels[t]} aria-pressed={t===tab} aria-current={t===tab?'page':undefined} onClick={()=>setTab(t)}>{t==='Account'?'⚙':labels[t]}</button>)}
          </nav>
          <div className="profile">
            <span>{me.is_demo ? 'Demo · Read-only' : me.display_name}</span>
            <button onClick={() => post('/auth/logout')}>Sign out</button>
          </div>
        </header>
        <div className={tab==='Home'?'stage4 front':'stage4'}>
          {tab === 'Home' && <Home me={me} go={(target,payday)=>{
            const url=new URL(location.href)
            url.search='?tab='+target
            if(payday) url.searchParams.set(target==='Debts'?'debt':'payday',payday)
            history.pushState(null,'',url)
            window.dispatchEvent(new Event('popstate'))
          }} />}
          {tab === 'Invest' && <Invest readOnly={me.is_demo} />}
          {tab === 'Room' && <Room readOnly={me.is_demo} />}
          {tab === 'Spend' && <Spend readOnly={me.is_demo} />}
          {tab === 'Debts' && <Debts readOnly={me.is_demo} />}
          {tab === 'Account' && <Settings me={me} signOut={() => post('/auth/logout')} />}
        </div>
      </div></main>
  )
}
