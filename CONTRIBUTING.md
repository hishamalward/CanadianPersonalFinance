# Contributing to CanadianPersonalFinance

A small example that reproduces a bug is a useful contribution. Documentation fixes and tests are welcome too.

## Report a problem

Use the [bug report form](https://github.com/hishamalward/CanadianPersonalFinance/issues/new?template=bug_report.yml). For a calculation, include the tax year, province if relevant, inputs and expected result. For example, with $4,000 of opening room and two $500 deposits, you would expect $3,000 remaining if nothing else changed.

Use invented data throughout. Recreate an import problem with a tiny fictional file. Never attach an edited bank export, a real spreadsheet, an account screenshot or a configuration file. Follow the [security policy](SECURITY.md) for vulnerabilities.

## Send a change

1. Create a branch in your fork. Keep the change focused on one problem.
2. Add a test for a calculation or bug fix. Keep money in integer cents and update tax-year assumptions together with their tests.
3. Use a fresh disposable PostgreSQL database for tests. The server runs migrations on startup. Never connect tests to a database you care about.
4. Run the relevant checks below. Open a pull request against main with the change, how you checked it and any remaining limitations.

| Change | Check |
| --- | --- |
| Rust | `cargo test --locked` with a disposable `DATABASE_URL` |
| Frontend | `npm --prefix frontend ci` then `npm --prefix frontend run build` |

The [CI workflow](.github/workflows/ci.yml) also runs browser, container and restore checks. Use fictional data for any screenshots.
