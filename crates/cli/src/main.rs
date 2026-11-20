//! `booplet` — Booplet spike/testing CLI.
//!
//! It is deliberately small: login (interactive prompts), recovery-code unlock,
//! a read-only sync report, status, logout and an unauthenticated probe.

// The sync subcommands nest a few more async layers than the default limit
// allows (the retaining-sync helpers add one).
#![recursion_limit = "256"]

use std::io::{self, Write};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use booplet_core::{
    Config,
    api::{ApiError, BeeperApi, classic_sync_probe, matrix_http_probe, matrix_login, probe},
    matrix::{
        build_client, logout, open_session, rest_joined_room_ids, settle_e2ee,
        unlock_with_recovery_code,
    },
    record_from_login,
    report::{ReportOptions, SyncMode, collect_report, render_text, reset_classic_sync_token},
    session,
    util::new_device_id,
    verify::{
        self, SasEmoji, VerifyDecision, VerifyOptions, VerifyUpdate, parse_match_answer,
        run_verification,
    },
};
use clap::{Parser, Subcommand};
use tokio::sync::{mpsc, watch};
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(
    name = "booplet",
    version,
    about = "Booplet spike CLI — read-only Beeper/Matrix client"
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
    /// Verify this session by comparing emoji with another logged-in device
    /// (Fractal or the Beeper app), then fetch cross-signing and backup secrets.
    Verify {
        /// Seconds to wait for the other device to answer before printing a hint.
        #[arg(long, default_value_t = 180)]
        timeout: u64,
        /// Do not send a request; wait for one started from the other device.
        #[arg(long)]
        incoming: bool,
    },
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
    /// Read-only E2EE diagnostics: active key-backup version + key count, why
    /// latest events are undecryptable, and whether the missing room keys can be
    /// pulled from the backup on demand.
    KeyReport {
        /// Ask the backup for every missing session by name and refetch the
        /// event once (read-only GETs; imports keys into the local crypto store).
        #[arg(long)]
        try_backup: bool,
        /// Print machine-readable JSON on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Import an Element/Fractal room-key export (`booplet import-keys <file>`).
    /// Prompts for the export passphrase (hidden) and imports the room keys into
    /// the local crypto store (and Beeper's key backup, as matrix-sdk does for
    /// every imported key).
    ImportKeys {
        /// Path to the exported room-keys file.
        file: std::path::PathBuf,
    },
    /// Read-only media diagnostic for one room: for recent image/video events,
    /// try the same thumbnail and full-file requests the app uses and print only
    /// metadata + success/error (no URLs, bodies or bytes).
    MediaReport {
        /// Room ID (`!...:beeper.local`).
        room: String,
        /// How many recent events to inspect.
        #[arg(long, default_value_t = 60)]
        limit: u32,
    },
    /// Watch UTDs in one or more rooms' history: paginate N pages, optionally
    /// keep a read-only sync loop running for S seconds (so keys forwarded by
    /// another verified own device arrive), then paginate again and print how
    /// many UTD event ids resolved. No bodies, no receipts.
    UtdWatch {
        /// Room ID; when omitted, the busiest inbox rooms are used.
        #[arg(long)]
        room: Option<String>,
        /// How many inbox rooms to watch when --room is omitted.
        #[arg(long, default_value_t = 3)]
        rooms: usize,
        /// History pages per room (30 events each).
        #[arg(long, default_value_t = 6)]
        pages: usize,
        /// Seconds to keep syncing between the two scans (0 = no second scan).
        #[arg(long, default_value_t = 0)]
        wait: u64,
        /// Count UTDs from raw `GET /rooms/{id}/messages` pages (server-backed,
        /// ignores the local event cache), instead of a Timeline.
        #[arg(long)]
        raw: bool,
    },
    /// Read-only open-room timeline diagnostic: item counts and item kinds for
    /// a few already-read rooms, before and after back-pagination. Prints no
    /// message bodies.
    TimelineReport {
        /// How many rooms to inspect.
        #[arg(long, default_value_t = 3)]
        rooms: usize,
        /// Print machine-readable JSON on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Read-only diagnostics: home server, REST joined-room count, local rooms,
    /// and the whoami routing fields. Never prints tokens.
    Inspect {
        /// Print classified room details (name, network, timestamps).
        #[arg(long)]
        rooms: bool,
    },
    /// Headless inbox smoke test on the same classic-sync room list the app
    /// uses: warm-start cache, sync counts, network breakdown, sample rows, RSS.
    InboxReport {
        /// Number of inbox rows to sample (previews are fetched for these).
        #[arg(long, default_value_t = 10)]
        sample: usize,
        /// Stay idle this many seconds after loading, then print RSS again.
        #[arg(long, default_value_t = 0)]
        idle: u64,
        /// Drop the persisted classic-sync token first (full initial sync; local only).
        #[arg(long)]
        fresh: bool,
        /// Fill previews for every inbox row (read-only history reads), not just
        /// the first screen and the sample.
        #[arg(long)]
        preview_all: bool,
        /// Open a matrix-sdk-ui Timeline for the newest sampled room (read-only)
        /// to prove the open-room timeline works without sliding sync.
        #[arg(long)]
        timeline: bool,
        /// Print machine-readable JSON on stdout.
        #[arg(long)]
        json: bool,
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
                .unwrap_or_else(|_| EnvFilter::new("warn,booplet_core=info")),
        )
        .with_writer(io::stderr)
        .without_time()
        .init();

    let process_start = Instant::now();
    let cli = Cli::parse();
    // A real CLI startup adopts the pre-rename data dir and session secret
    // before any command opens the store. Never in `Config::from_env` (which
    // tests and tooling call) and never in `session::load`.
    if let Ok(config) = Config::from_env() {
        booplet_core::migrate::run(&config).await;
    }
    match cli.command {
        Command::Login { email } => cmd_login(email).await,
        Command::Recover => cmd_recover().await,
        Command::Verify { timeout, incoming } => cmd_verify(timeout, incoming).await,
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
        Command::KeyReport { try_backup, json } => cmd_key_report(try_backup, json).await,
        Command::TimelineReport { rooms, json } => cmd_timeline_report(rooms, json).await,
        Command::ImportKeys { file } => cmd_import_keys(file).await,
        Command::MediaReport { room, limit } => cmd_media_report(room, limit).await,
        Command::UtdWatch {
            room,
            rooms,
            pages,
            wait,
            raw,
        } => cmd_utd_watch(room, rooms, pages, wait, raw).await,
        Command::Inspect { rooms } => cmd_inspect(rooms).await,
        Command::InboxReport {
            sample,
            idle,
            fresh,
            preview_all,
            timeline,
            json,
        } => {
            cmd_inbox_report(
                process_start,
                sample,
                idle,
                fresh,
                preview_all,
                timeline,
                json,
            )
            .await
        }
    }
}

async fn cmd_login(email: Option<String>) -> Result<()> {
    let config = Config::from_env()?;
    config.ensure_dirs()?;

    if session::load(&config).await?.is_some() {
        eprintln!("An existing local session is present; replacing it and its encrypted stores.");
        config.remove_stores()?;
    } else if config.state_db().exists()
        || config.cache_db().exists()
        || config.store_key_marker().exists()
    {
        eprintln!(
            "A leftover encrypted store without a session was found; removing it \
             (it cannot be opened without the old session's key)."
        );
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
                    bail!("too many failed code attempts; run `booplet login` again later");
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
        "Booplet on Linux",
    )
    .await
    .context("exchanging the Beeper JWT for a Matrix session")?;

    let record = record_from_login(&config, login);
    let backend = session::save(&config, &record).await?;
    println!("Session stored in {backend}.");
    println!("user:   {}", record.user_id);
    println!("device: {} (Booplet on Linux)", record.device_id);

    // Open the freshly stored session once and let E2EE setup finish before
    // reading state (otherwise it is Unknown and the runtime drop aborts setup).
    let client = build_client(&config, &record).await?;
    let status = settle_e2ee(&client).await;
    println!("recovery: {}", status.recovery_state);
    println!("device verification: {}", status.device_verification);
    if status.recovery_state != "Enabled" {
        println!();
        println!(
            "Next: run `booplet recover` and enter your Beeper recovery code (12 groups of 4)."
        );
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
    // this is the same shutdown-race fix as `booplet login`.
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

/// `booplet verify` — interactive emoji (SAS) verification against another device.
async fn cmd_verify(timeout: u64, incoming: bool) -> Result<()> {
    let config = Config::from_env()?;
    let opened = open_session(config).await?;
    let status = settle_e2ee(&opened.client).await;

    println!("Booplet session verification");
    println!("user:    {}", opened.record.user_id);
    println!("device:  {} (Booplet on Linux)", opened.record.device_id);
    println!(
        "now:     device {} / recovery {} / backup {}",
        status.device_verification, status.recovery_state, status.backup_state
    );
    println!();
    println!("{}", verify::before_you_start(incoming));
    println!();
    println!("Press Ctrl+C at any time to cancel (E2EE cleanup still runs).");
    println!();

    // A device whose server-side keys were replaced by another client can never
    // complete SAS: we sign with a key Fractal does not know, and replies
    // encrypted to the server key cannot be read here. Fail loudly instead of
    // hanging in "waiting for the key exchange".
    match verify::device_key_mismatch(&opened.client).await {
        Ok(Some((local, server))) => bail!(
            "this session's device keys no longer match the homeserver.\n  \
             local  ed25519: {local}\n  \
             server ed25519: {server}\n\n\
             The server-side keys for this device were replaced by another client, so \
             emoji verification and E2EE cannot work from this device.\n\
             Run `booplet logout`, then `booplet login`, then `booplet verify` again."
        ),
        Ok(None) => {}
        Err(e) => eprintln!("warning: could not compare device keys with the homeserver: {e}"),
    }
    println!();

    let (update_tx, mut update_rx) = mpsc::unbounded_channel();
    let (decision_tx, decision_rx) = mpsc::channel(4);
    let (cancel_tx, cancel_rx) = watch::channel(false);

    // Ctrl+C cancels the flow but must not skip the E2EE cleanup at the end of
    // run_verification.
    {
        let cancel_tx = cancel_tx.clone();
        tokio::spawn(async move {
            let mut announced = false;
            loop {
                if tokio::signal::ctrl_c().await.is_err() {
                    break;
                }
                if !announced {
                    eprintln!(
                        "\nInterrupt received: cancelling the verification. \
                         Waiting for E2EE cleanup…"
                    );
                    announced = true;
                }
                let _ = cancel_tx.send(true);
            }
        });
    }

    let client = opened.client.clone();
    let options = VerifyOptions {
        start_request: !incoming,
        request_timeout: std::time::Duration::from_secs(timeout),
        ..Default::default()
    };
    let handle = tokio::spawn(async move {
        run_verification(client, options, update_tx, decision_rx, cancel_rx).await
    });

    while let Some(update) = update_rx.recv().await {
        match update {
            VerifyUpdate::SyncStarted => {
                println!("Connecting for to-device messages (read-only /sync, presence offline)…");
            }
            VerifyUpdate::RequestSent => {
                println!("Verification request sent to your other devices.");
                println!(
                    "Open Fractal or the Beeper app: a \"Login Request\" / \"Verify this session\" \
                     prompt should appear.\nAccept it and choose \"Compare Emoji\"."
                );
            }
            VerifyUpdate::IncomingRequest { device_id, .. } => {
                println!("Incoming verification request from device {device_id}; accepting it.");
            }
            VerifyUpdate::Accepted => {
                println!("Request accepted. Waiting for the other device to start the SAS…");
            }
            VerifyUpdate::SasStarted => {
                println!("SAS started; waiting for Fractal to accept and send its key exchange…")
            }
            VerifyUpdate::SasWaiting { seconds, state } => {
                println!("  still waiting ({seconds}s; {state})…");
            }
            VerifyUpdate::Emoji { emojis, decimals } => {
                print_emoji(&emojis, decimals);
                let answer = ask_match().await?;
                let decision = match answer {
                    MatchAnswer::Yes => VerifyDecision::Confirm,
                    MatchAnswer::No => VerifyDecision::Mismatch,
                    MatchAnswer::Cancel => VerifyDecision::Cancel,
                };
                // If the driver has already gone (e.g. timeout), there is
                // nothing to send; the final status still prints below.
                let _ = decision_tx.send(decision).await;
            }
            VerifyUpdate::Confirmed => {
                println!("Emoji confirmed on this device; waiting for the other device…");
            }
            VerifyUpdate::Done { device_id } => {
                if let Some(device_id) = device_id {
                    println!("Emoji matched on both sides (other device: {device_id}).");
                } else {
                    println!("Emoji matched on both sides.");
                }
            }
            VerifyUpdate::Hint(text) => {
                println!();
                println!("{text}");
                println!();
            }
            VerifyUpdate::SecretsReceived => {
                println!("Cross-signing / backup secrets received; importing them…");
            }
            VerifyUpdate::WaitingForSecrets {
                seconds,
                recovery,
                backup,
            } => {
                println!(
                    "Waiting for the other device to send secrets… \
                     ({seconds}s; recovery {recovery}, backup {backup})"
                );
            }
            VerifyUpdate::BackupEnabled => {
                println!("Key backup enabled; downloading room keys from the backup…");
            }
            VerifyUpdate::RoomKeysImported(count) => {
                println!("  … {count} room keys imported so far");
            }
            VerifyUpdate::Cancelled(reason) => {
                println!("Verification cancelled: {reason}");
            }
        }
    }

    let outcome = handle.await.context("verification task panicked")??;
    print_verify_outcome(&outcome);
    Ok(())
}

fn print_emoji(emojis: &[SasEmoji], decimals: Option<(u16, u16, u16)>) {
    println!();
    println!("Compare these emoji, in this order, with the other device:");
    println!();
    for (index, emoji) in emojis.iter().enumerate() {
        println!("  {:>2}.   {}   {}", index + 1, emoji.symbol, emoji.name);
    }
    println!();
    if let Some((a, b, c)) = decimals {
        println!("If the other device shows numbers instead: {a} {b} {c}");
        println!();
    }
}

fn print_verify_outcome(outcome: &verify::VerifyOutcome) {
    println!();
    println!("Verification result");
    println!(
        "  this device:   {} ({})",
        if outcome.device_verified {
            "verified"
        } else {
            "NOT verified"
        },
        outcome.device_id.as_deref().unwrap_or("unknown device")
    );
    if let Some(reason) = &outcome.cancelled {
        println!("  stopped:       {reason}");
    }
    println!(
        "  cross-signing: master={} self_signing={} user_signing={}",
        outcome.status.cross_signing_master,
        outcome.status.cross_signing_self_signing,
        outcome.status.cross_signing_user_signing
    );
    println!("  recovery:      {}", outcome.status.recovery_state);
    println!(
        "  key backup:    {}{}",
        outcome.status.backup_state,
        if outcome.status.backup_enabled {
            ""
        } else {
            " (not enabled)"
        }
    );
    println!(
        "  room keys:     {} imported from the backup during this run",
        outcome.room_keys_imported
    );
    println!();
    if outcome.device_verified {
        println!(
            "This session is verified. New messages and, once the backup key is imported, \
             old history can be decrypted."
        );
    } else {
        println!(
            "This session is still not verified. Re-run `booplet verify` when the other device is online."
        );
        if !outcome.status.backup_enabled {
            println!(
                "If the other device also cannot provide the secrets, the Beeper recovery code \
                 (`booplet recover`) is the fallback."
            );
        }
    }
}

enum MatchAnswer {
    Yes,
    No,
    Cancel,
}

/// Ask the yes/no question on a dedicated thread so Ctrl+C can still cancel.
async fn ask_match() -> Result<MatchAnswer> {
    loop {
        match prompt_line_interruptible("Do they match? [y/N] ").await? {
            PromptLine::Interrupted => return Ok(MatchAnswer::Cancel),
            PromptLine::Line(answer) => match parse_match_answer(&answer) {
                Some(VerifyDecision::Confirm) => return Ok(MatchAnswer::Yes),
                Some(VerifyDecision::Mismatch) => return Ok(MatchAnswer::No),
                Some(VerifyDecision::Cancel) => return Ok(MatchAnswer::Cancel),
                None => eprintln!("Please answer `y` (they match) or `n` (they do not)."),
            },
        }
    }
}

enum PromptLine {
    Line(String),
    Interrupted,
}

async fn prompt_line_interruptible(prompt: &str) -> Result<PromptLine> {
    print!("{prompt}");
    io::stdout().flush()?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = io::stdin().read_line(&mut line);
        let _ = tx.send(line);
    });
    tokio::select! {
        _ = tokio::signal::ctrl_c() => Ok(PromptLine::Interrupted),
        line = rx => Ok(PromptLine::Line(line.unwrap_or_default())),
    }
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

async fn cmd_key_report(try_backup: bool, json: bool) -> Result<()> {
    let config = Config::from_env()?;
    let opened = open_session(config).await?;
    let status = settle_e2ee(&opened.client).await;
    let backups = opened.client.encryption().backups();
    // Give a still-running OneShot download a moment to settle before reporting.
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        backups.wait_for_steady_state(),
    )
    .await;

    // Rooms only expose a latest event after at least one sync has populated the
    // room info; this is the same read-only classic /sync the app uses, and it
    // retains the events so the next process still sees them.
    let _ = booplet_core::eventcache::sync_once_retaining(
        &opened.client,
        matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_secs(10)),
    )
    .await;
    let report = booplet_core::diagnose::utd_report(&opened.client, try_backup).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!("device:      {}", opened.record.device_id);
    println!("recovery:    {}", status.recovery_state);
    println!("verified:    {}", status.device_verification);
    println!("backup:      {}", report.local_backup_state);
    if let Some(user_id) = opened.client.user_id() {
        match opened.client.encryption().get_user_devices(user_id).await {
            Ok(devices) => {
                let verified = devices
                    .devices()
                    .filter(|device| device.is_verified())
                    .count();
                println!(
                    "own devices: {} ({} verified)",
                    devices.devices().count(),
                    verified
                );
            }
            Err(e) => println!("own devices: error ({e})"),
        }
    }
    match &report.backup {
        Some(info) => {
            println!("backup version: {}", info.version);
            println!("keys in backup: {}", info.count);
        }
        None => println!(
            "backup version: none{}",
            report
                .backup_error
                .as_deref()
                .map(|e| format!(" ({e})"))
                .unwrap_or_default()
        ),
    }
    println!(
        "rooms: {}  latest event: {}  decrypted: {}  plaintext: {}  utd: {}",
        report.rooms, report.latest_events, report.decrypted, report.plaintext, report.utd
    );
    for (reason, count) in &report.reasons {
        println!("  utd {reason}: {count}");
    }
    let mut outcomes: std::collections::BTreeMap<String, usize> = Default::default();
    for row in &report.rows {
        if let Some(backup) = &row.backup {
            let key = backup.split(':').next().unwrap_or(backup).to_owned();
            *outcomes.entry(key).or_default() += 1;
        }
    }
    for (outcome, count) in &outcomes {
        println!("  backup {outcome}: {count}");
    }
    let decrypted_after = report
        .rows
        .iter()
        .filter(|row| row.decrypted_after == Some(true))
        .count();
    if try_backup {
        println!("  decrypted after on-demand download: {decrypted_after}");
    }
    for row in &report.rows {
        println!(
            "  {}  {}  session={}  withheld={}  backup={}  decrypted_after={}",
            row.room_id,
            row.reason,
            row.session_id.as_deref().unwrap_or("-"),
            row.withheld_code.as_deref().unwrap_or("-"),
            row.backup.as_deref().unwrap_or("-"),
            row.decrypted_after
                .map(|ok| ok.to_string())
                .unwrap_or_else(|| "-".to_owned())
        );
    }
    Ok(())
}

async fn cmd_timeline_report(rooms: usize, json: bool) -> Result<()> {
    use futures_util::StreamExt;
    use matrix_sdk_ui::eyeball_im::Vector;

    let config = Config::from_env()?;
    let cache = booplet_core::roomlist::cache_path(&config);
    let rows = booplet_core::roomlist::load_cache(&cache);
    let opened = open_session(config).await?;
    let _ = settle_e2ee(&opened.client).await;
    // The app must do this too: without an event-cache subscription, classic
    // sync events are not retained for timelines. Syncing through the retaining
    // helper also keeps them for the next process.
    let _ = booplet_core::eventcache::sync_once_retaining(
        &opened.client,
        matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_secs(10)),
    )
    .await;

    let mut selected: Vec<booplet_core::roomlist::RoomRow> = Vec::new();
    for network in ["gmessages", "whatsapp", "signal"] {
        if let Some(row) = rows
            .iter()
            .filter(|row| row.in_inbox() && row.unread_messages == 0)
            .filter(|row| row.network.as_deref() == Some(network))
            .max_by_key(|row| row.ts_ms)
        {
            selected.push(row.clone());
        }
    }
    if selected.len() < rooms {
        for row in rows
            .iter()
            .filter(|row| row.in_inbox() && row.unread_messages == 0)
        {
            if selected.len() >= rooms {
                break;
            }
            if !selected.iter().any(|r| r.room_id == row.room_id) {
                selected.push(row.clone());
            }
        }
    }
    selected.truncate(rooms);

    let mut out = Vec::new();
    for row in &selected {
        let Ok(room_id) = matrix_sdk::ruma::RoomId::parse(&row.room_id) else {
            continue;
        };
        let Some(room) = opened.client.get_room(&room_id) else {
            continue;
        };
        let cached_events = match opened.client.event_cache().room(&room_id).await {
            Ok((cache, _)) => cache.events().await.map(|e| e.len()).unwrap_or(0),
            Err(_) => 0,
        };
        let timeline = match matrix_sdk_ui::timeline::TimelineBuilder::new(&room)
            .with_focus(matrix_sdk_ui::timeline::TimelineFocus::Live {
                hide_threaded_events: false,
            })
            .track_read_marker_and_receipts(
                matrix_sdk_ui::timeline::TimelineReadReceiptTracking::AllEvents,
            )
            .build()
            .await
        {
            Ok(timeline) => timeline,
            Err(e) => {
                eprintln!("timeline build failed for {}: {e}", row.room_id);
                continue;
            }
        };
        let (initial_items, mut stream) = timeline.subscribe().await;
        let initial = visible_count(&initial_items);
        let initial_kinds = kind_counts(&initial_items);
        let mut items: Vector<std::sync::Arc<matrix_sdk_ui::timeline::TimelineItem>> =
            initial_items;
        let mut pages = 0usize;
        let mut hit_start = false;
        while visible_count(&items) < 40 && pages < 6 && !hit_start {
            match timeline.paginate_backwards(30).await {
                Ok(hit) => {
                    pages += 1;
                    hit_start = hit;
                    // Apply the diffs the pagination produced to the local copy.
                    if let Ok(Some(diffs)) =
                        tokio::time::timeout(std::time::Duration::from_secs(5), stream.next()).await
                    {
                        for diff in diffs {
                            apply_diff(&mut items, diff);
                        }
                    }
                }
                Err(e) => {
                    eprintln!("paginate failed for {}: {e}", row.room_id);
                    break;
                }
            }
        }
        out.push(serde_json::json!({
            "room_id": row.room_id,
            "network": row.network,
            "cached_events": cached_events,
            "initial_items": initial,
            "initial_kinds": initial_kinds,
            "after_items": visible_count(&items),
            "after_kinds": kind_counts(&items),
            "pages": pages,
            "hit_start": hit_start,
        }));
        drop(timeline);
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        for entry in &out {
            println!(
                "{} [{}] cache_events={} initial={} {} -> after={} {} (pages={}, start={})",
                entry["room_id"].as_str().unwrap_or("?"),
                entry["network"].as_str().unwrap_or("?"),
                entry["cached_events"],
                entry["initial_items"],
                entry["initial_kinds"],
                entry["after_items"],
                entry["after_kinds"],
                entry["pages"],
                entry["hit_start"],
            );
        }
    }
    Ok(())
}

