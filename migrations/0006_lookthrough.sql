-- What funds hold, shared by all users (public market data, nothing personal).
-- Keyed by the symbol as it is referenced: a user's security, or a holding listed by a fund.
CREATE TABLE profiles (
    symbol     TEXT PRIMARY KEY,
    kind       TEXT NOT NULL CHECK (kind IN ('FUND','STOCK','UNKNOWN')),
    name       TEXT NOT NULL,
    sector     TEXT,
    country    TEXT,
    fetched_on DATE NOT NULL
);
CREATE TABLE fund_holdings (
    fund   TEXT NOT NULL REFERENCES profiles(symbol) ON DELETE CASCADE,
    symbol TEXT NOT NULL,
    name   TEXT NOT NULL,
    weight NUMERIC(12,10) NOT NULL,        -- 0..1
    PRIMARY KEY (fund, symbol)
);
CREATE TABLE fund_sectors (
    fund   TEXT NOT NULL REFERENCES profiles(symbol) ON DELETE CASCADE,
    sector TEXT NOT NULL,
    weight NUMERIC(12,10) NOT NULL,
    PRIMARY KEY (fund, sector)
);
