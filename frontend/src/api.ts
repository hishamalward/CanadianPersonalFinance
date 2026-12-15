// One place for talking to the server. Errors carry the server's readable message.
export async function api<T = unknown>(url: string, method = 'GET', body?: unknown): Promise<T> {
  const res = await fetch(url, {
    method,
    // A file is sent as it is; anything else goes as JSON.
    headers: body === undefined || body instanceof Blob ? undefined : { 'content-type': 'application/json' },
    body: body === undefined ? undefined : body instanceof Blob ? body : JSON.stringify(body),
  })
  const text = await res.text()
  if (!res.ok) {
    const message = res.headers.get('content-type')?.includes('application/json') ? JSON.parse(text).error : undefined
    throw new Error(message ?? (res.status === 413 ? 'This upload is too large. Split the workbook or save just the transaction sheet.' : res.status === 403 ? 'The demo is read-only.' : 'The request failed. Please try again.'))
  }
  return (text ? JSON.parse(text) : null) as T
}

const cad = new Intl.NumberFormat('en-CA', { style: 'currency', currency: 'CAD' })
const dollars = new Intl.NumberFormat('en-CA', { style: 'currency', currency: 'CAD', maximumFractionDigits: 0 })
/** Whole dollars, for totals and anything read at a glance. */
export const money = (cents: number) => dollars.format(cents / 100).replace(/^-/, '−')
/** With cents, for a single transaction, a price or a tax figure. */
export const exact = (cents: number) => cad.format(cents / 100)
const short = new Intl.NumberFormat('en-CA', { style: 'currency', currency: 'CAD', notation: 'compact', maximumFractionDigits: 1 })
export const compact = (cents: number) => short.format(cents / 100)
export const percent = (x: number | null, sign = true) => (x == null ? '—' : `${sign && x > 0 ? '+' : ''}${(x * 100).toFixed(1)}%`)
export const signed = (cents: number) => (cents > 0 ? '+' : '') + money(cents)
export const monthName = (month: string) => new Date(`${month}-15`).toLocaleDateString('en-CA', { month: 'long', year: 'numeric' })
export const today = () => new Date().toLocaleDateString('en-CA') // YYYY-MM-DD in local time

export type Me = { id: number; email: string; display_name: string; is_demo: boolean }
export type Account = { id: number; name: string; kind: string }
export type Position = { native_price: string | null; quote_date: string | null; symbol: string; name: string; units: string; price: string; book_cents: number; market_cents: number; gain_cents: number; is_cash_equiv: boolean; currency: 'CAD' | 'USD' }
export type AccountHoldings = Account & { total_cents: number; cash_cents: number; invested_cents: number; gain_cents: number; positions: Position[] }
export type Holdings = { fx_as_of: string | null; usd_cash_cad_cents: number; total_cents: number; invested_cents: number; book_cents: number; gain_cents: number; cash_cents: number; prices_as_of: string | null; accounts: AccountHoldings[] }
export type Txn = { room_treatment: string; account_kind: string; employer: boolean; id: number; date: string; account: string; kind: string; symbol: string | null; units: string | null; amount_cents: number; currency: string; notes: string; source: string }
export type Questrade = { connected: boolean; available?: boolean; last_sync?: string | null; last_warning?: string | null; last_error?: string | null }

export const ACCOUNT_KINDS: Record<string, string> = {
  TFSA: 'TFSA', RRSP: 'RRSP', FHSA: 'FHSA', DCPP: 'Pension (DCPP)', RESP: 'RESP', REGISTERED: 'Other registered', REVIEW: 'Review account type', CHEQUING: 'Chequing', SAVINGS: 'Savings', CREDIT: 'Credit', CASH: 'Cash', NON_REG: 'Non-registered',
}