/// Rows the app's mapper turns into visible content (everything else becomes a
/// hidden row).
fn visible_count(
    items: &matrix_sdk_ui::eyeball_im::Vector<
        std::sync::Arc<matrix_sdk_ui::timeline::TimelineItem>,
    >,
) -> usize {
    items.iter().filter(|item| !item_hidden(item)).count()
}

fn item_hidden(item: &matrix_sdk_ui::timeline::TimelineItem) -> bool {
    use matrix_sdk_ui::timeline::{MsgLikeKind, TimelineItemContent, VirtualTimelineItem};
    if let Some(virtual_item) = item.as_virtual() {
        return !matches!(
            virtual_item,
            VirtualTimelineItem::DateDivider(_)
                | VirtualTimelineItem::ReadMarker
                | VirtualTimelineItem::TimelineStart
        );
    }
    let Some(event) = item.as_event() else {
        return true;
    };
    !match event.content() {
        TimelineItemContent::MsgLike(msglike) => matches!(
            msglike.kind,
            MsgLikeKind::Message(_)
                | MsgLikeKind::Sticker(_)
                | MsgLikeKind::Redacted
                | MsgLikeKind::UnableToDecrypt(_)
        ),
        TimelineItemContent::MembershipChange(_) => true,
        _ => false,
    }
}

