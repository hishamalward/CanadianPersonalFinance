-- Fund contents stored so far hold only each fund's ten largest holdings. Mark them stale so the next run reads the full lists.
UPDATE profiles SET fetched_on = DATE '2000-01-01' WHERE kind = 'FUND';
