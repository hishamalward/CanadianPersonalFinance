import Brand from './Brand'
import { Spark, KIND_COLOR } from './viz'

export default function Welcome({ error, onDemo }: { error?: string; onDemo: () => void }) {
  return (
    <>
    <header className="shellbar"><Brand /><small>Personal finance · CAD</small></header>
    <main className="welcome six">
      <div className="lead">
        <div className="pitch">
          <h1>Know where your money stands.</h1>
          <p className="muted">Investments, contribution room and spending for Canadian accounts, kept in one private place.</p>
          {error && <p className="error" role="alert">{error}</p>}
          <div className="row">
            <a className="btn" href="/auth/google">Sign in with Google</a>
            <button className="btn ghost" onClick={onDemo}>Try the demo</button>
          </div>
          <p className="muted small">Sign-in is by invitation. The demo uses sample data and cannot be changed.</p>
        </div>

        <div className="app homeDash sample">
          <article><div className="between"><h3>Investments</h3><span>Sample portfolio</span></div>
            <strong className="homeAmount">$90,000</strong>
            <div className="homeLine"><Spark label="Sample portfolio and deposits" values={[60,65,63,69,73,74,78,76,82,87,86,90]} base={[60,62,62,64,66,68,71,72,74,76,79,80]} color="#147155"/></div>
          </article>
          <article className="homePay"><div>Next payday<strong>$1,000</strong></div><div>
            <div className="paySplit"><i style={{flex:3,background:KIND_COLOR.FHSA}}/><i style={{flex:5,background:KIND_COLOR.RRSP}}/><i style={{flex:2,background:KIND_COLOR.TFSA}}/></div>
            <div className="payLabels"><span>FHSA $300</span><span>RRSP $500</span><span>TFSA $200</span></div>
          </div></article>
        </div>
      </div>

      <div className="features">
        <div><h2>Investments</h2><p className="muted">Holdings across every account, returns against the index, dividends, and the companies inside your funds.</p></div>
        <div><h2>Contribution room</h2><p className="muted">TFSA, FHSA and RRSP room that follows your deposits, with a warning before you go over.</p></div>
        <div><h2>Spending</h2><p className="muted">Import CSV or Excel statements, label purchases, and see how each month compares with your budgets.</p></div>
      </div>
    </main></>
  )
}
