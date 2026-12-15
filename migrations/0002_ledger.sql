CREATE TABLE accounts (
    id          BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id     BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('TFSA','RRSP','FHSA','DCPP','NON_REG','CHEQUING','SAVINGS','CREDIT','CASH')),
    external_id TEXT,                      -- e.g. the Questrade account number
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (user_id, name)
);
CREATE UNIQUE INDEX accounts_external ON accounts (user_id, external_id) WHERE external_id IS NOT NULL;

-- Securities and market data are shared by all users; they hold nothing personal.
CREATE TABLE securities (
    symbol        TEXT PRIMARY KEY,        -- Yahoo style, e.g. VFV.TO
    name          TEXT NOT NULL,
    currency      TEXT NOT NULL DEFAULT 'CAD' CHECK (currency IN ('CAD','USD')),
    is_cash_equiv BOOLEAN NOT NULL DEFAULT FALSE,
    priced        BOOLEAN NOT NULL DEFAULT TRUE   -- FALSE when no market feed exists (pension funds)
);
INSERT INTO securities (symbol, name, is_cash_equiv) VALUES
    ('ZMMK.TO', 'BMO Money Market Fund ETF', TRUE),
    ('ZMUT.TO', 'ZMUT.TO', TRUE),
    ('CSAV.TO', 'CI High Interest Savings ETF', TRUE),
    ('HSAV.TO', 'Global X Cash Maximizer ETF', TRUE),
    ('PSA.TO',  'Purpose High Interest Savings Fund', TRUE),
    ('CASH.TO', 'Global X High Interest Savings ETF', TRUE);

CREATE TABLE transactions (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id      BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    account_id   BIGINT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    date         DATE NOT NULL,
    kind         TEXT NOT NULL CHECK (kind IN ('DEPOSIT','WITHDRAWAL','BUY','SELL','DIVIDEND','FEE')),
    symbol       TEXT REFERENCES securities(symbol),
    units        NUMERIC(24,8),
    price        NUMERIC(24,8),            -- per unit, in `currency`
    amount_cents BIGINT NOT NULL,          -- signed cash effect on the account, in `currency`
    currency     TEXT NOT NULL DEFAULT 'CAD' CHECK (currency IN ('CAD','USD')),
    notes        TEXT NOT NULL DEFAULT '',
    source       TEXT NOT NULL DEFAULT 'manual',
    fingerprint  TEXT,                     -- set on synced rows; used to skip duplicates
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX transactions_user_date ON transactions (user_id, date, id);
CREATE INDEX transactions_fingerprint ON transactions (account_id, fingerprint) WHERE fingerprint IS NOT NULL;

CREATE TABLE prices (
    symbol TEXT NOT NULL REFERENCES securities(symbol) ON DELETE CASCADE,
    date   DATE NOT NULL,
    close  NUMERIC(24,8) NOT NULL,         -- raw close in the security's currency
    PRIMARY KEY (symbol, date)
);

CREATE TABLE fx_rates (
    date    DATE PRIMARY KEY,
    usd_cad NUMERIC(12,6) NOT NULL         -- Bank of Canada daily rate
);

-- The only credential the app stores. Encrypted with a key that lives outside the database.
CREATE TABLE questrade_connections (
    user_id           BIGINT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    refresh_token_enc BYTEA NOT NULL,
    last_sync         DATE,
    last_error        TEXT,
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);
