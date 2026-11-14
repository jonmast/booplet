//! `bl` — beeper-lite spike/testing CLI.
//!
//! It is deliberately small: login (interactive prompts), recovery-code unlock,
//! a read-only sync report, status, logout and an unauthenticated probe.

use std::io::{self, Write};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use beeper_lite_core::{
    Config,
    api::{ApiError, BeeperApi, classic_sync_probe, matrix_http_probe, matrix_login, probe},
    matrix::{
        build_client, logout, open_session, rest_joined_room_ids, settle_e2ee,
        unlock_with_recovery_code,
    },
    record_from_login,
    report::{ReportOptions, SyncMode, collect_report, render_text},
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
        /// Seconds to wait for the full room list before reporting partial data (SSS only).
        #[arg(long, default_value_t = 180)]
        timeout: u64,
        /// Number of inbox rooms to sample.
        #[arg(long, default_value_t = 10)]
        sample: usize,
        /// Print machine-readable JSON on stdout.
        #[arg(long)]
        json: bool,
        /// Use Simplified Sliding Sync instead of classic /sync. Beeper's native
        /// SSS currently exposes only Synapse rooms (not :beeper.local ones).
        #[arg(long)]
        sss: bool,
        /// Reset the stored classic-sync token first (full initial sync; local only).
        #[arg(long)]
        fresh: bool,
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
    /// Read-only diagnostics: home server, REST joined-room count, local rooms,
    /// and the whoami routing fields. Never prints tokens.
    Inspect {
        /// Print classified room details (name, network, timestamps).
        #[arg(long)]
        rooms: bool,
    },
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
            sss,
            fresh,
        } => cmd_sync_report(process_start, timeout, sample, json, sss, fresh).await,
        Command::Status { json } => cmd_status(json).await,
        Command::Logout => cmd_logout().await,
        Command::Probe => cmd_probe().await,
        Command::Inspect { rooms } => cmd_inspect(rooms).await,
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

    // Open the freshly stored session once and let E2EE setup finish before
    // reading state (otherwise it is Unknown and the runtime drop aborts setup).
    let client = build_client(&config, &record).await?;
    let status = settle_e2ee(&client).await;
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
    // Let any remaining setup/backup tasks finish before the runtime is dropped;
    // this is the same shutdown-race fix as `bl login`.
    let status = settle_e2ee(&opened.client).await;

    println!("recovery: {}", status.recovery_state);
    println!(
        "cross-signing: master={} self_signing={} user_signing={}",
        status.cross_signing_master,
        status.cross_signing_self_signing,
        status.cross_signing_user_signing
    );
    println!(
        "device verification: {}{}",
        status.device_verification,
        if report.device_verified {
            " (verified)"
        } else {
            ""
        }
    );
    println!(
        "key backup: {}{}",
        status.backup_state,
        if report.backup_steady {
            " (steady)"
        } else {
            ""
        }
    );
    if !status.backup_enabled {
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
    sss: bool,
    fresh: bool,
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
            mode: if sss {
                SyncMode::SlidingSync
            } else {
                SyncMode::Classic
            },
            fresh,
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
    let status = settle_e2ee(&opened.client).await;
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

async fn cmd_inspect(dump_rooms: bool) -> Result<()> {
    let config = Config::from_env()?;
    let opened = open_session(config).await?;
    let _ = settle_e2ee(&opened.client).await;
    let _ = opened.client.event_cache().subscribe();

    println!("homeserver (client): {}", opened.client.homeserver());
    println!("user: {}", opened.record.user_id);
    println!("device: {}", opened.record.device_id);

    match rest_joined_room_ids(&opened.client).await {
        Ok(ids) => {
            println!("REST joined_rooms: {}", ids.len());
            for id in ids.iter().take(15) {
                println!("  rest {id}");
            }
        }
        Err(e) => println!("REST joined_rooms failed: {e}"),
    }

    if dump_rooms {
        for line in beeper_lite_core::report::account_data_stats(&opened.client).await {
            println!("  {line}");
        }
        for line in beeper_lite_core::report::dump_rooms(&opened.client, 300).await {
            println!("  {line}");
        }
    }

    let local = opened.client.rooms();
    println!("local store rooms: {}", local.len());
    for room in local.iter().take(40) {
        let name = room
            .name()
            .or_else(|| room.cached_display_name().map(|n| n.to_string()));
        println!(
            "  local {} state={:?} members={} name={:?}",
            room.room_id(),
            room.state(),
            room.joined_members_count(),
            name
        );
    }

    let mut hungry_direct: Option<String> = None;
    if let Ok(api) = BeeperApi::new(opened.record.api_base())
        && let Ok(value) = api.whoami_raw(&opened.record.access_token).await
    {
        let info = value.get("userInfo").cloned().unwrap_or_default();
        let pick = |k: &str| info.get(k).cloned().unwrap_or(serde_json::Value::Null);
        println!("whoami useHungryserv: {}", pick("useHungryserv"));
        println!("whoami hungryUrl: {}", pick("hungryUrl"));
        println!("whoami hungryUrlDirect: {}", pick("hungryUrlDirect"));
        if let Some(url) = info
            .get("hungryUrlDirect")
            .and_then(serde_json::Value::as_str)
        {
            hungry_direct = Some(url.to_owned());
        }
        println!("whoami bridgeClusterId: {}", pick("bridgeClusterId"));
        println!("whoami isAdmin: {}", pick("isAdmin"));
        let bridges = value
            .get("user")
            .and_then(|u| u.get("bridges"))
            .and_then(serde_json::Value::as_object);
        if let Some(bridges) = bridges {
            println!(
                "whoami bridges: {}",
                bridges.keys().cloned().collect::<Vec<_>>().join(", ")
            );
        }
    }

    let mut bases = vec![opened.record.homeserver.clone()];
    if let Some(direct) = &hungry_direct {
        bases.push(direct.clone());
    }
    for base in bases {
        match matrix_http_probe(&base, &opened.record.access_token).await {
            Ok(p) => {
                println!(
                    "probe {}: versions={:?} sss={} joined_rooms={:?} sss_status={:?} sss_count={:?}",
                    p.base,
                    p.versions_status,
                    p.simplified_sliding_sync,
                    p.joined_rooms,
                    p.sss_status,
                    p.sss_room_count
                );
                if let Some(e) = p.joined_rooms_error {
                    println!("  joined_rooms error: {e}");
                }
                if let Some(e) = p.sss_error {
                    println!("  sss error: {e}");
                }
            }
            Err(e) => println!("probe {base} failed: {e}"),
        }
        match classic_sync_probe(&base, &opened.record.access_token).await {
            Ok(p) => println!(
                "classic sync {}: join={:?} invite={:?} leave={:?} bridge_state={}",
                p.base, p.classic_join, p.classic_invite, p.classic_leave, p.classic_bridge_state
            ),
            Err(e) => println!("classic sync {base} failed: {e}"),
        }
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
