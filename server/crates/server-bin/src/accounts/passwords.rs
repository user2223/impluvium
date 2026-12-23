// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Hashes and checks passwords, on threads of their own.
//!
//! One hash takes a lot of time and memory on purpose. Two threads and a short
//! queue bound both, and the thread that answers requests is never held up.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::{io, thread};

use argon2::password_hash::phc::PasswordHash;
use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version};
use server_domain::ports::accounts::TypedPassword;
use tokio::sync::oneshot;

use crate::keys;

const THREADS: usize = 2;
/// The attempts that may wait while the threads are busy.
const QUEUE: usize = 16;

// The inherited server creates its hashes with the same values.
const MEMORY_KIB: u32 = 64 * 1024;
const PASSES: u32 = 3;
const LANES: u32 = 4;
const OUTPUT_BYTES: usize = 32;

fn hasher() -> Option<Argon2<'static>> {
    let params = Params::new(MEMORY_KIB, PASSES, LANES, Some(OUTPUT_BYTES)).ok()?;
    Some(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    Right,
    Wrong,
    /// The stored hash cannot be read or costs more than the ones made here.
    Unusable,
}

/// All places are taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Busy;

enum Job {
    Check {
        password: TypedPassword,
        /// `None` when there is no such account.
        hash: Option<String>,
        answer: oneshot::Sender<Verdict>,
    },
    Hash {
        password: TypedPassword,
        answer: oneshot::Sender<Option<String>>,
    },
}

/// Hashes the password with a fresh salt.
pub(super) fn hash(password: &TypedPassword) -> Option<String> {
    let salt = keys::random::<16>().ok()?;
    let hash = hasher()?.hash_password_with_salt(password.0.as_bytes(), &salt);
    hash.ok().map(|hash| hash.to_string())
}

fn is_affordable(hash: &PasswordHash) -> bool {
    hash.algorithm.as_str() == Algorithm::Argon2id.as_str()
        && Params::try_from(hash).is_ok_and(|params| {
            params.m_cost() <= MEMORY_KIB && params.t_cost() <= PASSES && params.p_cost() <= LANES
        })
}

/// Takes as long for an account that does not exist as for a wrong password.
fn check(password: &TypedPassword, stored: Option<&str>) -> Verdict {
    let password = password.0.as_bytes();
    let hash = stored.and_then(|text| PasswordHash::new(text).ok());
    match hash.filter(is_affordable) {
        Some(hash) => match Argon2::default().verify_password(password, &hash) {
            Ok(()) => Verdict::Right,
            Err(_) => Verdict::Wrong,
        },
        None => {
            if let Some(hasher) = hasher() {
                let mut unused = [0; OUTPUT_BYTES];
                let _ = hasher.hash_password_into(password, &[0; 16], &mut unused);
                std::hint::black_box(unused);
            }
            if stored.is_some() {
                Verdict::Unusable
            } else {
                Verdict::Wrong
            }
        }
    }
}

fn work(jobs: &Mutex<Receiver<Job>>) {
    loop {
        // Only waiting for a job holds the lock, not the job.
        let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
        // A job goes on when nobody waits for its answer any more.
        match job {
            Ok(Job::Check {
                password,
                hash,
                answer,
            }) => {
                let _ = answer.send(check(&password, hash.as_deref()));
            }
            Ok(Job::Hash { password, answer }) => {
                let _ = answer.send(hash(&password));
            }
            Err(_) => return,
        }
    }
}

pub(super) struct Passwords(SyncSender<Job>);

impl Passwords {
    pub(super) fn start() -> io::Result<Self> {
        let (sender, receiver) = sync_channel(QUEUE);
        let receiver = Arc::new(Mutex::new(receiver));
        for _ in 0..THREADS {
            let receiver = Arc::clone(&receiver);
            thread::Builder::new()
                .name("passwords".into())
                .spawn(move || work(&receiver))?;
        }
        Ok(Self(sender))
    }

    pub(super) async fn check(
        &self,
        password: TypedPassword,
        hash: Option<String>,
    ) -> Result<Verdict, Busy> {
        let (answer, verdict) = oneshot::channel();
        let job = Job::Check {
            password,
            hash,
            answer,
        };
        self.0.try_send(job).map_err(|_| Busy)?;
        verdict.await.map_err(|_| Busy)
    }

    pub(super) async fn hash(&self, password: TypedPassword) -> Result<String, Busy> {
        let (answer, hash) = oneshot::channel();
        self.0
            .try_send(Job::Hash { password, answer })
            .map_err(|_| Busy)?;
        hash.await.ok().flatten().ok_or(Busy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn password(text: &str) -> TypedPassword {
        TypedPassword(text.into())
    }

    #[test]
    fn a_hash_has_the_expected_costs_and_fits_only_its_password() {
        let hash = hash(&password("correct horse")).unwrap();
        assert!(
            hash.starts_with("$argon2id$v=19$m=65536,t=3,p=4$"),
            "{hash}"
        );
        assert_eq!(
            check(&password("correct horse"), Some(&hash)),
            Verdict::Right
        );
        assert_eq!(
            check(&password("Correct horse"), Some(&hash)),
            Verdict::Wrong
        );
        assert_eq!(check(&password("correct horse"), None), Verdict::Wrong);
    }

    #[test]
    fn a_hash_of_the_inherited_server_works() {
        let hash = "$argon2id$v=19$m=65536,t=3,p=4$PNDJy06HfTbtgO+3JIsgRQ\
            $25uF2XJPk5besXL3MCimYyvXUNpMvANKWU9sXmwG5XQ";
        let right = password("correct horse battery staple");
        assert_eq!(check(&right, Some(hash)), Verdict::Right);
        assert_eq!(check(&password("other"), Some(hash)), Verdict::Wrong);
    }

    #[test]
    fn hashes_of_other_kinds_or_higher_costs_are_not_used() {
        let salt = "c2FsdHNhbHRzYWx0c2FsdA";
        let output = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        for (costs, usable) in [
            ("argon2id$v=19$m=65536,t=3,p=4", true),
            ("argon2id$v=19$m=65537,t=3,p=4", false),
            ("argon2id$v=19$m=65536,t=4,p=4", false),
            ("argon2id$v=19$m=65536,t=3,p=5", false),
            ("argon2i$v=19$m=65536,t=3,p=4", false),
        ] {
            let text = format!("${costs}${salt}${output}");
            let hash = PasswordHash::new(&text).unwrap();
            assert_eq!(is_affordable(&hash), usable, "{costs}");
        }
        assert_eq!(check(&password("x"), Some("$2a$04$abc")), Verdict::Unusable);
    }

    #[test]
    fn a_full_queue_refuses_at_once() {
        // Nobody takes the jobs, so all places stay taken.
        let (sender, _receiver) = sync_channel(1);
        let passwords = Passwords(sender);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut first = std::pin::pin!(passwords.check(password("a"), None));
            std::future::poll_fn(|context| {
                assert!(first.as_mut().poll(context).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            assert_eq!(passwords.check(password("b"), None).await, Err(Busy));
            assert_eq!(passwords.hash(password("b")).await, Err(Busy));
        });
    }
}
