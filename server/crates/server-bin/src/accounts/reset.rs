// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! `impluvium-server reset-password <name>`: a new password for somebody who
//! has forgotten the old one.
//!
//! Whoever can run this command can change the database anyway. It needs only
//! the database, so it works next to the running server, which looks at the
//! stored password and sessions with every request.

use std::process::ExitCode;

use server_db::{Database, DatabaseUrl, PoolOptions};
use server_domain::ports::StoreError;
use server_domain::ports::accounts::{AccountStore, PasswordReset, TypedPassword};

use super::passwords;
use crate::config::{self, Source};
use crate::keys;

/// Easy to copy by hand, and still far beyond guessing.
fn random_password() -> Option<String> {
    keys::random::<10>().ok().map(|bytes| keys::hex(&bytes))
}

/// What the command says about a password that is stored.
fn describe(reset: &PasswordReset, password: &str) -> String {
    let mut text = format!(
        "The new password of {} is: {password}\n\
         All sessions of the account have ended. Sign in and choose your own password.",
        reset.username
    );
    if reset.disabled {
        text.push_str("\nThe account is disabled and stays disabled, so nobody can sign in yet.");
    }
    if reset.second_factor {
        text.push_str(
            "\nThe account has a second factor, which this version cannot check, so nobody can \
             sign in yet.",
        );
    }
    text
}

fn refusal(error: StoreError) -> String {
    match error {
        StoreError::OutcomeUnknown => {
            "the database did not confirm the new password; run the command again".to_owned()
        }
        error => format!("the password was not changed: {error}"),
    }
}

async fn reset(url: &DatabaseUrl, name: &str) -> Result<String, String> {
    let options = PoolOptions {
        max_connections: 1,
        ..PoolOptions::default()
    };
    let database = Database::connect(url, &options)
        .await
        .map_err(|error| error.to_string())?;
    let password = random_password();
    let hash = password
        .clone()
        .and_then(|password| passwords::hash(&TypedPassword(password)));
    let (Some(password), Some(hash)) = (password, hash) else {
        return Err("no password could be made".to_owned());
    };
    let reset = database.reset_password(name, &hash).await;
    database.close().await;
    match reset {
        Ok(Some(reset)) => Ok(describe(&reset, &password)),
        Ok(None) => Err("there is no account with this name".to_owned()),
        Err(error) => Err(refusal(error)),
    }
}

fn execute(source: &Source, name: &str) -> Result<String, String> {
    let url = config::database_url(source)
        .map_err(|issue| format!("configuration is invalid\n{issue}"))?;
    let url = DatabaseUrl::new(url.expose());
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "the command could not start its runtime".to_owned())?
        .block_on(reset(&url, name))
}

pub(crate) fn run(name: &str) -> ExitCode {
    match execute(&Source::from_process(), name) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(text) => {
            eprintln!("{text}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_password_is_another_one_and_long_enough() {
        let passwords = [random_password().unwrap(), random_password().unwrap()];
        assert_ne!(passwords[0], passwords[1]);
        assert!(passwords.iter().all(|password| password.len() == 20));
    }

    #[test]
    fn the_answer_names_what_still_keeps_the_owner_out() {
        let mut reset = PasswordReset {
            username: "Ada".into(),
            disabled: false,
            second_factor: false,
        };
        let text = describe(&reset, "secret");
        assert!(text.starts_with("The new password of Ada is: secret\n"));
        assert!(!text.contains("nobody can sign in"));
        reset.disabled = true;
        assert!(describe(&reset, "secret").contains("stays disabled"));
        reset.second_factor = true;
        assert!(describe(&reset, "secret").contains("second factor"));
        assert!(refusal(StoreError::OutcomeUnknown).ends_with("run the command again"));
        assert!(refusal(StoreError::Failed).starts_with("the password was not changed"));
    }

    #[test]
    fn the_command_needs_only_the_database_and_shows_nothing_of_its_address() {
        const MARKER: &str = "zz-reset-marker";
        let url = format!("postgres://u:{MARKER}@127.0.0.1:1/x");
        for (pairs, invalid) in [
            (vec![("DATABASE_URL", url.as_str())], false),
            (vec![("DATABASE_URL", MARKER)], true),
            (vec![], true),
        ] {
            let text = execute(&Source::from_pairs(&pairs), "ada").unwrap_err();
            assert_eq!(
                text.starts_with("configuration is invalid"),
                invalid,
                "{text}"
            );
            assert!(!text.contains(MARKER), "{text}");
        }
    }
}
