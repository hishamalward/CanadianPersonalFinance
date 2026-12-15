-- Sample data for the read-only demo account. Invented figures; real symbols so live prices apply.
INSERT INTO securities (symbol, name, currency) VALUES
    ('XEQT.TO', 'XEQT.TO', 'CAD'), ('VFV.TO', 'VFV.TO', 'CAD'), ('VCN.TO', 'VCN.TO', 'CAD'), ('SMH', 'SMH', 'USD')
ON CONFLICT (symbol) DO NOTHING;

INSERT INTO accounts (user_id, name, kind)
SELECT u.id, a.name, a.kind FROM users u, (VALUES ('TFSA', 'TFSA'), ('RRSP', 'RRSP'), ('FHSA', 'FHSA'), ('Non-registered', 'NON_REG')) AS a(name, kind)
WHERE u.is_demo;

-- 22 months of regular saving, January 2024 to October 2025.
WITH demo AS (SELECT id FROM users WHERE is_demo),
     acct AS (SELECT a.id, a.kind FROM accounts a JOIN demo d ON d.id = a.user_id),
     months AS (SELECT i, (DATE '2024-01-01' + make_interval(months => i))::date AS first FROM generate_series(0, 21) AS i),
     rows(kind_of_account, date, kind, symbol, units, price, amount_cents, currency) AS (
        -- TFSA: $500 a month into an all-equity fund
        SELECT 'TFSA', first + 1, 'DEPOSIT', NULL, NULL::numeric, NULL::numeric, 50000::bigint, 'CAD' FROM months
        UNION ALL SELECT 'TFSA', first + 3, 'BUY', 'XEQT.TO', 16, 28 + 0.30 * i, -(16 * (2800 + 30 * i))::bigint, 'CAD' FROM months
        -- RRSP: $800 a month into an S&P 500 fund, with quarterly dividends
        UNION ALL SELECT 'RRSP', first + 14, 'DEPOSIT', NULL, NULL, NULL, 80000, 'CAD' FROM months
        UNION ALL SELECT 'RRSP', first + 15, 'BUY', 'VFV.TO', 6, 105 + 2.5 * i, -(6 * (10500 + 250 * i))::bigint, 'CAD' FROM months
        UNION ALL SELECT 'RRSP', first + 27, 'DIVIDEND', 'VFV.TO', NULL, NULL, (900 + 250 * i)::bigint, 'CAD' FROM months WHERE i % 3 = 2
        -- FHSA: the full $8,000 each January, split between Canadian equity and a money market fund
        UNION ALL SELECT 'FHSA', first + 9, 'DEPOSIT', NULL, NULL, NULL, 800000, 'CAD' FROM months WHERE i % 12 = 0
        UNION ALL SELECT 'FHSA', first + 10, 'BUY', 'VCN.TO', 100, 44 + 0.5 * i, -(100 * (4400 + 50 * i))::bigint, 'CAD' FROM months WHERE i % 12 = 0
        UNION ALL SELECT 'FHSA', first + 10, 'BUY', 'ZMMK.TO', 60, 50, -300000, 'CAD' FROM months WHERE i % 12 = 0
        -- Non-registered: one US-dollar purchase
        UNION ALL SELECT 'NON_REG', DATE '2024-03-04', 'DEPOSIT', NULL, NULL, NULL, 300000, 'USD'
        UNION ALL SELECT 'NON_REG', DATE '2024-03-05', 'BUY', 'SMH', 10, 215, -215000, 'USD'
     )
INSERT INTO transactions (user_id, account_id, date, kind, symbol, units, price, amount_cents, currency, notes, source)
SELECT (SELECT id FROM demo), acct.id, r.date, r.kind, r.symbol, r.units, r.price, r.amount_cents, r.currency, 'Sample data', 'demo'
FROM rows r JOIN acct ON acct.kind = r.kind_of_account;
