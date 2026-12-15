# Maple Stash

A personal finance dashboard for Canadians. Follow investments and spending alongside your TFSA, FHSA and RRSP contribution plans.

- Compare scheduled deposits with actual contributions and explore estimated refunds.
- Import brokerage activity and bank statements, then review positions, cash flow and budgets.
- Track net worth, portfolio performance, dividends and exposure through funds.

The React and TypeScript interface uses a Rust API backed by PostgreSQL. The calculation engine lives in `crates/core`, separate from storage and the web server.
