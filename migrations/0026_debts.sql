-- Keep the existing balance id and amount as the single source for goals and net worth.
ALTER TABLE balances
    ADD COLUMN asset_type TEXT CHECK (asset_type IS NULL OR kind = 'ASSET' AND asset_type IN ('Cash','Property','Other')),
    ADD COLUMN terms JSONB CHECK (terms IS NULL OR kind = 'DEBT' AND jsonb_typeof(terms) = 'object'),
    ADD COLUMN opened DATE,
    ADD COLUMN revision BIGINT NOT NULL DEFAULT 0;

CREATE TABLE debt_activity (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    balance_id BIGINT NOT NULL REFERENCES balances(id) ON DELETE CASCADE,
    cash_id BIGINT REFERENCES balances(id) ON DELETE SET NULL,
    posted DATE NOT NULL,
    paid BIGINT NOT NULL CHECK (paid >= 0),
    interest BIGINT NOT NULL CHECK (interest >= 0),
    fees BIGINT NOT NULL CHECK (fees >= 0),
    draw BIGINT NOT NULL CHECK (draw >= 0),
    closing BIGINT NOT NULL CHECK (closing >= 0),
    previous_date DATE NOT NULL,
    previous_due DATE,
    previous_cash_date DATE,
    debt_revision BIGINT,
    cash_revision BIGINT,
    CHECK (paid >= interest + fees AND paid + draw > 0)
);
CREATE INDEX debt_activity_account ON debt_activity(user_id, balance_id, id);

-- Fictional statements only for the read-only demo. No assumptions about existing users.
UPDATE balances SET asset_type='Cash' WHERE name='Chequing' AND kind='ASSET'
    AND user_id IN (SELECT id FROM users WHERE is_demo);
INSERT INTO balances (user_id, name, kind, amount_cents, asset_type)
SELECT id,'Home','ASSET',51000000,'Property' FROM users WHERE is_demo;

WITH sample(name,category,balance,initial,rate,payment,basis) AS (VALUES
    ('Home mortgage','Mortgage',30000000,36000000,4.75,186000,2),
    ('Renovation line','Line of credit',830000,2000000,7.50,30000,365),
    ('Car loan','Loan',1200000,2400000,6.00,46000,0)
), dates AS (SELECT date_trunc('month', (now() AT TIME ZONE 'America/Toronto'))::date AS first_day)
INSERT INTO balances (user_id,name,kind,amount_cents,updated_on,opened,terms)
SELECT u.id,s.name,'DEBT',balance,first_day,(first_day-interval '6 months')::date,
    jsonb_build_object('category',category,'initial',initial,'rate',rate,'payment',payment,
        'basis',basis,'variable',basis=365,'frequency',12,'due',(first_day+interval '1 month')::date,
        'term',CASE WHEN basis=2 THEN (first_day+interval '2 years')::date END)
FROM users u CROSS JOIN sample s CROSS JOIN dates WHERE u.is_demo;

WITH entries AS (
    SELECT b.*, n, (b.terms->>'payment')::bigint AS payment,
        (CASE b.name WHEN 'Car loan' THEN ARRAY[6199,6397,6594,6790,6985,7179]
            WHEN 'Renovation line' THEN ARRAY[5342,5495,5181,5335,5488,5641]
            ELSE ARRAY[117859,118125,118390,118654,118917,119179] END)[n+1] AS cost,
        CASE WHEN b.name='Renovation line' AND n=2 THEN 75000 ELSE 0 END AS borrowed
    FROM balances b JOIN users u ON u.id=b.user_id CROSS JOIN generate_series(0,5) n
    WHERE u.is_demo AND b.terms IS NOT NULL
)
INSERT INTO debt_activity (user_id,balance_id,posted,paid,interest,fees,draw,closing,previous_date)
SELECT user_id,id,(updated_on-make_interval(months=>n))::date,payment,cost,0,borrowed,
    amount_cents+COALESCE(sum(payment-cost-borrowed) OVER
        (PARTITION BY id ORDER BY n ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING),0),
    (updated_on-make_interval(months=>n+1))::date
FROM entries ORDER BY n DESC;

INSERT INTO balance_history(user_id,date,net_cents)
SELECT b.user_id,(now() AT TIME ZONE 'America/Toronto')::date,
    sum(CASE WHEN kind='ASSET' THEN amount_cents ELSE -amount_cents END)::bigint
FROM balances b JOIN users u ON b.user_id=u.id WHERE u.is_demo GROUP BY b.user_id
ON CONFLICT (user_id,date) DO UPDATE SET net_cents=EXCLUDED.net_cents;
