//! `bl` — beeper-lite spike/testing CLI.
//!
//! It is deliberately small: login (interactive prompts), recovery-code unlock,
//! a read-only sync report, status, logout and an unauthenticated probe.

use std::io::{self, Write};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use beeper_lite_core::{
    Config,
    api::{ApiError, BeeperApi, matrix_login, probe},
    matrix::{build_client, logout, open_session, recovery_status, unlock_with_recovery_code},
    record_from_login,
    report::{ReportOptions, collect_report, render_text},
    session,
    util::new_device_id,
};
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(
    name = "bl",
    version,
    about = "beeper-lite spike CLI — read-only Beeper/Matrix client"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Log in with a Beeper email + 6-digit code (interactive).
    Login {
        /// Email address; prompted when omitted.
        #[arg(long)]
        email: Option<String>,
    },
    /// Unlock E2EE with the Beeper recovery code (prompted, hidden input).
    Recover,
    /// Run sliding sync until the room list is fully loaded, then report.
    SyncReport {
        /// Seconds to wait for the full room list before reporting partial data.
        #[arg(long, default_value_t = 180)]
        timeout: u64,
        /// Number of inbox rooms to sample.
        #[arg(long, default_value_t = 10)]
        sample: usize,
        /// Print machine-readable JSON on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Show local session and E2EE state without syncing.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Log out: invalidate the device, then remove local session and stores.
    Logout,
    /// Unauthenticated, read-only reachability probe.
    Probe,
}

#[tokio::main]
async fn main() -> Result<()> {
    // All files this process creates (including sqlite WAL/SHM) are private.
    #[cfg(unix)]
    unsafe {
        libc::umask(0o077);
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("warn,beeper_lite_core=info")),
        )
        .with_writer(io::stderr)
        .without_time()
        .init();

    let process_start = Instant::now();
    let cli = Cli::parse();
    match cli.command {
        Command::Login { email } => cmd_login(email).await,
        Command::Recover => cmd_recover().await,
        Command::SyncReport {
            timeout,
            sample,
            json,
        } => cmd_sync_report(process_start, timeout, sample, json).await,
        Command::Status { json } => cmd_status(json).await,
        Command::Logout => cmd_logout().await,
        Command::Probe => cmd_probe().await,
    }
}

async fn cmd_login(email: Option<String>) -> Result<()> {
    let config = Config::from_env()?;
    config.ensure_dirs()?;

    if session::load(&config).await?.is_some() {
        eprintln!("An existing local session is present; replacing it and its encrypted stores.");
        config.remove_stores()?;
    }

    let api = BeeperApi::new(config.api_base())?;
    let request = api.start_login().await.context("starting Beeper login")?;

    let email = match email {
        Some(email) => email,
        None => prompt_line("Beeper account email: ")?,
    };
    if !email.contains('@') {
        bail!("that does not look like an email address");
    }
    api.request_email(&request, &email)
        .await
        .context("requesting the login code")?;
    println!("A 6-digit code was sent to {email}.");

    let mut attempts = 0u32;
    let token = loop {
        attempts += 1;
        let code = prompt_line("6-digit code: ")?;
        match api.submit_code(&request, &code).await {
            Ok(token) => break token,
            Err(ApiError::CodeRejected { retries }) => {
                if retries.trim() == "0" || attempts >= 5 {
                    bail!("too many failed code attempts; run `bl login` again later");
                }
                eprintln!("That code was not accepted ({retries} retries). Try again.");
            }
            Err(e) => return Err(e).context("submitting the login code"),
        }
    };

    let device_id = new_device_id();
    let login = matrix_login(
        &config.homeserver(),
        &token.jwt,
        &device_id,
        "beeper-lite on Linux",
    )
    .await
    .context("exchanging the Beeper JWT for a Matrix session")?;

    let record = record_from_login(&config, login);
    let backend = session::save(&config, &record).await?;
    println!("Session stored in {backend}.");
    println!("user:   {}", record.user_id);
    println!("device: {} (beeper-lite on Linux)", record.device_id);

    // Open the freshly stored session once to report encryption state.
    let client = build_client(&config, &record).await?;
    let status = recovery_status(&client).await;
    println!("recovery: {}", status.recovery_state);
    println!("device verification: {}", status.device_verification);
    if status.recovery_state != "Enabled" {
        println!();
        println!("Next: run `bl recover` and enter your Beeper recovery code (12 groups of 4).");
        println!("That unlocks cross-signing + the key backup so old messages can be decrypted.");
    }
    println!("No messages have been sent: this client is read-only.");
    Ok(())
}

