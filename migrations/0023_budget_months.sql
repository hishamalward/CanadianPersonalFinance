-- Existing categories are the baseline before the first dated change.
CREATE TABLE budget_months (
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    category_id BIGINT NOT NULL REFERENCES categories(id) ON DELETE CASCADE,
    effective DATE NOT NULL CHECK (EXTRACT(DAY FROM effective) = 1),
    budget_cents BIGINT CHECK (budget_cents BETWEEN 0 AND 1000000000),
    basis TEXT NOT NULL CHECK (basis IN ('MONTHLY','PAYCHEQUE')),
    PRIMARY KEY (user_id,category_id,effective)
);
