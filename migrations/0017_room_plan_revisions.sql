CREATE TABLE room_plan_revisions (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    plan_id BIGINT NOT NULL REFERENCES room_plans(id) ON DELETE CASCADE,
    saved_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    plan TEXT NOT NULL,
    targets TEXT NOT NULL
);
CREATE INDEX room_plan_revisions_lookup ON room_plan_revisions(user_id, plan_id, id DESC);
