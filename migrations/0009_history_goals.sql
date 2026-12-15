-- The net of hand-entered balances (assets less debts) on each day it changed, so net worth can be drawn through time.
-- Investments need no history table: their value on any day is replayed from the ledger.
CREATE TABLE balance_history (
    user_id   BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    date      DATE NOT NULL,
    net_cents BIGINT NOT NULL,
    PRIMARY KEY (user_id, date)
);

INSERT INTO balance_history (user_id, date, net_cents)
SELECT user_id, min(updated_on), sum(CASE kind WHEN 'ASSET' THEN amount_cents ELSE -amount_cents END)::bigint FROM balances GROUP BY user_id;

-- A savings target counted from chosen investment accounts and hand-entered balances.
-- Ids of accounts or balances deleted later are simply ignored when the goal is read.
CREATE TABLE goals (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id      BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    target_cents BIGINT NOT NULL CHECK (target_cents > 0),
    account_ids  BIGINT[] NOT NULL DEFAULT '{}',
    balance_ids  BIGINT[] NOT NULL DEFAULT '{}',
    UNIQUE (user_id, name)
);

INSERT INTO goals (user_id, name, target_cents, account_ids)
SELECT u.id, 'First home', 8000000, ARRAY(SELECT a.id FROM accounts a WHERE a.user_id = u.id AND a.kind IN ('TFSA', 'FHSA')) FROM users u WHERE u.is_demo;
