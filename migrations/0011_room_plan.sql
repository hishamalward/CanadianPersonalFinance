-- Planning inputs for the Room screen. An empty province means "use the single tax rate typed in".
ALTER TABLE room_settings
    ADD COLUMN province            TEXT   NOT NULL DEFAULT '',
    ADD COLUMN pay_periods         INT    NOT NULL DEFAULT 26 CHECK (pay_periods BETWEEN 1 AND 52),
    ADD COLUMN plan_per_pay_cents  BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN fill_order          TEXT   NOT NULL DEFAULT 'FHSA,RRSP,TFSA';

-- The demo plans too: Ontario brackets and $600 a paycheque.
UPDATE room_settings SET province = 'ON', plan_per_pay_cents = 60000 WHERE user_id IN (SELECT id FROM users WHERE is_demo);
