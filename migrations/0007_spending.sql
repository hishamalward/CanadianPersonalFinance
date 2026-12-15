CREATE TABLE categories (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id      BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    kind         TEXT NOT NULL DEFAULT 'EXPENSE' CHECK (kind IN ('EXPENSE','INCOME','TRANSFER')),
    budget_cents BIGINT,                   -- monthly; NULL means no budget
    UNIQUE (user_id, name)
);

-- "Descriptions that contain this keyword go in this category", learned when the user re-labels a transaction.
CREATE TABLE category_rules (
    id          BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id     BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    keyword     TEXT NOT NULL,
    category_id BIGINT NOT NULL REFERENCES categories(id) ON DELETE CASCADE,
    UNIQUE (user_id, keyword)
);

CREATE TABLE spend_txns (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id      BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    date         DATE NOT NULL,
    description  TEXT NOT NULL,
    amount_cents BIGINT NOT NULL,          -- negative is money out
    category_id  BIGINT REFERENCES categories(id) ON DELETE SET NULL,
    source       TEXT NOT NULL DEFAULT 'manual',
    fingerprint  TEXT NOT NULL,            -- used to skip rows already imported
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX spend_txns_user_date ON spend_txns (user_id, date);
