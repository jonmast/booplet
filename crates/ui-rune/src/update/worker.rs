//! The real update engine (`self-update` feature): HTTPS fetch, verify,
//! unpack, stage, swap, relaunch.
//!
//! One short-lived thread per check, with a current-thread tokio runtime for
//! `reqwest` (the same shape as `notify_desktop`). The order is fixed and every
//! step must pass before the next starts (docs/research/auto-update.md,
//! "Security"): manifest → signature → location → download with a streamed hash
//! → unzip → bundle checks → quarantine strip. A failure deletes the stage.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use super::manifest::{self, ArchiveHash, Decision};
use super::{BUNDLE_ID, BuildInfo, Config, Engine, Event, PUBLIC_KEY, Sink, Staged, install};

/// Progress is reported at most this often (bytes), so a download does not
/// wake the window for every chunk.
const PROGRESS_STEP: u64 = 1024 * 1024;

pub struct SystemEngine {
    config: Config,
    exe: PathBuf,
}

impl SystemEngine {
    /// The binary's engine, or why updates are off. Refuses test and headless
    /// runs: no test may reach the network or touch an installed app.
    pub fn start() -> Result<SystemEngine, String> {
        if crate::attachment::picker::tests_active() || crate::settings::tooling_run() {
            return Err("Updates are off in tests and tooling runs".into());
        }
        let config = super::config(&BuildInfo::current(), PUBLIC_KEY, super::target())?;
        let exe = std::env::current_exe().map_err(|e| format!("cannot find this app: {e}"))?;
        // Whatever a previous update left beside the bundle (the swapped-out
        // old app, a half download) goes now, before this run stages anything.
        if let Some(bundle) = install::bundle_of(&exe) {
            let _ = install::sweep(&bundle);
        }
        Ok(SystemEngine { config, exe })
    }
}

impl Engine for SystemEngine {
    fn check(&mut self, sink: Sink) {
        let config = self.config.clone();
        let exe = self.exe.clone();
        let spawned = std::thread::Builder::new()
            .name("booplet-update".into())
            .spawn({
                let sink = sink.clone();
                move || {
                    let runtime = match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => runtime,
                        Err(e) => {
                            sink.send(Event::Failed(format!("no runtime: {e}")));
                            return;
                        }
                    };
                    let event = match runtime.block_on(check_and_stage(&config, &exe, &sink)) {
                        Ok(Some(staged)) => Event::Ready(staged),
                        Ok(None) => Event::UpToDate,
                        Err(why) => Event::Failed(why),
                    };
                    sink.send(event);
                }
            });
        if let Err(e) = spawned {
            sink.send(Event::Failed(format!("cannot start the update check: {e}")));
        }
    }

    fn apply(&mut self, staged: &Staged, relaunch: bool) -> Result<(), String> {
        install::swap(&staged.installed, &staged.app)
            .map_err(|e| format!("could not replace the app: {e}"))?;
        if relaunch {
            std::process::Command::new("/bin/sh")
                .args(install::relaunch_args(
                    std::process::id(),
                    &staged.installed,
                ))
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| format!("installed, but could not relaunch: {e}"))?;
        }
        Ok(())
    }
}

fn client(config: &Config) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        // A redirect to plain HTTP fails instead of being followed.
        .https_only(true)
        .user_agent(format!(
            "booplet-updater/{} ({})",
            config.build, config.target
        ))
        .connect_timeout(std::time::Duration::from_secs(20))
        .timeout(std::time::Duration::from_secs(15 * 60))
        .build()
        .map_err(|e| format!("no HTTP client: {e}"))
}

async fn check_and_stage(
    config: &Config,
    exe: &Path,
    sink: &Sink,
) -> Result<Option<Staged>, String> {
    let client = client(config)?;
    let body = fetch_manifest(&client, &config.manifest_url).await?;
    let manifest = manifest::parse(&body).map_err(|e| e.to_string())?;
    let (build, asset) = match manifest::decide(
        &manifest,
        &config.channel,
        config.target,
        config.build,
        &config.key,
    ) {
        Decision::UpToDate | Decision::NoAsset => return Ok(None),
        Decision::WrongChannel => {
            return Err(format!(
                "the manifest is for channel {}, not {}",
                manifest.channel, config.channel
            ));
        }
        Decision::Rejected(why) => return Err(why),
        Decision::Install { build, asset } => (build, asset),
    };
    let bundle = match install::locate(exe) {
        install::Location::Installable(bundle) => bundle,
        other => return Err(other.problem().unwrap_or_default()),
    };
    let stage = install::staging_for(&bundle, build);
    let result = stage_build(&client, &asset, build, &stage, sink).await;
    match result {
        Ok(app) => Ok(Some(Staged {
            build,
            version: manifest.version.clone(),
            installed: bundle,
            app,
        })),
        Err(why) => {
            let _ = std::fs::remove_dir_all(&stage);
            Err(why)
        }
    }
}