fn kind_counts(
    items: &matrix_sdk_ui::eyeball_im::Vector<
        std::sync::Arc<matrix_sdk_ui::timeline::TimelineItem>,
    >,
) -> std::collections::BTreeMap<String, usize> {
    use matrix_sdk_ui::timeline::{MsgLikeKind, TimelineItemContent, VirtualTimelineItem};
    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    for item in items {
        let key = if let Some(virtual_item) = item.as_virtual() {
            match virtual_item {
                VirtualTimelineItem::DateDivider(_) => "divider".to_owned(),
                VirtualTimelineItem::ReadMarker => "read_marker".to_owned(),
                VirtualTimelineItem::TimelineStart => "start".to_owned(),
            }
        } else if let Some(event) = item.as_event() {
            match event.content() {
                TimelineItemContent::MsgLike(msglike) => match &msglike.kind {
                    MsgLikeKind::Message(_) => "message".to_owned(),
                    MsgLikeKind::Sticker(_) => "sticker".to_owned(),
                    MsgLikeKind::Redacted => "redacted".to_owned(),
                    MsgLikeKind::UnableToDecrypt(_) => "utd".to_owned(),
                    other => format!("msglike:{other:?}")
                        .split(['{', ' ', '('])
                        .next()
                        .unwrap_or("msglike")
                        .to_owned(),
                },
                TimelineItemContent::MembershipChange(_) => "membership".to_owned(),
                other => format!("{other:?}")
                    .split(['{', ' ', '('])
                    .next()
                    .unwrap_or("other")
                    .to_owned(),
            }
        } else {
            "unknown".to_owned()
        };
        *counts.entry(key).or_default() += 1;
    }
    counts
}

