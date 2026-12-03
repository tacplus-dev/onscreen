// Each source's freshness: when a poll last read it whole, when one last tried, and
// why the last one failed. A source is stale when its last poll failed, when none
// has read it yet, or when its last read is older than `stale_after` seconds.

use std::collections::BTreeMap;

use crate::model::{Freshness, Source};

#[derive(Clone, Debug, Default)]
pub struct Tracker {
    by_source: BTreeMap<Source, Freshness>,
}

impl Tracker {
    pub fn success(&mut self, source: Source, now: i64) {
        let f = self.by_source.entry(source).or_insert_with(|| Freshness::never(source));
        f.last_success = now;
        f.last_attempt = now;
        f.error.clear();
    }

    pub fn failure(&mut self, source: Source, now: i64, error: &str) {
        let f = self.by_source.entry(source).or_insert_with(|| Freshness::never(source));
        f.last_attempt = now;
        f.error = error.to_string();
    }

    // Every source, read or not, so none is ever missing from the model.
    pub fn snapshot(&self, now: i64, stale_after: i64) -> Vec<Freshness> {
        Source::ALL
            .iter()
            .map(|&s| {
                let mut f = self.by_source.get(&s).cloned().unwrap_or_else(|| Freshness::never(s));
                f.stale = f.last_success == 0 || !f.error.is_empty() || now - f.last_success > stale_after;
                f
            })
            .collect()
    }
}

// Between polls (the Watch's heartbeat): a source whose last good read has aged
// past `stale_after` is stale, even while the poll that would say so has not come.
pub fn age(f: &mut Freshness, now: i64, stale_after: i64) {
    if now - f.last_success > stale_after {
        f.stale = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_that_ages_past_stale_after_is_stale() {
        let mut f = Freshness { source: Source::Github, last_success: 1000, last_attempt: 1000, error: String::new(), stale: false };
        age(&mut f, 1180, 180);
        assert!(!f.stale);
        age(&mut f, 1181, 180);
        assert!(f.stale);
    }
}
