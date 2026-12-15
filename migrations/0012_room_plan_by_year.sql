-- The plan the old tracker kept: a yearly bonus that goes to the RRSP, last year's refund going into the TFSA,
-- and a different paycheque plan in some years. NULL in an override means "use the default".
ALTER TABLE room_settings
    ADD COLUMN annual_bonus_cents BIGINT  NOT NULL DEFAULT 0,
    ADD COLUMN refund_to_tfsa     BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE room_overrides
    ADD COLUMN pay_periods        INT CHECK (pay_periods BETWEEN 1 AND 52),
    ADD COLUMN plan_per_pay_cents BIGINT,
    ADD COLUMN annual_bonus_cents BIGINT;