fn apply_diff<T: Clone>(
    items: &mut matrix_sdk_ui::eyeball_im::Vector<T>,
    diff: matrix_sdk_ui::eyeball_im::VectorDiff<T>,
) {
    use matrix_sdk_ui::eyeball_im::VectorDiff;
    match diff {
        VectorDiff::Append { values } => items.extend(values),
        VectorDiff::Clear => items.clear(),
        VectorDiff::PushFront { value } => items.insert(0, value),
        VectorDiff::PushBack { value } => items.push_back(value),
        VectorDiff::PopFront => {
            items.pop_front();
        }
        VectorDiff::PopBack => {
            items.pop_back();
        }
        VectorDiff::Insert { index, value } => items.insert(index, value),
        VectorDiff::Set { index, value } => {
            if index < items.len() {
                items.set(index, value);
            }
        }
        VectorDiff::Remove { index } => {
            if index < items.len() {
                items.remove(index);
            }
        }
        VectorDiff::Truncate { length } => items.truncate(length),
        VectorDiff::Reset { values } => *items = values,
    }
}

async fn cmd_import_keys(file: std::path::PathBuf) -> Result<()> {
    let config = Config::from_env()?;
    if !file.exists() {
        bail!("no such file: {}", file.display());
    }
    let opened = open_session(config).await?;
    let _ = settle_e2ee(&opened.client).await;
    let passphrase = rpassword::prompt_password("Key export passphrase (hidden): ")?;
    if passphrase.is_empty() {
        bail!("an empty passphrase is not a valid export passphrase");
    }
    println!("Importing room keys from {}…", file.display());
    let result = opened
        .client
        .encryption()
        .import_room_keys(file.clone(), &passphrase)
        .await
        .context("importing the room-key export")?;
    println!(
        "Imported {} of {} room keys into the local crypto store.",
        result.imported_count, result.total_count
    );
    if result.imported_count < result.total_count {
        println!(
            "The remaining {} sessions were already present locally (or could not be decrypted \
             with this passphrase/algorithm).",
            result.total_count - result.imported_count
        );
    }
    // Flush any pending to-device work (the import may trigger a backup upload)
    // before the runtime is dropped.
    let _ = booplet_core::eventcache::sync_once_retaining(
        &opened.client,
        matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_secs(5)),
    )
    .await;
    let _ = settle_e2ee(&opened.client).await;
    println!("Done. Open the app (or run `booplet inbox-report`) to see decrypted history.");
    Ok(())
}

