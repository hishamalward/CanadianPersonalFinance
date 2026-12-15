# Maple Stash

Keep calculations in crates/core and authenticated handlers in crates/server. Use integer cents for money.
Keep all user queries scoped by user ID and require AuthUser for protected handlers. The demo is read-only.
Test data must be invented. Never check in exports, private configuration or personal screenshots.

Use a branch and pull request. Build with npm --prefix frontend run build before pushing frontend changes.
CI runs the Rust tests, real PostgreSQL, browser checks and backup restore in isolation.
On the maintainer's Mac, do not install Rust, start the application or database, or run migrations or tests locally.
Use only disposable databases in CI. Never use an existing database URL for tests.
Keep existing migrations immutable. Add migrations for schema changes. Update tax-year assumptions and tests together.
Deploy only with explicit authorization from a verified main commit.
