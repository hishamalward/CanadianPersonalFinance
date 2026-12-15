-- When the TFSA and FHSA began. With a year set, room is counted from every deposit on record
-- instead of the figure typed for the starting year, so earlier years are part of the math.
ALTER TABLE room_settings
    ADD COLUMN tfsa_since INT,
    ADD COLUMN fhsa_since INT,
    ADD COLUMN tfsa_before_cents BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN fhsa_before_cents BIGINT NOT NULL DEFAULT 0;
