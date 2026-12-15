-- Things outside the ledger that count toward net worth: a chequing balance, a pension, a car, a loan.
CREATE TABLE balances (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id      BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    kind         TEXT NOT NULL CHECK (kind IN ('ASSET','DEBT')),
    amount_cents BIGINT NOT NULL CHECK (amount_cents >= 0),
    updated_on   DATE NOT NULL DEFAULT CURRENT_DATE,
    UNIQUE (user_id, name)
);

-- ── Sample data for the read-only demo account (invented figures) ────────────

INSERT INTO balances (user_id, name, kind, amount_cents)
SELECT u.id, b.name, b.kind, b.cents FROM users u, (VALUES ('Chequing', 'ASSET', 420000), ('Emergency savings', 'ASSET', 900000), ('Workplace pension', 'ASSET', 1850000), ('Credit card', 'DEBT', 86000)) AS b(name, kind, cents)
WHERE u.is_demo;

-- Twelve more months of investing, November 2025 to October 2026, with slightly larger deposits.
WITH demo AS (SELECT id FROM users WHERE is_demo),
     acct AS (SELECT a.id, a.kind FROM accounts a JOIN demo d ON d.id = a.user_id),
     months AS (SELECT i, (DATE '2024-01-01' + make_interval(months => i))::date AS first FROM generate_series(22, 33) AS i),
     rows(kind_of_account, date, kind, symbol, units, price, amount_cents, currency) AS (
        SELECT 'TFSA', first + 1, 'DEPOSIT', NULL, NULL::numeric, NULL::numeric, 60000::bigint, 'CAD' FROM months
        UNION ALL SELECT 'TFSA', first + 3, 'BUY', 'XEQT.TO', 16, 28 + 0.30 * i, -(16 * (2800 + 30 * i))::bigint, 'CAD' FROM months
        UNION ALL SELECT 'RRSP', first + 14, 'DEPOSIT', NULL, NULL, NULL, 110000, 'CAD' FROM months
        UNION ALL SELECT 'RRSP', first + 15, 'BUY', 'VFV.TO', 6, 105 + 2.5 * i, -(6 * (10500 + 250 * i))::bigint, 'CAD' FROM months
        UNION ALL SELECT 'RRSP', first + 27, 'DIVIDEND', 'VFV.TO', NULL, NULL, (900 + 250 * i)::bigint, 'CAD' FROM months WHERE i % 3 = 2
        UNION ALL SELECT 'FHSA', first + 9, 'DEPOSIT', NULL, NULL, NULL, 800000, 'CAD' FROM months WHERE i % 12 = 0
        UNION ALL SELECT 'FHSA', first + 10, 'BUY', 'VCN.TO', 100, 44 + 0.5 * i, -(100 * (4400 + 50 * i))::bigint, 'CAD' FROM months WHERE i % 12 = 0
        UNION ALL SELECT 'FHSA', first + 10, 'BUY', 'ZMMK.TO', 60, 50, -300000, 'CAD' FROM months WHERE i % 12 = 0
        -- One taxable sale, so the Tax view has something to show
        UNION ALL SELECT 'NON_REG', DATE '2026-03-10', 'SELL', 'SMH', 4, 380, 152000, 'USD'
     )
INSERT INTO transactions (user_id, account_id, date, kind, symbol, units, price, amount_cents, currency, notes, source)
SELECT (SELECT id FROM demo), acct.id, r.date, r.kind, r.symbol, r.units, r.price, r.amount_cents, r.currency, 'Sample data', 'demo'
FROM rows r JOIN acct ON acct.kind = r.kind_of_account;

INSERT INTO categories (user_id, name, kind, budget_cents)
SELECT u.id, c.name, c.kind, c.budget FROM users u, (VALUES
    ('Groceries', 'EXPENSE', 55000), ('Dining', 'EXPENSE', 20000), ('Food delivery', 'EXPENSE', NULL), ('Transport', 'EXPENSE', 16000), ('Housing and bills', 'EXPENSE', NULL),
    ('Health', 'EXPENSE', NULL), ('Fitness', 'EXPENSE', NULL), ('Shopping', 'EXPENSE', 15000), ('Entertainment', 'EXPENSE', NULL), ('Subscriptions', 'EXPENSE', 4000),
    ('Pets', 'EXPENSE', NULL), ('Education', 'EXPENSE', NULL), ('Personal care', 'EXPENSE', NULL), ('Travel', 'EXPENSE', NULL), ('Other', 'EXPENSE', NULL),
    ('Income', 'INCOME', NULL), ('Transfers', 'TRANSFER', NULL)) AS c(name, kind, budget)
WHERE u.is_demo;

-- Fourteen months of everyday spending, September 2025 to October 2026. `wobble` varies the amounts a little.
WITH demo AS (SELECT id FROM users WHERE is_demo),
     months AS (SELECT m, (DATE '2025-09-01' + make_interval(months => m))::date AS first FROM generate_series(0, 13) AS m),
     template(day, description, cents, wobble, category) AS (VALUES
        (0,  'RENT PAYMENT',            -185000, 0,    'Housing and bills'),
        (14, 'PAYROLL ACME CORP',        245000, 0,    'Income'),
        (27, 'PAYROLL ACME CORP',        245000, 0,    'Income'),
        (15, 'TRANSFER TO INVESTMENTS', -150000, 0,    'Transfers'),
        (2,  'METRO #212',                -9200, 900,  'Groceries'),
        (9,  'FARM BOY #18',             -11800, 700,  'Groceries'),
        (16, 'COSTCO WHOLESALE',         -16400, 1500, 'Groceries'),
        (23, 'METRO #212',                -8700, 800,  'Groceries'),
        (5,  'PIZZERIA LIBRETTO',         -4800, 600,  'Dining'),
        (12, 'TIM HORTONS #4410',          -960, 90,   'Dining'),
        (19, 'RAMEN ISSHIN',              -3900, 500,  'Dining'),
        (21, 'UBER EATS',                 -3400, 700,  'Food delivery'),
        (3,  'PRESTO AUTOLOAD',           -8000, 0,    'Transport'),
        (17, 'UBER TRIP',                 -2300, 600,  'Transport'),
        (6,  'NETFLIX.COM',               -2099, 0,    'Subscriptions'),
        (6,  'SPOTIFY',                   -1299, 0,    'Subscriptions'),
        (1,  'GOODLIFE FITNESS',          -5999, 0,    'Fitness'),
        (10, 'ROGERS WIRELESS',           -7500, 0,    'Housing and bills'),
        (20, 'AMAZON.CA',                 -6200, 2400, 'Shopping'),
        (24, 'SHOPPERS DRUG MART #804',   -2800, 500,  'Health'),
        (25, 'CINEPLEX ODEON',            -3100, 0,    'Entertainment'),
        (13, 'CORNER STORE 77',           -1400, 300,  NULL))
INSERT INTO spend_txns (user_id, date, description, amount_cents, category_id, source, fingerprint)
SELECT d.id, m.first + t.day, t.description, t.cents - t.wobble * ((m.m * 7 + t.day) % 5), c.id, 'demo', 'demo-' || m.m || '-' || t.day || '-' || t.description
FROM demo d CROSS JOIN months m CROSS JOIN template t LEFT JOIN categories c ON c.user_id = d.id AND c.name = t.category;