async fn cmd_media_report(room_id: String, limit: u32) -> Result<()> {
    use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
    use matrix_sdk::ruma::api::Metadata as _;
    use matrix_sdk::ruma::events::room::{EncryptedFile, MediaSource};
    use serde_json::Value;

    let config = Config::from_env()?;
    let opened = open_session(config).await?;
    let _ = settle_e2ee(&opened.client).await;
    let _ = booplet_core::eventcache::sync_once_retaining(
        &opened.client,
        matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_secs(10)),
    )
    .await;
    let room_id = matrix_sdk::ruma::RoomId::parse(&room_id).context("invalid room id")?;
    let room = opened
        .client
        .get_room(&room_id)
        .context("room not in store")?;
    let mut options = matrix_sdk::room::MessagesOptions::backward();
    options.limit = limit.into();
    let messages = room.messages(options).await.context("fetching history")?;

    let versions = opened.client.supported_versions().await.ok();
    let auth_media = versions.as_ref().is_some_and(|v| {
        matrix_sdk::ruma::api::client::authenticated_media::get_content::v1::Request::PATH_BUILDER
            .is_supported(v)
    });
    println!(
        "{} events (newest first); authenticated media endpoints: {}",
        messages.chunk.len(),
        if auth_media { "yes" } else { "no" }
    );

    async fn check(
        client: matrix_sdk::Client,
        label: &str,
        source: MediaSource,
        format: MediaFormat,
    ) -> String {
        let params = MediaRequestParameters { source, format };
        match client.media().get_media_content(&params, false).await {
            Ok(bytes) => format!("{label}: ok ({} bytes)", bytes.len()),
            Err(e) => format!("{label}: ERR {e}"),
        }
    }

    for event in messages.chunk {
        let Ok(raw) = serde_json::to_value(event.kind.raw()) else {
            continue;
        };
        let content = raw.get("content").cloned().unwrap_or(Value::Null);
        if content.get("msgtype").and_then(Value::as_str) != Some("m.image") {
            continue;
        }
        let info = content.get("info").cloned().unwrap_or(Value::Null);
        let file: Option<EncryptedFile> = content
            .get("file")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        let url = content
            .get("url")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let has_thumb_file = info.get("thumbnail_file").is_some();
        let has_thumb_url = info.get("thumbnail_url").is_some();
        let w = info
            .get("w")
            .and_then(Value::as_u64)
            .unwrap_or(512)
            .min(512) as u32;
        let h = info
            .get("h")
            .and_then(Value::as_u64)
            .unwrap_or(512)
            .min(512) as u32;
        println!(
            "image: file={} url={} thumb_url={} thumb_file={} mime={:?} {}x{} size={:?}",
            file.is_some(),
            url.is_some(),
            has_thumb_url,
            has_thumb_file,
            info.get("mimetype").and_then(Value::as_str),
            w,
            h,
            info.get("size").and_then(Value::as_u64),
        );
        let settings = MediaThumbnailSettings::new(
            matrix_sdk::ruma::UInt::from(w.max(16)),
            matrix_sdk::ruma::UInt::from(h.max(16)),
        );
        if let Some(file) = file {
            let encrypted = MediaSource::Encrypted(Box::new(file));
            println!(
                "  {}",
                check(
                    opened.client.clone(),
                    "thumb(encrypted)",
                    encrypted.clone(),
                    MediaFormat::Thumbnail(settings)
                )
                .await
            );
            println!(
                "  {}",
                check(
                    opened.client.clone(),
                    "full(encrypted)",
                    encrypted,
                    MediaFormat::File
                )
                .await
            );
        } else if let Some(url) = url {
            let plain = MediaSource::Plain(url.into());
            println!(
                "  {}",
                check(
                    opened.client.clone(),
                    "thumb(plain)",
                    plain.clone(),
                    MediaFormat::Thumbnail(settings)
                )
                .await
            );
            println!(
                "  {}",
                check(
                    opened.client.clone(),
                    "full(plain)",
                    plain,
                    MediaFormat::File
                )
                .await
            );
        }
        if let Some(thumb) = info
            .get("thumbnail_file")
            .and_then(|value| serde_json::from_value::<EncryptedFile>(value.clone()).ok())
        {
            println!(
                "  {}",
                check(
                    opened.client.clone(),
                    "thumb(thumbnail_file)",
                    MediaSource::Encrypted(Box::new(thumb)),
                    MediaFormat::File
                )
                .await
            );
        }
    }
    Ok(())
}

/// One room's UTD scan.
struct UtdScan {
    messages: usize,
    utd: std::collections::BTreeSet<String>,
}

