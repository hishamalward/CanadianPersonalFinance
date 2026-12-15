CREATE TABLE category_groups (
    id         BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id    BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    kind       TEXT NOT NULL DEFAULT 'EXPENSE' CHECK (kind IN ('EXPENSE','ALLOCATION','INCOME','TRANSFER')),
    color      TEXT NOT NULL DEFAULT '#6a3fd0',
    sort_order INT NOT NULL DEFAULT 0,
    UNIQUE (user_id, name)
);

ALTER TABLE categories
    DROP CONSTRAINT IF EXISTS categories_kind_check,
    ADD CONSTRAINT categories_kind_check CHECK (kind IN ('EXPENSE','ALLOCATION','INCOME','TRANSFER')),
    ADD COLUMN group_id BIGINT REFERENCES category_groups(id) ON DELETE SET NULL,
    ADD COLUMN basis TEXT NOT NULL DEFAULT 'MONTHLY' CHECK (basis IN ('MONTHLY','PAYCHEQUE')),
    ADD COLUMN sort_order INT NOT NULL DEFAULT 0;

CREATE TABLE category_redirects (
    user_id     BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    from_name   TEXT NOT NULL,
    category_id BIGINT NOT NULL REFERENCES categories(id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, from_name)
);

ALTER TABLE spend_txns
    ADD COLUMN detail TEXT NOT NULL DEFAULT '',
    ADD COLUMN txn_type TEXT NOT NULL DEFAULT '';

CREATE TABLE spend_payroll (
    user_id      BIGINT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    frequency    TEXT NOT NULL DEFAULT 'biweekly' CHECK (frequency IN ('weekly','biweekly','semimonthly','monthly')),
    amount_cents BIGINT NOT NULL DEFAULT 0 CHECK (amount_cents >= 0),
    anchor_date  DATE NOT NULL DEFAULT '2026-12-04',
    first_day    INT NOT NULL DEFAULT 15 CHECK (first_day BETWEEN 1 AND 27),
    second_day   INT NOT NULL DEFAULT 31 CHECK (second_day BETWEEN 2 AND 31)
);

CREATE TABLE spend_extra_income (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id      BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    date         DATE NOT NULL,
    label        TEXT NOT NULL,
    amount_cents BIGINT NOT NULL CHECK (amount_cents > 0)
);
CREATE INDEX spend_extra_income_user_date ON spend_extra_income (user_id, date);

-- Backfill groups and the Investments allocation category for users that already have categories (including demo).
WITH owners AS (SELECT DISTINCT user_id FROM categories)
INSERT INTO category_groups (user_id, name, kind, color, sort_order)
SELECT o.user_id, g.name, g.kind, g.color, g.sort_order
FROM owners o
CROSS JOIN (VALUES
    ('Essential living', 'EXPENSE', '#2563eb', 1),
    ('Lifestyle', 'EXPENSE', '#6a3fd0', 2),
    ('Travel', 'EXPENSE', '#0d9488', 3),
    ('Investments & savings', 'ALLOCATION', '#0c7d47', 4),
    ('Income', 'INCOME', '#0c7d47', 5),
    ('Transfers', 'TRANSFER', '#64748b', 6)
) AS g(name, kind, color, sort_order)
ON CONFLICT (user_id, name) DO NOTHING;

WITH owners AS (SELECT DISTINCT user_id FROM categories)
INSERT INTO categories (user_id, name, kind, group_id, sort_order)
SELECT o.user_id, 'Investments', 'ALLOCATION', cg.id, 1
FROM owners o
JOIN category_groups cg ON cg.user_id = o.user_id AND cg.name = 'Investments & savings'
ON CONFLICT (user_id, name) DO NOTHING;

UPDATE categories c
SET group_id = cg.id
FROM category_groups cg
WHERE c.user_id = cg.user_id AND c.group_id IS NULL AND cg.name = CASE
    WHEN c.name IN ('Groceries', 'Housing and bills', 'Transport', 'Health') THEN 'Essential living'
    WHEN c.name = 'Travel' THEN 'Travel'
    WHEN c.kind = 'ALLOCATION' THEN 'Investments & savings'
    WHEN c.kind = 'INCOME' THEN 'Income'
    WHEN c.kind = 'TRANSFER' THEN 'Transfers'
    ELSE 'Lifestyle'
END;
