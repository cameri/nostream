//! `stop.ts`: stop the Docker Compose stack, selecting the overlays the flags name.
//!
//! The capture's default is the interesting half (`src/cli/commands/stop.ts:9`): **no** overlay
//! flag means *all four*, because a stack started with `--tor` must still stop when the operator
//! types plain `stop`.

use crate::app::Context;
use crate::compose::run_compose;
use crate::config::CommandOutput;
use crate::env_file::Environment;
use crate::error::CliError;

/// Placeholder values passed to `docker compose` when `stop` loads `docker-compose.nginx.yml`
/// and the operator has not set `RELAY_DOMAIN` or `CERTBOT_EMAIL`.
const PLACEHOLDER_RELAY_DOMAIN: &str = "unused.invalid";
const PLACEHOLDER_CERTBOT_EMAIL: &str = "unused@unused.invalid";

/// The parsed `stop` flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StopOptions {
    pub tor: bool,
    pub i2p: bool,
    pub nginx: bool,
    pub local: bool,
    pub all: bool,
}

impl StopOptions {
    /// Every overlay, which `update` and `clean` ask for.
    pub fn every_overlay() -> Self {
        Self {
            all: true,
            ..Self::default()
        }
    }
}

fn includes_all(options: &StopOptions) -> bool {
    options.all || (!options.tor && !options.i2p && !options.nginx && !options.local)
}

/// The overlay files `stop` names, base file first.
pub fn compose_files(options: &StopOptions) -> Vec<String> {
    let include_all = includes_all(options);

    let mut files = vec!["docker-compose.yml".to_owned()];

    if include_all || options.tor {
        files.push("docker-compose.tor.yml".to_owned());
    }
    if include_all || options.i2p {
        files.push("docker-compose.i2p.yml".to_owned());
    }
    if include_all || options.nginx {
        files.push("docker-compose.nginx.yml".to_owned());
    }
    if include_all || options.local {
        files.push("docker-compose.local.yml".to_owned());
    }

    files
}

/// The environment overrides `stop` hands to `docker compose`.
///
/// `docker-compose.nginx.yml` requires `RELAY_DOMAIN` and `CERTBOT_EMAIL` via `${VAR:?}`, and
/// Compose validates them before running even `down`, which never uses them. When `stop` loads
/// the nginx overlay, fill in placeholders for any that are unset or empty while passing
/// operator-set values through unchanged.
pub fn stop_env(options: &StopOptions, env: &Environment) -> Vec<(&'static str, String)> {
    stop_env_with(options, |key| env.get(key))
}

fn stop_env_with(
    options: &StopOptions,
    lookup: impl Fn(&str) -> Option<String>,
) -> Vec<(&'static str, String)> {
    if !(includes_all(options) || options.nginx) {
        return Vec::new();
    }

    [
        ("RELAY_DOMAIN", PLACEHOLDER_RELAY_DOMAIN),
        ("CERTBOT_EMAIL", PLACEHOLDER_CERTBOT_EMAIL),
    ]
    .into_iter()
    .map(|(key, placeholder)| {
        let value = lookup(key)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| placeholder.to_owned());
        (key, value)
    })
    .collect()
}

/// Runs `stop` on a runtime the command owns.
pub fn run(
    context: &Context,
    options: &StopOptions,
    passthrough: &[String],
) -> Result<CommandOutput, CliError> {
    context.block_on(stop(context, options, passthrough))
}

/// `runStop`: `docker compose -f … down …`, answering the child's exit code.
pub(crate) async fn stop(
    context: &Context,
    options: &StopOptions,
    passthrough: &[String],
) -> Result<CommandOutput, CliError> {
    let files = compose_files(options);
    let mut args = vec!["down".to_owned()];
    args.extend(passthrough.iter().cloned());

    let named: Vec<&str> = files.iter().map(String::as_str).collect();
    let env = stop_env(options, &context.env);
    let code = run_compose(&context.cwd, &named, &args, &env).await?;
    Ok(CommandOutput::with_code(
        Vec::new(),
        u8::try_from(code).unwrap_or(1),
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use std::collections::BTreeMap;

    use super::*;

    /// Every overlay file `stop` can name, in the order it names them.
    fn all() -> Vec<String> {
        [
            "docker-compose.yml",
            "docker-compose.tor.yml",
            "docker-compose.i2p.yml",
            "docker-compose.nginx.yml",
            "docker-compose.local.yml",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    #[test]
    fn no_flag_means_every_overlay() {
        assert_eq!(compose_files(&StopOptions::default()), all());
    }

    #[test]
    fn one_flag_selects_only_its_overlay() {
        let tor = StopOptions {
            tor: true,
            ..StopOptions::default()
        };
        assert_eq!(
            compose_files(&tor),
            vec![
                "docker-compose.yml".to_owned(),
                "docker-compose.tor.yml".to_owned()
            ]
        );
    }

    #[test]
    fn all_is_every_overlay_too() {
        assert_eq!(compose_files(&StopOptions::every_overlay()), all());
    }

    #[test]
    fn nginx_stop_fills_placeholders_and_keeps_operator_values() {
        let empty: BTreeMap<&str, &str> = BTreeMap::new();
        let expected_placeholders = vec![
            ("RELAY_DOMAIN", PLACEHOLDER_RELAY_DOMAIN.to_owned()),
            ("CERTBOT_EMAIL", PLACEHOLDER_CERTBOT_EMAIL.to_owned()),
        ];
        assert_eq!(
            stop_env_with(&StopOptions::default(), |key| {
                empty.get(key).map(|value| (*value).to_owned())
            }),
            expected_placeholders
        );
        assert_eq!(
            stop_env_with(&StopOptions::every_overlay(), |key| {
                empty.get(key).map(|value| (*value).to_owned())
            }),
            expected_placeholders
        );
        assert_eq!(
            stop_env_with(
                &StopOptions {
                    nginx: true,
                    ..StopOptions::default()
                },
                |key| empty.get(key).map(|value| (*value).to_owned()),
            ),
            expected_placeholders
        );

        let partial =
            BTreeMap::from([("RELAY_DOMAIN", "relay.example.com"), ("CERTBOT_EMAIL", "")]);
        assert_eq!(
            stop_env_with(&StopOptions::default(), |key| {
                partial.get(key).map(|value| (*value).to_owned())
            }),
            vec![
                ("RELAY_DOMAIN", "relay.example.com".to_owned()),
                ("CERTBOT_EMAIL", PLACEHOLDER_CERTBOT_EMAIL.to_owned()),
            ]
        );
    }

    #[test]
    fn non_nginx_overlays_do_not_inject_nginx_variables() {
        let empty: BTreeMap<&str, &str> = BTreeMap::new();
        for options in [
            StopOptions {
                tor: true,
                ..StopOptions::default()
            },
            StopOptions {
                i2p: true,
                ..StopOptions::default()
            },
            StopOptions {
                local: true,
                ..StopOptions::default()
            },
        ] {
            assert!(
                stop_env_with(&options, |key| empty
                    .get(key)
                    .map(|value| (*value).to_owned()))
                .is_empty(),
                "{options:?}"
            );
        }
    }
}
