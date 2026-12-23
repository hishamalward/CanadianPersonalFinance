# CanadianPersonalFinance

[![CI](https://github.com/hishamalward/CanadianPersonalFinance/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/hishamalward/CanadianPersonalFinance/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-245640)](LICENSE)
[![Canada: TFSA, FHSA and RRSP](https://img.shields.io/badge/Canada-TFSA_%C2%B7_FHSA_%C2%B7_RRSP-b42336)](#plan-your-next-paycheque)
[![Live demo: read-only](https://img.shields.io/badge/live_demo-read--only-166580)](https://maple-stash-81460710118.us-east5.run.app/)

Personal finance software for Canadians. Sync Questrade to track your holdings, returns and dividends, plan TFSA, FHSA and RRSP contributions, budget by spending category, and track loans, mortgages and lines of credit.

**[Open the live demo](https://maple-stash-81460710118.us-east5.run.app/)** and select **Try the demo**. The hosted app is called Maple Stash. Explore a read-only account with fictional data, no sign-up required.

![Home with contributions, expenses, investments, assets, debts, net worth and upcoming payments](doc/shots/dashboard.png)

## Track your investments

Sync your Questrade accounts to track holdings, gains, dividends and returns. See how much of your portfolio growth came from deposits and how much came from investment gains. Look inside your ETFs to see which companies you own across funds.

## Plan your next paycheque

Split planned deposits across your TFSA, FHSA and RRSP. Compare the plan with what you actually contributed, see your remaining room and explore estimated tax refunds.

## Manage your budget

Import bank statements, spot recurring bills and compare spending with your monthly budget. Check how your savings and investments contribute to your net worth.

| Investments | Contributions | Expenses |
| --- | --- | --- |
| ![Portfolio growth and deposits](doc/shots/Invest390.png) | ![Contribution room by account](doc/shots/Room390.png) | ![Spending by category](doc/shots/Spend390.png) |

## Track loans and net worth

In **Debts**, enter a loan, line of credit or mortgage. Use the statement balance, annual rate and payment dates to estimate payoff. A blank rate means unknown. Use zero for an interest-free loan.

Add cash and property in **Net worth**. Investments are included automatically. Enter the full property value so the mortgage is subtracted once. When recording a statement, use cash before the payment. Principal reduces both cash and debt. Interest and fees reduce net worth. Drawing on a line of credit increases both cash and debt. These records do not initiate payments or create spending entries.

### Try the read-only example

The demo includes a $300,000 mortgage, an $8,300 line of credit and a $12,000 car loan. In **Overview**, select a month to see the balance, principal, interest, fees and new borrowing. **Accounts** shows individual terms. **Activity** lists recorded statements, while **Schedule** estimates upcoming payments.

![Loan balances, principal, costs and new borrowing for the selected month](doc/shots/Debts1360.png)

| Accounts | Payment schedule | Net worth |
| --- | --- | --- |
| ![Car loan history with a dollar scale](doc/shots/DebtAccounts390.png) | ![Next payment split into principal and interest](doc/shots/DebtSchedule390.png) | ![Assets, mortgage equity and liabilities](doc/shots/NetWorth390.png) |

In **Payoff**, choose the 6% car loan. Increasing the monthly payment from $460 to $560 shortens the estimate from 29 payments to 23, saving $165.47 in interest. You can change this scenario without saving anything.

![Comparison of projected balances at two payment amounts](doc/shots/DebtPayoff1360.png)

## Explore the code

- [Calculation engine](crates/core) — Rust code for financial calculations.
- [API](crates/server) — Rust server backed by PostgreSQL.
- [Dashboard](frontend/src) — React and TypeScript.

## Get involved

Found a calculation that looks off? [Report a bug](https://github.com/hishamalward/CanadianPersonalFinance/issues/new?template=bug_report.yml) with the year, invented numbers and the result you expected. Keep personal statements, screenshots of real accounts and credentials out of issues and pull requests.

[Contributing](CONTRIBUTING.md) · [Report a security issue privately](SECURITY.md) · [MIT license](LICENSE)
