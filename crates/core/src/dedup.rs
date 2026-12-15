//! Duplicate detection for synced activity that carries no unique ID.
//! Questrade's activity feed has none, so rows are matched by fingerprint and counted:
//! two real same-day, same-amount deposits both survive, while a re-synced copy is skipped.

use std::collections::HashMap;
use std::hash::Hash;

/// Returns the incoming items that are not already stored.
/// `existing` maps a fingerprint to how many stored rows carry it.
pub fn new_only<F: Hash + Eq + Clone, T>(existing: &HashMap<F, i64>, incoming: Vec<(F, T)>) -> Vec<(F, T)> {
    let mut seen: HashMap<F, i64> = HashMap::new();
    incoming
        .into_iter()
        .filter(|(fp, _)| {
            let n = seen.entry(fp.clone()).or_insert(0);
            *n += 1;
            *n > existing.get(fp).copied().unwrap_or(0)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_real_repeats_and_skips_resynced_copies() {
        let two_deposits = vec![("dep-500", 1), ("dep-500", 2), ("buy", 3)];

        // First sync: nothing stored, both identical deposits are real.
        let fresh = new_only(&HashMap::new(), two_deposits.clone());
        assert_eq!(fresh.len(), 3);

        // Second sync of the same window: everything is already stored.
        let stored = HashMap::from([("dep-500", 2), ("buy", 1)]);
        assert!(new_only(&stored, two_deposits.clone()).is_empty());

        // A third identical deposit appears later: only that one is new.
        let mut three = two_deposits;
        three.push(("dep-500", 4));
        let added = new_only(&stored, three);
        assert_eq!(added.into_iter().map(|(_, id)| id).collect::<Vec<_>>(), vec![4]);
    }
}
