CREATE TABLE users (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    google_sub   TEXT UNIQUE,              -- NULL only for the demo user
    email        TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    is_demo      BOOLEAN NOT NULL DEFAULT FALSE,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Only the SHA-256 of the session token is stored; a database leak yields no usable cookies.
CREATE TABLE sessions (
    token_hash TEXT PRIMARY KEY,
    user_id    BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX sessions_expires_at ON sessions (expires_at);

INSERT INTO users (email, display_name, is_demo) VALUES ('demo@maple-stash.invalid', 'Demo', TRUE);
