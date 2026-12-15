//! Tracking targets, in CAD cents. Saving a revision never changes past payday targets.
use chrono::{Datelike, Duration, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all="lowercase")]
pub enum Method { Priority, Proportional, Fixed }

#[derive(Serialize, Deserialize)]
pub struct Schedule {
    pub first: NaiveDate,
    pub method: Method,
    pub order: [usize; 3],
    pub cents: [i64; 3],
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Pay {
    pub date: NaiveDate,
    pub amounts: [i64; 3],
}

impl Schedule {
    pub fn distribute(&self, today: NaiveDate, previous: &[Pay]) -> Result<Vec<Pay>, &'static str> {
        let mut sorted = self.order;
        sorted.sort();
        if sorted != [0,1,2] || self.cents.iter().any(|n| !(0..=1_000_000_000).contains(n)) {
            return Err("Check the amounts and account order.");
        }
        let year = self.first.year();
        if year < today.year() || year > today.year()+40 { return Err("Choose a current or future year."); }
        let mut pays: Vec<Pay> = previous.iter().filter(|p| p.date <= today).cloned().collect();
        let mut remaining = self.cents;
        if self.method != Method::Fixed {
            for p in &pays {
                for (left, amount) in remaining.iter_mut().zip(p.amounts) { *left -= amount; }
            }
            if remaining.iter().any(|v| *v < 0) { return Err("Annual goals must cover the scheduled amounts already due."); }
        }
        let dates: Vec<_> = (0..27).map(|i| self.first + Duration::days(14*i))
            .take_while(|d| d.year()==year).filter(|d| previous.is_empty() || *d > today).collect();
        if dates.is_empty() { return Err("No paydays remain to revise in this year."); }
        let n = dates.len() as i64;
        let total: i64 = remaining.iter().sum();
        for (i, date) in dates.into_iter().enumerate() {
            let k = i as i64;
            let share = |v: i64| v*(k+1)/n - v*k/n;
            let amounts = match self.method {
                Method::Fixed => self.cents,
                Method::Proportional => remaining.map(share),
                Method::Priority => {
                    let mut cash = share(total);
                    let mut out = [0;3];
                    for a in self.order {
                        out[a] = cash.min(remaining[a]);
                        remaining[a] -= out[a];
                        cash -= out[a];
                    }
                    out
                }
            };
            pays.push(Pay {date, amounts});
        }
        Ok(pays)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_goals_and_immutable_past() {
        let first = NaiveDate::from_ymd_opt(2027,1,8).unwrap();
        let mut s = Schedule { first, method:Method::Priority, order:[0,1,2], cents:[800001,1300000,500007] };
        let sum = |pays:&[Pay], a:usize| pays.iter().map(|p|p.amounts[a]).sum::<i64>();
        let first_plan = s.distribute(first,&[]).unwrap();
        assert_eq!(first_plan.len(),26);
        assert_eq!(first_plan[0].amounts[1],0);
        for i in 0..3 { assert_eq!(sum(&first_plan,i),s.cents[i]); }
        s.method=Method::Proportional;
        let revised=s.distribute(first,&first_plan).unwrap();
        assert_eq!(first_plan[0],revised[0]);
        for i in 0..3 { assert_eq!(sum(&revised,i),s.cents[i]); }
        s.method=Method::Fixed;
        s.cents=[1000,2000,3000];
        assert_eq!(s.distribute(first,&revised).unwrap()[1].amounts, s.cents);
        s.order=[0,0,2];
        assert!(s.distribute(first,&[]).is_err());
    }
}
