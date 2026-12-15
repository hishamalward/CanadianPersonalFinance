-- The year planner: the employer's own RRSP deposit as a share of income (it lands the next January),
-- how room is kept for it, and whether the bonus reaches the RRSP straight from payroll, untaxed.
ALTER TABLE room_settings
    ADD COLUMN employer_rrsp_pct NUMERIC(6,4) NOT NULL DEFAULT 0 CHECK (employer_rrsp_pct BETWEEN 0 AND 1),
    ADD COLUMN rrsp_reserve      TEXT    NOT NULL DEFAULT 'deduct' CHECK (rrsp_reserve IN ('deduct', 'next')),
    ADD COLUMN bonus_at_source   BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE room_overrides
    ADD COLUMN employer_rrsp_pct NUMERIC(6,4) CHECK (employer_rrsp_pct BETWEEN 0 AND 1);

-- The demo's employer adds 5% of income, so the planner has something to keep room for.
UPDATE room_settings SET employer_rrsp_pct = 0.05 WHERE user_id IN (SELECT id FROM users WHERE is_demo);
