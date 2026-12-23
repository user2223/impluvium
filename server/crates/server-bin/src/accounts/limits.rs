// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Limits how often something can be tried.
//!
//! Every key has a number of attempts that come back one by one. There is no
//! lock that somebody else could keep closed for a fixed time.

use std::collections::HashMap;
use std::hash::Hash;
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};

/// The most keys that are remembered.
const MAX_KEYS: usize = 10_000;

pub(super) struct Limit<K> {
    attempts: u32,
    /// An attempt comes back after this time.
    refill: Duration,
    /// When all attempts of a key are back.
    full_at: HashMap<K, Instant>,
}

impl<K: Copy + Eq + Hash> Limit<K> {
    pub(super) fn new(attempts: u32, refill: Duration) -> Self {
        Self {
            attempts,
            refill,
            full_at: HashMap::new(),
        }
    }

    /// Uses one attempt, or says when the next one is back.
    pub(super) fn take(&mut self, key: K, now: Instant) -> Result<(), Duration> {
        let known = self.full_at.get(&key).copied();
        let full_at = known.map_or(now, |at| at.max(now));
        let used = full_at.duration_since(now);
        let usable = self.refill * (self.attempts - 1);
        if used > usable {
            return Err(used - usable);
        }
        if known.is_none() && self.full_at.len() >= MAX_KEYS {
            self.make_room(now);
        }
        self.full_at.insert(key, full_at + self.refill);
        Ok(())
    }

    /// Returns an attempt that does not count after all.
    pub(super) fn give_back(&mut self, key: K, now: Instant) {
        if let Some(at) = self.full_at.get_mut(&key) {
            *at = at.checked_sub(self.refill).unwrap_or(now);
            if *at <= now {
                self.full_at.remove(&key);
            }
        }
    }

    /// Forgets keys that have all their attempts, or else the one that has the
    /// most.
    fn make_room(&mut self, now: Instant) {
        self.full_at.retain(|_, at| *at > now);
        if self.full_at.len() >= MAX_KEYS
            && let Some((&key, _)) = self.full_at.iter().min_by_key(|(_, at)| **at)
        {
            self.full_at.remove(&key);
        }
    }
}

/// The part of an address that belongs to one customer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Network {
    V4(Ipv4Addr),
    /// A /64.
    V6([u16; 4]),
}

impl Network {
    pub(super) fn of(address: IpAddr) -> Self {
        match address.to_canonical() {
            IpAddr::V4(address) => Self::V4(address),
            IpAddr::V6(address) => {
                let [a, b, c, d, ..] = address.segments();
                Self::V6([a, b, c, d])
            }
        }
    }
}

/// Whether an address can only come from a network of the owner.
pub(super) fn is_private(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(address) => {
            let [a, b, ..] = address.octets();
            // The last one is shared address space, which VPNs use at home.
            address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(address) => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn attempts_come_back_one_by_one() {
        let mut limit = Limit::new(3, 10 * SECOND);
        let start = Instant::now();
        for _ in 0..3 {
            assert_eq!(limit.take("a", start), Ok(()));
        }
        assert_eq!(limit.take("a", start), Err(10 * SECOND));
        assert_eq!(limit.take("b", start), Ok(()), "another key");
        assert_eq!(limit.take("a", start + 9 * SECOND), Err(SECOND));
        assert_eq!(limit.take("a", start + 10 * SECOND), Ok(()));
        assert_eq!(limit.take("a", start + 10 * SECOND), Err(10 * SECOND));
        limit.give_back("a", start + 10 * SECOND);
        assert_eq!(limit.take("a", start + 10 * SECOND), Ok(()));
        // After a long time there are three again and not more.
        let later = start + 1000 * SECOND;
        let free = (0..10).filter(|_| limit.take("a", later).is_ok()).count();
        assert_eq!(free, 3);
    }

    #[test]
    fn a_flood_of_keys_does_not_free_the_busy_ones() {
        let mut limit = Limit::new(2, 10 * SECOND);
        let now = Instant::now();
        assert!(limit.take(usize::MAX, now).is_ok() && limit.take(usize::MAX, now).is_ok());
        for key in 0..MAX_KEYS + 50 {
            assert_eq!(limit.take(key, now), Ok(()));
        }
        assert_eq!(limit.full_at.len(), MAX_KEYS);
        assert!(limit.take(usize::MAX, now).is_err());
        limit.make_room(now + 100 * SECOND);
        assert!(limit.full_at.is_empty());
    }

    #[test]
    fn addresses_are_grouped_by_customer() {
        let network = |text: &str| Network::of(text.parse().unwrap());
        assert_eq!(network("2001:db8:1:2::1"), network("2001:db8:1:2:ffff::9"));
        assert_ne!(network("2001:db8:1:2::1"), network("2001:db8:1:3::1"));
        assert_ne!(network("192.0.2.1"), network("192.0.2.2"));
        assert_eq!(network("::ffff:192.0.2.1"), network("192.0.2.1"));
        for (text, expected) in [
            ("127.0.0.1", true),
            ("::1", true),
            ("fd00::1", true),
            ("fe80::1", true),
            ("169.254.1.1", true),
            ("192.0.2.1", false),
            ("2001:db8::1", false),
        ] {
            assert_eq!(is_private(text.parse().unwrap()), expected, "{text}");
        }
    }
}
