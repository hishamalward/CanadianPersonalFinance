ALTER TABLE transactions ADD COLUMN room_treatment TEXT NOT NULL DEFAULT 'cash'
    CHECK (room_treatment IN ('cash','direct','review','rrsp_to_fhsa'));
ALTER TABLE transactions ADD COLUMN matched_broker_notes TEXT,
    ADD COLUMN matched_broker_treatment TEXT;
