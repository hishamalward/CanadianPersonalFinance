-- Default existing Questrade/transfer rows stuck in 'review' to normal contributions ('cash'),
-- matching the rule that transfers count normally unless the user ticks exclusion.
UPDATE transactions
SET room_treatment = 'cash'
WHERE room_treatment = 'review';