/// Build a live timeline for `room`, paginate `pages` times, and collect the
/// event ids of UTD items and the number of visible message rows.
async fn scan_room_utds(
    client: &matrix_sdk::Client,
    room: &matrix_sdk::Room,
    pages: usize,
    raw: bool,
) -> Result<UtdScan> {
    use futures_util::StreamExt;
    if raw {
        // Server-backed history: no event cache, so an old decrypted copy cannot
        // mask a genuinely missing key.
        use matrix_sdk::deserialized_responses::TimelineEventKind;
        use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent, AnySyncTimelineEvent};
        let mut messages = 0usize;
        let mut utd = std::collections::BTreeSet::new();
        let mut from: Option<String> = None;
        for _ in 0..pages {
            let mut options = matrix_sdk::room::MessagesOptions::backward();
            options.limit = 100u32.into();
            options.from = from.clone();
            let response = room.messages(options).await.context("history page")?;
            for event in &response.chunk {
                match &event.kind {
                    TimelineEventKind::UnableToDecrypt { .. } => {
                        messages += 1;
                        if let Some(event_id) = event.event_id() {
                            utd.insert(event_id.to_string());
                        }
                    }
                    kind => {
                        let is_message = matches!(
                            kind.raw().deserialize(),
                            Ok(AnySyncTimelineEvent::MessageLike(
                                AnySyncMessageLikeEvent::RoomMessage(_)
                            )) | Ok(AnySyncTimelineEvent::MessageLike(
                                AnySyncMessageLikeEvent::Sticker(_)
                            ))
                        );
                        if is_message {
                            messages += 1;
                        }
                    }
                }
            }
            from = response.end;
            if from.is_none() {
                break;
            }
        }
        let _ = client;
        return Ok(UtdScan { messages, utd });
    }
    use matrix_sdk_ui::eyeball_im::Vector;
    use matrix_sdk_ui::timeline::{MsgLikeKind, TimelineItem, TimelineItemContent};

    let timeline = matrix_sdk_ui::timeline::TimelineBuilder::new(room)
        .with_focus(matrix_sdk_ui::timeline::TimelineFocus::Live {
            hide_threaded_events: false,
        })
        .build()
        .await
        .context("building the timeline")?;
    let (mut items, mut stream) = timeline.subscribe().await;
    for _ in 0..pages {
        let hit = timeline.paginate_backwards(30).await.unwrap_or(true);
        if let Ok(Some(diffs)) =
            tokio::time::timeout(std::time::Duration::from_secs(8), stream.next()).await
        {
            for diff in diffs {
                apply_diff(&mut items, diff);
            }
        }
        if hit {
            break;
        }
    }
    let mut messages = 0usize;
    let mut utd = std::collections::BTreeSet::new();
    for item in items.iter() {
        let Some(event) = item.as_event() else {
            continue;
        };
        if let TimelineItemContent::MsgLike(msglike) = event.content() {
            match &msglike.kind {
                MsgLikeKind::Message(_) | MsgLikeKind::Sticker(_) | MsgLikeKind::Redacted => {
                    messages += 1;
                }
                MsgLikeKind::UnableToDecrypt(_) => {
                    messages += 1;
                    if let Some(event_id) = event.event_id() {
                        utd.insert(event_id.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    let _ = client;
    drop(timeline);
    Ok(UtdScan { messages, utd })
}

async fn cmd_utd_watch(
    room: Option<String>,
    rooms: usize,
    pages: usize,
    wait: u64,
    raw: bool,
) -> Result<()> {
    let config = Config::from_env()?;
    let cache = booplet_core::roomlist::cache_path(&config);
    let rows = booplet_core::roomlist::load_cache(&cache);
    let opened = open_session(config).await?;
    let _ = settle_e2ee(&opened.client).await;
    let _ = booplet_core::eventcache::sync_once_retaining(
        &opened.client,
        matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_secs(10)),
    )
    .await;

    let targets: Vec<matrix_sdk::Room> = if let Some(room_id) = room {
        let room_id = matrix_sdk::ruma::RoomId::parse(&room_id).context("invalid room id")?;
        vec![
            opened
                .client
                .get_room(&room_id)
                .context("room not in store")?,
        ]
    } else {
        let mut rows: Vec<_> = rows.into_iter().filter(|row| row.in_inbox()).collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.ts_ms));
        rows.truncate(rooms);
        rows.into_iter()
            .filter_map(|row| {
                matrix_sdk::ruma::RoomId::parse(&row.room_id)
                    .ok()
                    .and_then(|id| opened.client.get_room(&id))
            })
            .collect()
    };

    let mut before = Vec::new();
    for room in &targets {
        before.push(scan_room_utds(&opened.client, room, pages, raw).await?);
        let scan = before.last().unwrap();
        println!(
            "before: {} messages, {} UTD ({})",
            scan.messages,
            scan.utd.len(),
            room.room_id()
        );
    }

    if wait > 0 {
        println!(
            "syncing for {wait}s to receive room keys from your other verified devices \
             (keep Fractal open)…"
        );
        let mut settings = matrix_sdk::config::SyncSettings::default()
            .timeout(std::time::Duration::from_secs(10))
            .set_presence(matrix_sdk::ruma::presence::PresenceState::Offline);
        let mut filter = matrix_sdk::ruma::api::client::filter::FilterDefinition::default();
        filter.room.timeline.limit = Some(1u32.into());
        settings = settings.filter(
            matrix_sdk::ruma::api::client::sync::sync_events::v3::Filter::FilterDefinition(filter),
        );
        // Retain every window's events: this process exits afterwards and must
        // not leave the shared sync token ahead of the event cache.
        let _ = opened.client.event_cache().subscribe();
        let mut stream = Box::pin(opened.client.sync_stream(settings).await);
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(wait);
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                next = futures_util::StreamExt::next(&mut stream) => {
                    match next {
                        Some(Ok(response)) => {
                            booplet_core::eventcache::retain_events(&opened.client, &response)
                                .await;
                        }
                        Some(Err(_)) | None => break,
                    }
                }
            }
        }
        println!("sync window closed; rescanning");
    } else {
        return Ok(());
    }

    for (room, scan_before) in targets.iter().zip(before) {
        let after = scan_room_utds(&opened.client, room, pages, raw).await?;
        let resolved = scan_before.utd.difference(&after.utd).count();
        println!(
            "after:  {} messages, {} UTD, {} resolved, {} still UTD ({})",
            after.messages,
            after.utd.len(),
            resolved,
            after.utd.len(),
            room.room_id()
        );
    }
    Ok(())
}

