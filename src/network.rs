//! Connection-pool generation helpers shared by the app's HTTP clients.

use std::sync::{Mutex, OnceLock};

pub(crate) fn generation() -> u64 {
    ost::netchange::generation()
}

pub(crate) fn refresh() -> u64 {
    ost::netchange::refresh()
}

/// Returns a clone of the cached value for the current network generation,
/// rebuilding it once after a network change so stale TCP/TLS pools are dropped.
pub(crate) fn cached<T: Clone>(
    slot: &'static OnceLock<Mutex<Option<(u64, T)>>>,
    build: impl FnOnce() -> T,
) -> T {
    let generation = generation();
    let mut guard = slot
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    cached_in(&mut guard, generation, build)
}

fn cached_in<T: Clone>(
    slot: &mut Option<(u64, T)>,
    generation: u64,
    build: impl FnOnce() -> T,
) -> T {
    if slot.as_ref().is_none_or(|(current, _)| *current != generation) {
        *slot = Some((generation, build()));
    }
    slot.as_ref()
        .expect("cached value initialized above")
        .1
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn cached_value_rebuilds_only_when_generation_changes() {
        let mut slot = None;
        let builds = AtomicUsize::new(0);
        let mut build = || {
            builds.fetch_add(1, Ordering::SeqCst);
            7
        };
        assert_eq!(cached_in(&mut slot, 1, &mut build), 7);
        assert_eq!(cached_in(&mut slot, 1, &mut build), 7);
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        assert_eq!(cached_in(&mut slot, 2, &mut build), 7);
        assert_eq!(builds.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn network_generation_is_nonzero() {
        assert!(generation() >= 1);
    }
}