async fn fetch_manifest(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("could not reach the update server ({e})"))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err("nothing has been published on this channel yet".into());
    }
    let mut response = response
        .error_for_status()
        .map_err(|e| format!("the update server answered {e}"))?;
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("the manifest download failed ({e})"))?
    {
        if body.len() + chunk.len() > manifest::MAX_MANIFEST_BYTES {
            return Err("the update manifest is too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn stage_build(
    client: &reqwest::Client,
    asset: &manifest::Asset,
    build: u64,
    stage: &Path,
    sink: &Sink,
) -> Result<PathBuf, String> {
    match std::fs::remove_dir_all(stage) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("cannot clear {}: {e}", stage.display()));
        }
        _ => {}
    }
    std::fs::create_dir_all(stage).map_err(|e| format!("cannot stage the update: {e}"))?;
    let zip = stage.join("update.zip");
    download(client, asset, build, &zip, sink).await?;
    let unpacked = stage.join("unpacked");
    std::fs::create_dir_all(&unpacked).map_err(|e| format!("cannot stage the update: {e}"))?;
    platform::unpack(&zip, &unpacked)?;
    let _ = std::fs::remove_file(&zip);
    let app = install::single_app(&unpacked)?;
    platform::check_bundle(&app, build)?;
    Ok(app)
}

async fn download(
    client: &reqwest::Client,
    asset: &manifest::Asset,
    build: u64,
    to: &Path,
    sink: &Sink,
) -> Result<(), String> {
    let mut response = client
        .get(&asset.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| format!("the download failed ({e})"))?;
    let mut file =
        std::fs::File::create(to).map_err(|e| format!("cannot write the update: {e}"))?;
    let mut hash = ArchiveHash::default();
    let mut reported = 0u64;
    sink.send(Event::Downloading {
        build,
        done: 0,
        total: asset.size,
    });
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("the download failed ({e})"))?
    {
        // Never take more than the signed size: a longer body is not the
        // archive, whatever it is.
        if hash.len() + chunk.len() as u64 > asset.size {
            return Err("the download is larger than the signed archive".into());
        }
        file.write_all(&chunk)
            .map_err(|e| format!("cannot write the update: {e}"))?;
        hash.update(&chunk);
        if hash.len() - reported >= PROGRESS_STEP {
            reported = hash.len();
            sink.send(Event::Downloading {
                build,
                done: reported,
                total: asset.size,
            });
        }
    }
    file.sync_all()
        .map_err(|e| format!("cannot write the update: {e}"))?;
    hash.matches(asset)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::OsStr;
    use std::path::Path;
    use std::process::Command;

    fn run(program: &str, args: &[&OsStr]) -> Result<String, String> {
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|e| format!("cannot run {program}: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "{program} failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// `ditto` is what packed the zip (`ditto -c -k --keepParent`), and it
    /// restores the bundle's symlinks, modes and signature exactly.
    pub fn unpack(zip: &Path, into: &Path) -> Result<(), String> {
        run(
            "/usr/bin/ditto",
            &[
                OsStr::new("-x"),
                OsStr::new("-k"),
                zip.as_os_str(),
                into.as_os_str(),
            ],
        )
        .map(|_| ())
    }

    /// The staged bundle must be ours, be the signed build, and have an intact
    /// code seal (integrity; the ed25519 signature already proved the origin).
    /// Then drop any quarantine flag so it opens without a Gatekeeper prompt.
    pub fn check_bundle(app: &Path, build: u64) -> Result<(), String> {
        let plist = app.join("Contents/Info.plist");
        let read = |key: &str| {
            run(
                "/usr/bin/plutil",
                &[
                    OsStr::new("-extract"),
                    OsStr::new(key),
                    OsStr::new("raw"),
                    OsStr::new("-o"),
                    OsStr::new("-"),
                    plist.as_os_str(),
                ],
            )
        };
        super::install::check_bundle_info(
            &read("CFBundleIdentifier")?,
            &read("CFBundleVersion")?,
            super::BUNDLE_ID,
            build,
        )?;
        run(
            "/usr/bin/codesign",
            &[
                OsStr::new("--verify"),
                OsStr::new("--deep"),
                OsStr::new("--strict"),
                app.as_os_str(),
            ],
        )?;
        // Exit status ignored: it is non-zero when there was no flag to remove.
        let _ = Command::new("/usr/bin/xattr")
            .args([
                OsStr::new("-dr"),
                OsStr::new("com.apple.quarantine"),
                app.as_os_str(),
            ])
            .output();
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::path::Path;

    pub fn unpack(_zip: &Path, _into: &Path) -> Result<(), String> {
        Err("updates install on macOS only".into())
    }

    pub fn check_bundle(_app: &Path, _build: u64) -> Result<(), String> {
        let _ = super::BUNDLE_ID;
        Err("updates install on macOS only".into())
    }
}
