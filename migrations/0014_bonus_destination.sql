-- Where the yearly bonus goes: one account, or through the accounts in the fill order. NULL in an override means "use the default".
ALTER TABLE room_settings
    ADD COLUMN bonus_to TEXT NOT NULL DEFAULT 'RRSP' CHECK (bonus_to IN ('RRSP', 'FHSA', 'TFSA', 'ORDER'));
ALTER TABLE room_overrides
    ADD COLUMN bonus_to TEXT CHECK (bonus_to IN ('RRSP', 'FHSA', 'TFSA', 'ORDER'));