async fn cmd_recover() -> Result<()> {
    let config = Config::from_env()?;
    let opened = open_session(config).await?;

    let code = rpassword::prompt_password("Beeper recovery code (hidden): ")?;
    if code.trim().is_empty() {
        bail!("no recovery code entered");
    }

    println!("Unlocking secret storage and downloading room keys…");
    let report = unlock_with_recovery_code(&opened.client, &code).await?;

    println!("recovery: {}", report.status.recovery_state);
    println!(
        "cross-signing: master={} self_signing={} user_signing={}",
        report.status.cross_signing_master,
        report.status.cross_signing_self_signing,
        report.status.cross_signing_user_signing
    );
    println!(
        "device verification: {}{}",
        report.status.device_verification,
        if report.device_verified {
            " (verified)"
        } else {
            ""
        }
    );
    println!(
        "key backup: {}{}",
        report.status.backup_state,
        if report.backup_steady {
            " (steady)"
        } else {
            ""
        }
    );
    if !report.status.backup_enabled {
        eprintln!(
            "warning: no key backup is enabled for this account; old history may not decrypt"
        );
    }
    Ok(())
}

async fn cmd_sync_report(
    process_start: Instant,
    timeout: u64,
    sample: usize,
    json: bool,
) -> Result<()> {
    let config = Config::from_env()?;
    let opened = open_session(config).await?;

    let mut progress = |message: String| {
        eprintln!("[sync] {message}");
    };
    let report = collect_report(
        &opened,
        process_start,
        ReportOptions {
            timeout: std::time::Duration::from_secs(timeout),
            sample,
        },
        &mut progress,
    )
    .await?;

    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", render_text(&report));
    }
    Ok(())
}

async fn cmd_status(json: bool) -> Result<()> {
    let config = Config::from_env()?;
    let opened = open_session(config).await?;
    let status = recovery_status(&opened.client).await;
    let rooms = opened.client.rooms().len();

    if json {
        let value = serde_json::json!({
            "user_id": opened.record.user_id,
            "device_id": opened.record.device_id,
            "homeserver": opened.record.homeserver,
            "cached_rooms": rooms,
            "recovery": status,
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        println!("user:        {}", opened.record.user_id);
        println!("device:      {}", opened.record.device_id);
        println!("homeserver:  {}", opened.record.homeserver);
        println!("cached rooms:{rooms:>6}");
        println!("recovery:    {}", status.recovery_state);
        println!("device verification: {}", status.device_verification);
        println!(
            "cross-signing: master={} self_signing={} user_signing={}",
            status.cross_signing_master,
            status.cross_signing_self_signing,
            status.cross_signing_user_signing
        );
        println!("key backup:  {}", status.backup_state);
    }
    Ok(())
}

async fn cmd_logout() -> Result<()> {
    let config = Config::from_env()?;
    if let Some(record) = session::load(&config).await?
        && let Ok(client) = build_client(&config, &record).await
    {
        logout(&client).await?;
        drop(client);
    }
    session::delete(&config).await?;
    config.remove_stores()?;
    println!("Logged out; local session and encrypted stores removed.");
    Ok(())
}

async fn cmd_probe() -> Result<()> {
    let config = Config::from_env()?;
    let result = probe(&config.homeserver(), &config.api_base()).await?;
    println!("homeserver: {}", result.homeserver);
    println!(
        "  /versions: {} ({})",
        if result.versions_ok { "OK" } else { "FAIL" },
        result.versions_detail
    );
    println!(
        "  JWT login flow: {}",
        if result.jwt_flow {
            "present"
        } else {
            "MISSING"
        }
    );
    println!("api base: {}", result.api_base);
    println!(
        "  /whoami reachable: {} ({})",
        if result.api_reachable { "yes" } else { "no" },
        result.api_detail
    );
    if !result.versions_ok || !result.jwt_flow {
        bail!("Beeper endpoints did not answer as expected");
    }
    Ok(())
}

fn prompt_line(prompt: &str) -> Result<String> {
    print!("{prompt}");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}
