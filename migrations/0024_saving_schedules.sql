-- Versioned goals are independent of the tax projection and the transaction ledger.
CREATE TABLE saving_schedules (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    year INTEGER NOT NULL,
    saved_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    settings TEXT NOT NULL,
    paydays TEXT NOT NULL
);
CREATE INDEX saving_schedules_latest ON saving_schedules(user_id,year,id DESC);
