# Maple Stash

A personal finance dashboard for Canadians. Follow investments and spending alongside your TFSA, FHSA and RRSP contribution plans.

**[Open Maple Stash](https://maple-stash-81460710118.us-east5.run.app/)** and select **Try the demo** to explore a read-only account with fictional data. No sign-up required.

- Compare scheduled deposits with actual contributions and explore estimated refunds.
- Import brokerage activity and bank statements, then review positions, cash flow and budgets.
- Track net worth, portfolio performance, dividends and exposure through funds.

The React and TypeScript interface uses a Rust API backed by PostgreSQL. The calculation engine lives in `crates/core`, separate from storage and the web server.

## Screenshots

These screenshots show the demo account.

![Maple Stash dashboard showing contributions, expenses, investments and next payday](doc/shots/dashboard.png)

| Contributions | Investments | Expenses |
| --- | --- | --- |
| ![Contribution room by account](doc/shots/Room390.png) | ![Portfolio growth and deposits](doc/shots/Invest390.png) | ![Monthly cash flow by group](doc/shots/Spend390.png) |
