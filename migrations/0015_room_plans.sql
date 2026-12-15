-- Saved contribution plans (jobs, deposits, claims, growth), one of them marked as the user's own plan.
-- The plan is the JSON form of `stash_core::plan::Scenario`. Until a user saves one, a starting plan is built from room_settings.
CREATE TABLE room_plans (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    plan TEXT NOT NULL,
    is_current BOOLEAN NOT NULL DEFAULT false,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX room_plans_user ON room_plans (user_id);
CREATE UNIQUE INDEX room_plans_current ON room_plans (user_id) WHERE is_current;
