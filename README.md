# CanadianPersonalFinance

[![CI](https://github.com/hishamalward/CanadianPersonalFinance/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/hishamalward/CanadianPersonalFinance/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-245640)](LICENSE)
[![Canada: TFSA, FHSA and RRSP](https://img.shields.io/badge/Canada-TFSA_%C2%B7_FHSA_%C2%B7_RRSP-b42336)](#plan-your-next-paycheque)
[![Live demo: read-only](https://img.shields.io/badge/live_demo-read--only-166580)](https://maple-stash-81460710118.us-east5.run.app/)

CanadianPersonalFinance brings your paycheques, bank statements and brokerage activity into one dashboard. See where your money goes each month, plan how much to put into each registered account and find out how much of your portfolio growth came from deposits versus investment returns.

**[Open the live demo](https://maple-stash-81460710118.us-east5.run.app/)** and select **Try the demo**. The hosted app is called Maple Stash. Explore a read-only account with fictional data, no sign-up required.

![Dashboard with contribution progress, monthly spending, portfolio value and next payday](doc/shots/dashboard.png)

## Plan your next paycheque

Split planned deposits across your TFSA, FHSA and RRSP. Compare the plan with what you actually contributed, see your remaining room and explore estimated tax refunds.

## Understand your portfolio

Compare your portfolio with what the same deposits would have earned in a benchmark fund. Review dividends, gains and time-weighted returns, then look inside your ETFs to see which companies you own across funds.

## Follow your cash flow

Import bank statements, spot recurring bills and compare spending with your monthly budget. Check how your savings and investments contribute to your net worth.

| Contributions | Investments | Expenses |
| --- | --- | --- |
| ![Contribution room by account](doc/shots/Room390.png) | ![Portfolio growth and deposits](doc/shots/Invest390.png) | ![Spending by category](doc/shots/Spend390.png) |

## Explore the code

- [Calculation engine](crates/core) — Rust code for financial calculations.
- [API](crates/server) — Rust server backed by PostgreSQL.
- [Dashboard](frontend/src) — React and TypeScript.

## Get involved

Found a calculation that looks off? [Report a bug](https://github.com/hishamalward/CanadianPersonalFinance/issues/new?template=bug_report.yml) with the year, invented numbers and the result you expected. Keep personal statements, screenshots of real accounts and credentials out of issues and pull requests.

[Contributing](CONTRIBUTING.md) · [Report a security issue privately](SECURITY.md) · [MIT license](LICENSE)
