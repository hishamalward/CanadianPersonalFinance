-- Marks an RRSP deposit as paid by the employer: it uses room but earns no tax refund.
ALTER TABLE transactions ADD COLUMN employer BOOLEAN NOT NULL DEFAULT FALSE;

-- Room at the start of base_year (read off the user's CRA account), plus default assumptions.
CREATE TABLE room_settings (
    user_id             BIGINT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    base_year           INT NOT NULL,
    tfsa_cents          BIGINT NOT NULL DEFAULT 0,
    fhsa_yearly_cents   BIGINT NOT NULL DEFAULT 0,
    fhsa_lifetime_cents BIGINT NOT NULL DEFAULT 0,
    rrsp_cents          BIGINT NOT NULL DEFAULT 0,
    gross_income_cents  BIGINT NOT NULL DEFAULT 0,
    marginal_tax_rate   NUMERIC(6,4) NOT NULL DEFAULT 0,
    employer_dcpp_cents BIGINT NOT NULL DEFAULT 0
);

-- Per-year changes to the assumptions. NULL means "use the default".
CREATE TABLE room_overrides (
    user_id             BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    year                INT NOT NULL,
    gross_income_cents  BIGINT,
    marginal_tax_rate   NUMERIC(6,4),
    new_tfsa_cents      BIGINT,
    fhsa_limit_cents    BIGINT,
    rrsp_cap_cents      BIGINT,
    employer_dcpp_cents BIGINT,
    PRIMARY KEY (user_id, year)
);

INSERT INTO room_settings (user_id, base_year, tfsa_cents, fhsa_yearly_cents, fhsa_lifetime_cents, rrsp_cents, gross_income_cents, marginal_tax_rate)
SELECT id, 2024, 2500000, 800000, 4000000, 3000000, 9500000, 0.3148 FROM users WHERE is_demo;