async fn cmd_logout() -> Result<()> {
    let config = Config::from_env()?;
    let had_session = session::load(&config).await?.is_some();
    if had_session {
        let record = session::load(&config)
            .await?
            .expect("session checked above");
        let client = build_client(&config, &record).await.context(
            "could not open the session to log this device out on the server; \
             stop any running `booplet verify` / booplet instance and try again",
        )?;
        logout(&client).await?;
        drop(client);
        session::delete(&config).await?;
    }
    config.remove_stores()?;
    if had_session {
        println!(
            "Logged out; this device was removed on the server and the local session and \
             encrypted stores are gone."
        );
        println!("Next: run `booplet login`, then `booplet verify`.");
    } else {
        println!("No local session; removed any leftover encrypted stores.");
    }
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
        for line in booplet_core::report::account_data_stats(&opened.client).await {
            println!("  {line}");
        }
        for line in booplet_core::report::dump_rooms(&opened.client, 300).await {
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

async fn cmd_inbox_report(
    process_start: Instant,
    sample: usize,
    idle: u64,
    fresh: bool,
    preview_all: bool,
    timeline_check: bool,
    json: bool,
) -> Result<()> {
    use booplet_core::roomlist::{ClassicRoomList, RoomDiff, RoomRow};
    use booplet_core::util::{proc_rss_kb, truncate_chars};

    let config = Config::from_env()?;
    let opened = open_session(config).await?;
    let open_ms = process_start.elapsed().as_millis() as u64;

    // Same setup order as the app: settle E2EE (device keys/backup) before
    // decrypting previews, then reuse the persisted classic sync token.
    let status = settle_e2ee(&opened.client).await;
    if fresh {
        reset_classic_sync_token(&opened.client).await?;
    }
    let (inventory, _) =
        booplet_core::report::load_bridge_inventory_for_client(&opened.client, &opened.record)
            .await;
    let direct_rooms = booplet_core::report::load_direct_rooms(&opened.client).await;
    let known_bridges = inventory.bridge_ids();

    // A smoke report should not sit in a 30 s long poll when nothing changed.
    let mut list = ClassicRoomList::new(
        opened.client.clone(),
        &opened.config,
        known_bridges,
        direct_rooms,
    )
    .with_options(booplet_core::roomlist::ClassicOptions {
        sync_timeout: std::time::Duration::from_secs(5),
        force_initial_sync: fresh,
        ..Default::default()
    });

    // 1. Warm start: local row cache, no network and no store round-trips.
    let cache_started = Instant::now();
    let cached = list.load_cached();
    let cache_ms = cache_started.elapsed().as_millis() as u64;
    let cached_rows = cached.iter().map(RoomDiff::len).sum::<usize>();
    let first_paint_ms = process_start.elapsed().as_millis() as u64;

    // 2. Reconcile with the local Matrix store.
    let store_started = Instant::now();
    let store_diffs = list.reconcile_store().await;
    let store_ms = store_started.elapsed().as_millis() as u64;
    let store_changes = store_diffs.len();

    // 3. One read-only classic `/sync` request (incremental on a warm start).
    let sync_started = Instant::now();
    let outcome = list.sync_once().await?;
    let sync_ms = sync_started.elapsed().as_millis() as u64;
    let sync_diffs = outcome.diffs.len();
    let bridge_state_from_sync = outcome.inventory.is_some();

    // 4. Previews for the first screen plus the sampled rows. Read-only
    //    `GET /rooms/{id}/messages`, bounded concurrency.
    let preview_started = Instant::now();
    let mut preview_changes = 0usize;
    let batch = sample.max(booplet_core::roomlist::FIRST_SCREEN_ROWS);
    loop {
        let diffs = list.prefetch_previews(batch).await;
        if diffs.is_empty() {
            break;
        }
        preview_changes += diffs.len();
        if !preview_all {
            break;
        }
    }
    let preview_ms = preview_started.elapsed().as_millis() as u64;

    let rows: Vec<RoomRow> = list.model().snapshot();
    let order: Vec<&RoomRow> = rows.iter().filter(|row| row.in_inbox()).take(40).collect();
    let visible: Vec<&RoomRow> = rows.iter().filter(|row| row.in_inbox()).collect();
    let hidden = rows.iter().filter(|row| row.hidden).count();
    let visible_not_hidden = rows.iter().filter(|row| !row.hidden).count();
    let archived = rows.iter().filter(|row| row.archived).count();
    let low_priority = rows.iter().filter(|row| row.low_priority).count();
    let pinned = rows.iter().filter(|row| row.pinned).count();
    let unread_rooms = visible
        .iter()
        .filter(|row| row.unread_messages > 0 || row.marked_unread)
        .count();
    let utd = visible.iter().filter(|row| row.preview_utd).count();
    let with_preview = visible.iter().filter(|row| row.preview.is_some()).count();
    let missing_preview = visible.iter().filter(|row| !row.has_preview()).count();
    let networks = booplet_core::roomlist::network_counts(&rows);

    let mut samples: Vec<&RoomRow> = visible.clone();
    samples.sort_by_key(|row| {
        (
            std::cmp::Reverse(row.network.is_some()),
            std::cmp::Reverse(row.ts_ms),
        )
    });
    samples.truncate(sample);

    // Prove matrix-sdk-ui's Timeline still works without SSS: build a live
    // timeline for the newest sampled room, back-page once, and count rows.
    // No receipts/typing are sent (receipt tracking is off in this builder).
    let mut timeline_rows: Option<(usize, usize)> = None;
    if timeline_check
        && let Some(row) = samples.first()
        && let Ok(room_id) = matrix_sdk::ruma::RoomId::parse(&row.room_id)
        && let Some(room) = opened.client.get_room(&room_id)
        && let Ok(timeline) = matrix_sdk_ui::timeline::TimelineBuilder::new(&room)
            .build()
            .await
    {
        use futures_util::StreamExt;
        let (items, mut stream) = timeline.subscribe().await;
        let initial = items.len();
        let _ = timeline.paginate_backwards(20).await;
        let mut after = initial;
        if let Ok(Some(diffs)) =
            tokio::time::timeout(std::time::Duration::from_secs(5), stream.next()).await
        {
            after += diffs.iter().map(timeline_diff_len).sum::<usize>();
        }
        timeline_rows = Some((initial, after));
        drop(timeline);
    }

    let rss = proc_rss_kb();
    let total_ms = process_start.elapsed().as_millis() as u64;

    if json {
        let value = serde_json::json!({
            "user_id": opened.record.user_id,
            "sync": "classic",
            "presence": "offline",
            "recovery": status.recovery_state,
            "bridges": inventory.bridges.iter().map(|bridge| serde_json::json!({
                "network": bridge.network,
                "state": bridge.state,
                "logins": bridge.login_count,
            })).collect::<Vec<_>>(),
            "bridge_accounts": inventory.accounts.len(),
            "bridge_state_from_sync": bridge_state_from_sync,
            "rows": rows.len(),
            "visible_inbox": visible.len(),
            "visible_not_hidden": visible_not_hidden,
            "hidden": hidden,
            "archived": archived,
            "low_priority": low_priority,
            "pinned": pinned,
            "unread_rooms": unread_rooms,
            "preview_utd": utd,
            "preview_body": with_preview,
            "preview_missing": missing_preview,
            "networks": networks.iter().map(|(name, count)| serde_json::json!({
                "network": name,
                "rooms": count,
            })).collect::<Vec<_>>(),
            "timings_ms": {
                "open": open_ms,
                "cache": cache_ms,
                "first_paint": first_paint_ms,
                "store_reconcile": store_ms,
                "first_sync": sync_ms,
                "previews": preview_ms,
                "total": total_ms,
            },
            "diffs": {
                "cached_rows": cached_rows,
                "store_changes": store_changes,
                "sync_changes": sync_diffs,
                "preview_changes": preview_changes,
            },
            "timeline_rows": timeline_rows.map(|(initial, after)| serde_json::json!({
                "initial": initial,
                "after_back_page": after,
            })),
            "rss_kb": rss.map(|(rss, _)| rss),
            "peak_rss_kb": rss.map(|(_, peak)| peak),
            "sample": samples.iter().map(|row| serde_json::json!({
                "room_id": row.room_id,
                "name": row.name,
                "network": row.network,
                "unread": row.unread_messages,
                "pinned": row.pinned,
                "state": preview_state(row),
                "preview": row.preview,
                "ts_ms": row.ts_ms,
            })).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        println!("Booplet inbox report (classic /sync, presence offline)");
        println!("user:        {}", opened.record.user_id);
        println!("recovery:    {}", status.recovery_state);
        let bridges = inventory
            .bridges
            .iter()
            .map(|bridge| format!("{} {}", bridge.network, bridge.state))
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "bridges:     {} bridges / {} accounts [{}] (com.beeper.bridge_state; account data in this sync: {})",
            inventory.bridges.len(),
            inventory.accounts.len(),
            bridges,
            if bridge_state_from_sync {
                "yes"
            } else {
                "no change"
            }
        );
        println!();
        println!(
            "Rooms: {} rows  {} visible inbox ({} not hidden)  {} hidden  {} archived  {} low priority  {} pinned  {} unread",
            rows.len(),
            visible.len(),
            visible_not_hidden,
            hidden,
            archived,
            low_priority,
            pinned,
            unread_rooms
        );
        println!(
            "Previews (visible): {} body  {} utd  {} missing",
            with_preview, utd, missing_preview
        );
        println!();
        println!("Timings");
        println!("  open session      {:>8.2} s", open_ms as f64 / 1000.0);
        println!(
            "  cache load        {:>8.2} s  ({} rows) -> first paint {:.2} s",
            cache_ms as f64 / 1000.0,
            cached_rows,
            first_paint_ms as f64 / 1000.0
        );
        println!(
            "  store reconcile   {:>8.2} s  ({} changes)",
            store_ms as f64 / 1000.0,
            store_changes
        );
        println!(
            "  first sync        {:>8.2} s  ({} changes)",
            sync_ms as f64 / 1000.0,
            sync_diffs
        );
        println!(
            "  preview fill      {:>8.2} s  ({} changes)",
            preview_ms as f64 / 1000.0,
            preview_changes
        );
        println!("  total             {:>8.2} s", total_ms as f64 / 1000.0);
        if let Some((rss, peak)) = rss {
            println!("Memory");
            println!("  RSS               {:>8.1} MB", rss as f64 / 1024.0);
            println!("  peak RSS          {:>8.1} MB", peak as f64 / 1024.0);
        }
        println!();
        println!("Network (visible inbox)");
        for (network, count) in &networks {
            println!("  {:<18} {:>4} rooms", network, count);
        }
        println!();
        println!("Inbox order (pinned first, then newest real message)");
        for (index, row) in order.iter().enumerate() {
            let (kind, latest_ts) = inbox_latest_event(&opened.client, &row.room_id);
            println!(
                "  {:>2}. {:<46} pin={:<5} sort_ts={:>13} preview_ts={:>13} latest={kind}@{latest_ts}",
                index + 1,
                row.room_id,
                row.pinned,
                row.ts_ms,
                row.preview_ts_ms.unwrap_or(0),
            );
        }
        if let Some((initial, after)) = timeline_rows {
            println!();
            println!(
                "Timeline (newest sample): {initial} initial rows, {after} after one back-page"
            );
        }
        println!();
        println!("Sample rows");
        for (index, row) in samples.iter().enumerate() {
            let preview = row
                .preview
                .as_deref()
                .map(|body| truncate_chars(body, 44))
                .unwrap_or_default();
            let flags = [
                row.unread_messages
                    .gt(&0)
                    .then(|| format!("{} unread", row.unread_messages)),
                row.pinned.then(|| "pinned".to_owned()),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
            println!(
                "  {:>2}. {:<24} {:<14} {:<10} {:<12} {}",
                index + 1,
                truncate_chars(&row.name, 24),
                row.network.as_deref().unwrap_or("-"),
                preview_state(row),
                flags,
                preview
            );
        }
    }

    if idle > 0 {
        println!();
        println!("Idling {idle}s…");
        tokio::time::sleep(std::time::Duration::from_secs(idle)).await;
        if let Some((rss, peak)) = proc_rss_kb() {
            println!(
                "RSS after {idle}s idle: {:.1} MB (peak {:.1} MB)",
                rss as f64 / 1024.0,
                peak as f64 / 1024.0
            );
        }
    }
    Ok(())
}

fn timeline_diff_len<T>(diff: &matrix_sdk_ui::eyeball_im::VectorDiff<T>) -> usize {
    use matrix_sdk_ui::eyeball_im::VectorDiff;
    match diff {
        VectorDiff::Append { values } | VectorDiff::Reset { values } => values.len(),
        VectorDiff::PushFront { .. }
        | VectorDiff::PushBack { .. }
        | VectorDiff::Insert { .. }
        | VectorDiff::Set { .. } => 1,
        _ => 0,
    }
}

/// Type and timestamp of the SDK's latest suitable event (the same value the
/// inbox preview falls back to). Used by `inbox-report` to show why a row has
/// its sort key.
fn inbox_latest_event(client: &matrix_sdk::Client, room_id: &str) -> (String, i64) {
    use matrix_sdk_base::latest_event::LatestEventValue;

    let Some(room) = matrix_sdk::ruma::RoomId::parse(room_id)
        .ok()
        .and_then(|id| client.get_room(&id))
    else {
        return ("missing".to_owned(), 0);
    };
    match room.latest_event() {
        LatestEventValue::Remote(event) => {
            let kind = serde_json::to_value(event.kind.raw())
                .ok()
                .and_then(|value| {
                    value
                        .get("type")
                        .and_then(|t| t.as_str())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| "unknown".to_owned());
            (
                kind,
                event.timestamp.map(|t| u64::from(t.0) as i64).unwrap_or(0),
            )
        }
        LatestEventValue::RemoteInvite { timestamp, .. } => (
            "m.room.member (invite)".to_owned(),
            u64::from(timestamp.0) as i64,
        ),
        LatestEventValue::LocalIsSending(_)
        | LatestEventValue::LocalHasBeenSent { .. }
        | LatestEventValue::LocalCannotBeSent(_) => ("local echo".to_owned(), 0),
        LatestEventValue::None => ("none".to_owned(), 0),
    }
}

fn preview_state(row: &booplet_core::roomlist::RoomRow) -> &'static str {
    if row.preview_utd {
        "utd"
    } else if row.preview.is_some() {
        if row.preview_decrypted {
            "decrypted"
        } else {
            "plaintext"
        }
    } else {
        "none"
    }
}
