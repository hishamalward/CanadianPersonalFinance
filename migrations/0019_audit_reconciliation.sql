ALTER TABLE room_settings ADD COLUMN fhsa_last_year INTEGER;
ALTER TABLE spend_txns ADD COLUMN import_account TEXT;

ALTER TABLE accounts DROP CONSTRAINT accounts_kind_check,
  ADD CHECK (kind IN ('TFSA','RRSP','FHSA','DCPP','NON_REG','CHEQUING','SAVINGS','CREDIT','CASH','RESP','REGISTERED','REVIEW'));
UPDATE accounts SET kind = CASE
  WHEN upper(name) ~ '\m(F?RESP|INDRESP|FAMRESP)\M' THEN 'RESP'
  WHEN upper(name) ~ '\m(LIRA|LRSP|LIF|LRIF|RRIF|RIF|RLIF|RLSP|RDSP|PRIF)\M' THEN 'REGISTERED'
  WHEN upper(name) ~ '^QUESTRADE (INDIVIDUAL|JOINT|MARGIN|CASH|INDIVIDUAL MARGIN|INDIVIDUAL CASH) [^ ]+$' THEN 'NON_REG'
  ELSE 'REVIEW' END
WHERE external_id IS NOT NULL AND kind='NON_REG';

ALTER TABLE transactions ADD COLUMN treatment_confirmed BOOLEAN NOT NULL DEFAULT FALSE,
  ADD COLUMN matched_manual_treatment TEXT;
-- Older imports did not retain the broker activity type. Reclassify these from a statement or reimport.
UPDATE transactions t SET room_treatment='review' FROM accounts a
WHERE t.account_id=a.id AND a.kind IN ('TFSA','FHSA','RRSP') AND t.source='questrade'
  AND t.kind IN ('DEPOSIT','WITHDRAWAL') AND t.room_treatment='cash'
  AND t.created_at < (SELECT installed_on FROM _sqlx_migrations WHERE version=18);

CREATE TABLE market_history (feed TEXT PRIMARY KEY, since DATE NOT NULL);

ALTER TABLE questrade_connections ADD COLUMN last_warning TEXT;
