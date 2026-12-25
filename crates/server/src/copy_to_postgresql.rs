//! The command `komga copy-to-postgresql`.
use anyhow::{Context, bail};
use komga_core::config::Config;
use komga_db::copy_to_postgresql::{Options, copy_to_postgresql};
use komga_db::postgres_options;
use std::path::PathBuf;

pub const COMMAND: &str = "copy-to-postgresql";

const HELP: &str = "\
Copies the SQLite databases of Komga into PostgreSQL.

Usage: komga copy-to-postgresql --sqlite-dir DIR [options]

  --sqlite-dir DIR    directory with database.sqlite, and the other *.sqlite* files
  --postgres-url URL  for example postgresql://komga@localhost:5432/komga, the password can be set with PGPASSWORD
                      (default: the settings komga.postgresql.url, username, and password)
  --schema NAME       same as komga.postgresql.schema (default: this setting)
  --dry-run           copy and verify everything, then undo it
  --skip-orphans      leave out rows that refer to something that doesn't exist anymore
  --help              show this message";

#[derive(Debug, Default, PartialEq)]
struct Arguments {
    sqlite_dir: Option<PathBuf>,
    postgres_url: Option<String>,
    schema: Option<String>,
    dry_run: bool,
    skip_orphans: bool,
    help: bool,
}

impl Arguments {
    fn parse(arguments: &[String]) -> anyhow::Result<Self> {
        let mut parsed = Self::default();
        let mut arguments = arguments.iter();
        while let Some(argument) = arguments.next() {
            let (name, inline) = match argument.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (argument.as_str(), None),
            };
            match name {
                "--sqlite-dir" | "--postgres-url" | "--schema" => {
                    let value = inline
                        .or_else(|| arguments.next().cloned())
                        .with_context(|| format!("{name} needs a value"))?;
                    match name {
                        "--sqlite-dir" => parsed.sqlite_dir = Some(value.into()),
                        "--postgres-url" => parsed.postgres_url = Some(value),
                        _ => parsed.schema = Some(value),
                    }
                }
                "--dry-run" if inline.is_none() => parsed.dry_run = true,
                "--skip-orphans" if inline.is_none() => parsed.skip_orphans = true,
                "--help" | "-h" if inline.is_none() => parsed.help = true,
                _ => bail!("Unknown argument: {name}\n\n{HELP}"),
            }
        }
        Ok(parsed)
    }
}

/// `settings` are the arguments before the command, `arguments` the ones after it.
pub fn run(settings: &[String], arguments: &[String]) -> anyhow::Result<()> {
    let arguments = Arguments::parse(arguments)?;
    if arguments.help {
        println!("{HELP}");
        return Ok(());
    }
    let sqlite_dir = arguments
        .sqlite_dir
        .with_context(|| format!("--sqlite-dir is missing\n\n{HELP}"))?;
    let variables = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
    let settings = Config::load_from(settings, variables, &std::env::current_dir()?)?
        .komga
        .postgresql;
    let postgres = match &arguments.postgres_url {
        // the variables of libpq, like PGPASSWORD, are used for what is not in the URL
        Some(url) => url.parse().context("Invalid value for --postgres-url")?,
        None => {
            let connection = settings
                .connection()?
                .context("Either --postgres-url or the setting komga.postgresql.url is needed")?;
            postgres_options(&connection)?
        }
    };
    let options = Options {
        sqlite_dir,
        postgres,
        schema: arguments.schema.unwrap_or(settings.schema),
        dry_run: arguments.dry_run,
        skip_orphans: arguments.skip_orphans,
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::select! {
                result = copy_to_postgresql(&options, |line| println!("{line}")) => result.map_err(|e| e.to_string()),
                // not handled by the system for the first process of a container
                _ = tokio::signal::ctrl_c() => Err("Interrupted".into()),
            }
        })
        .map_err(|e| anyhow::anyhow!("{e}\nNothing was changed."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> anyhow::Result<Arguments> {
        Arguments::parse(&arguments.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn arguments() {
        let expected = Arguments {
            sqlite_dir: Some("/a b".into()),
            postgres_url: Some("postgresql://h/d?sslmode=require".into()),
            schema: Some("s".into()),
            dry_run: true,
            ..Default::default()
        };
        let url = "postgresql://h/d?sslmode=require";
        let separate = [
            "--sqlite-dir",
            "/a b",
            "--postgres-url",
            url,
            "--schema",
            "s",
            "--dry-run",
        ];
        assert_eq!(parse(&separate).unwrap(), expected);
        let inline = [
            "--dry-run",
            "--sqlite-dir=/a b",
            &format!("--postgres-url={url}"),
            "--schema=s",
        ];
        assert_eq!(parse(&inline).unwrap(), expected);
        assert!(parse(&["--skip-orphans"]).unwrap().skip_orphans);
        for wrong in ["--sqlite-dir", "--dry-run=false", "--unknown", "directory"] {
            assert!(parse(&[wrong]).is_err(), "{wrong}");
        }
    }
}
