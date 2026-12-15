ALTER TABLE room_settings ADD COLUMN history_start INTEGER;
ALTER TABLE accounts ADD COLUMN hide_when_empty BOOLEAN NOT NULL DEFAULT FALSE;

-- New activity always makes an account visible, even during a concurrent sync.
CREATE VIEW visible_accounts AS
SELECT a.id, a.user_id, a.name, a.kind FROM accounts a
WHERE NOT a.hide_when_empty OR EXISTS (
    SELECT 1 FROM transactions t WHERE t.user_id=a.user_id AND t.account_id=a.id
);
