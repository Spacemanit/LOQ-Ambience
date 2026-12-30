use crate::config::UpdateInfo;
use crate::ipc::{daemon_is_running, send_request, IpcRequest};
use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::thread;
use std::time::Duration;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO_API_LATEST: &str =
    "https://api.github.com/repos/Spacemanit/LOQ-Ambience/releases/latest";
const MAX_ASSET_BYTES: u64 = 128 * 1024 * 1024;

static TLS_INIT: Once = Once::new();

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize)]
struct LatestRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub enum InstallMethod {
    LinuxArchPkg,
    LinuxDeb,
    LinuxRpm,
    LinuxTarball {
        target_exe: PathBuf,
        needs_sudo: bool,
    },
    WindowsMsi,
    WindowsPortableZip {
        target_exe: PathBuf,
    },
}

impl InstallMethod {
    pub fn label(&self) -> &'static str {
        match self {
            InstallMethod::LinuxArchPkg => "Arch Linux package (.pkg.tar.zst)",
            InstallMethod::LinuxDeb => "Debian / Ubuntu package (.deb)",
            InstallMethod::LinuxRpm => "Fedora / openSUSE / RHEL package (.rpm)",
            InstallMethod::LinuxTarball { needs_sudo: true, .. } => {
                "Linux binary (tar.gz, via sudo)"
            }
            InstallMethod::LinuxTarball {
                needs_sudo: false, ..
            } => "Linux user binary (tar.gz)",
            InstallMethod::WindowsMsi => "Windows MSI installer (.msi)",
            InstallMethod::WindowsPortableZip { .. } => "Windows portable binary (.zip)",
        }
    }

    pub(crate) fn select_asset<'a>(&self, assets: &'a [ReleaseAsset]) -> Option<&'a ReleaseAsset> {
        assets.iter().find(|asset| {
            let name = asset.name.as_str();
            match self {
                InstallMethod::LinuxArchPkg => name.ends_with(".pkg.tar.zst"),
                InstallMethod::LinuxDeb => name.ends_with("_amd64.deb") || name.ends_with(".deb"),
                InstallMethod::LinuxRpm => {
                    name.ends_with(".x86_64.rpm") || name.ends_with(".rpm")
                }
                InstallMethod::LinuxTarball { .. } => {
                    name.contains("linux-gnu") && name.ends_with(".tar.gz")
                }
                InstallMethod::WindowsMsi => name.ends_with(".msi"),
                InstallMethod::WindowsPortableZip { .. } => {
                    name.contains("windows") && name.ends_with(".zip")
                }
            }
        })
    }
}

fn ensure_tls_provider() {
    TLS_INIT.call_once(|| {
        // Use ring rather than aws-lc-rs so cross-platform builds stay free of CMake/NASM deps.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn http_agent(timeout_secs: u64) -> ureq::Agent {
    ensure_tls_provider();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .user_agent(format!("loq-ambience/{CURRENT_VERSION}"))
        .build();
    config.into()
}

pub fn parse_semver(version: &str) -> Option<(u64, u64, u64)> {
    let clean = version.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

pub fn parse_sha256sums(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(hash_raw) = parts.next() else {
            continue;
        };
        let Some(name_raw) = parts.next() else {
            continue;
        };
        let hash = hash_raw.trim().to_ascii_lowercase();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let name = name_raw.trim().trim_start_matches('*').trim_start_matches("./");
        if !name.is_empty() {
            map.insert(name.to_string(), hash);
        }
    }
    map
}

fn fetch_latest_release(timeout_secs: u64) -> Result<LatestRelease> {
    let agent = http_agent(timeout_secs);
    let mut resp = agent
        .get(REPO_API_LATEST)
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("Failed to contact GitHub Releases API")?;
    let body = resp
        .body_mut()
        .read_to_string()
        .context("Failed to read GitHub Releases response")?;
    let release: LatestRelease =
        serde_json::from_str(&body).context("Failed to parse GitHub Releases metadata")?;
    Ok(release)
}

/// Checks GitHub Releases and returns `Some(UpdateInfo)` only when a newer version is available.
pub fn check_latest_release() -> Result<Option<UpdateInfo>> {
    let release = fetch_latest_release(8)?;
    let latest = release.tag_name.trim_start_matches(['v', 'V']).to_string();
    if is_newer_version(&latest, CURRENT_VERSION) {
        Ok(Some(UpdateInfo {
            current_version: CURRENT_VERSION.to_string(),
            latest_version: latest,
            release_url: release.html_url,
        }))
    } else {
        Ok(None)
    }
}

/// Removes leftover `.old` executables left by a prior Windows portable self-update.
pub fn cleanup_stale_update_artifacts() {
    #[cfg(windows)]
    {
        if let Ok(exe) = std::env::current_exe() {
            let old = old_exe_path(&exe);
            if old.exists() {
                let _ = fs::remove_file(old);
            }
        }
    }
}

#[cfg(windows)]
fn old_exe_path(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_os_string();
    name.push(".old");
    PathBuf::from(name)
}

pub fn detect_install_method() -> InstallMethod {
    let exe = std::env::current_exe()
        .and_then(|p| fs::canonicalize(&p).or(Ok(p)))
        .unwrap_or_else(|_| PathBuf::from("loq-ambience"));

    #[cfg(target_os = "linux")]
    {
        detect_linux_install_method(&exe)
    }
    #[cfg(windows)]
    {
        detect_windows_install_method(&exe)
    }
}

#[cfg(target_os = "linux")]
fn detect_linux_install_method(exe: &Path) -> InstallMethod {
    let exe_str = exe.to_string_lossy();
    let in_system_bin = exe_str.starts_with("/usr/bin/") || exe_str.starts_with("/bin/");

    if in_system_bin {
        if command_succeeds("pacman", &["-Qo", &exe_str]) {
            return InstallMethod::LinuxArchPkg;
        }
        if command_succeeds("dpkg", &["-S", &exe_str]) {
            return InstallMethod::LinuxDeb;
        }
        if command_succeeds("rpm", &["-qf", &exe_str]) {
            return InstallMethod::LinuxRpm;
        }
    }

    let parent = exe.parent().unwrap_or_else(|| Path::new("."));
    let writable = dir_is_writable(parent);
    InstallMethod::LinuxTarball {
        target_exe: exe.to_path_buf(),
        needs_sudo: !writable,
    }
}

#[cfg(target_os = "linux")]
fn command_succeeds(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".loq-ambience-write-test-{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(windows)]
fn detect_windows_install_method(exe: &Path) -> InstallMethod {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

    let lower = exe.to_string_lossy().to_ascii_lowercase();
    let in_program_files = lower.contains(r"\program files\loq ambience\")
        || lower.contains(r"\program files (x86)\loq ambience\");

    let mut size = 0u32;
    let has_msi_reg = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"Software\LOQ Ambience"),
            w!("Path"),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
        .is_ok()
            && size > 2
    };

    if in_program_files && has_msi_reg {
        InstallMethod::WindowsMsi
    } else {
        InstallMethod::WindowsPortableZip {
            target_exe: exe.to_path_buf(),
        }
    }
}

fn download_text(url: &str) -> Result<String> {
    let agent = http_agent(30);
    let mut resp = agent
        .get(url)
        .call()
        .with_context(|| format!("Failed to download {url}"))?;
    resp.body_mut()
        .read_to_string()
        .with_context(|| format!("Failed to read response from {url}"))
}

fn download_file_with_sha256(url: &str, dest: &Path) -> Result<(u64, String)> {
    let agent = http_agent(120);
    let resp = agent
        .get(url)
        .call()
        .with_context(|| format!("Failed to download {url}"))?;

    let mut reader = resp.into_body().into_reader().take(MAX_ASSET_BYTES + 1);
    let mut file =
        File::create(dest).with_context(|| format!("Failed to create {}", dest.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_ASSET_BYTES {
            bail!("Downloaded asset exceeds maximum allowed size (128 MiB)");
        }
        file.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
    }
    file.flush()?;

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok((total, hex))
}

fn verify_sha256(expected: &str, actual: &str, asset_name: &str) -> Result<()> {
    if !expected.eq_ignore_ascii_case(actual) {
        bail!(
            "SHA-256 verification FAILED for {asset_name}!\n  expected: {expected}\n  actual  : {actual}\nAborting update for safety."
        );
    }
    Ok(())
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create() -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("loq-ambience-update-{}", std::process::id()));
        if dir.exists() {
            let _ = fs::remove_dir_all(&dir);
        }
        fs::create_dir_all(&dir)
            .with_context(|| format!("Failed to create temp directory {}", dir.display()))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stop_daemon_if_running() -> bool {
    if !daemon_is_running() {
        return false;
    }
    println!("Stopping running background daemon...");
    let _ = send_request(&IpcRequest::Stop);
    for _ in 0..40 {
        if !daemon_is_running() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    true
}

fn restart_daemon(exe: &Path) {
    println!("Restarting background daemon...");
    let mut cmd = Command::new(exe);
    cmd.args(["daemon", "--detach"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Err(e) = cmd.status() {
        println!("Note: Could not auto-restart daemon ({e}). Launch `loq-ambience` manually.");
    }
}

/// Interactive CLI/terminal updater: checks GitHub Releases, verifies SHA-256 against
/// `SHA256SUMS.txt`, auto-detects the OS install method, and installs the update.
pub fn run_update(check_only: bool, force: bool) -> Result<()> {
    println!("Checking GitHub Releases for updates (current: v{CURRENT_VERSION})...");
    let release = fetch_latest_release(15)?;
    let latest = release.tag_name.trim_start_matches(['v', 'V']);
    let newer = is_newer_version(latest, CURRENT_VERSION);

    if !newer && !force {
        println!("LOQ Ambience is already up to date (v{CURRENT_VERSION}).");
        return Ok(());
    }

    if newer {
        println!("New release available: v{CURRENT_VERSION} -> v{latest}");
        println!("Release page: {}", release.html_url);
    } else {
        println!("Reinstalling v{latest} (--force)...");
    }

    let method = detect_install_method();
    println!("Detected install method: {}", method.label());

    if check_only {
        println!("Run `loq-ambience update` to download and install.");
        return Ok(());
    }

    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .ok_or_else(|| anyhow!("Release v{latest} is missing SHA256SUMS.txt; refusing unverified update"))?;

    let target_asset = method
        .select_asset(&release.assets)
        .ok_or_else(|| {
            anyhow!(
                "No matching release package found for {} in v{latest}",
                method.label()
            )
        })?;

    println!("Fetching SHA256SUMS.txt...");
    let sums_text = download_text(&sums_asset.browser_download_url)?;
    let sums = parse_sha256sums(&sums_text);
    let expected_hash = sums.get(&target_asset.name).ok_or_else(|| {
        anyhow!(
            "SHA256SUMS.txt does not contain a checksum for {}; aborting for safety",
            target_asset.name
        )
    })?;

    let tmp = TempDirGuard::create()?;
    let download_path = tmp.path().join(&target_asset.name);
    println!("Downloading {}...", target_asset.name);
    let (bytes, actual_hash) =
        download_file_with_sha256(&target_asset.browser_download_url, &download_path)?;
    println!(
        "Downloaded {:.2} MiB — verifying SHA-256...",
        bytes as f64 / (1024.0 * 1024.0)
    );
    verify_sha256(expected_hash, &actual_hash, &target_asset.name)?;
    println!("SHA-256 verified OK ({})", &actual_hash[..16]);

    let was_running = stop_daemon_if_running();

    #[cfg(target_os = "linux")]
    let restart_exe = install_linux_update(&method, &download_path, tmp.path())?;
    #[cfg(windows)]
    let restart_exe = install_windows_update(&method, &download_path, tmp.path())?;

    if was_running {
        if let Some(exe) = restart_exe {
            restart_daemon(&exe);
        }
    }

    println!("Updated LOQ Ambience to v{latest}!");
    Ok(())
}

#[cfg(target_os = "linux")]
fn install_linux_update(
    method: &InstallMethod,
    downloaded: &Path,
    tmp_dir: &Path,
) -> Result<Option<PathBuf>> {
    use std::os::unix::fs::PermissionsExt;

    match method {
        InstallMethod::LinuxArchPkg => {
            println!("Installing Arch package via sudo pacman -U...");
            let status = Command::new("sudo")
                .args(["pacman", "-U", "--noconfirm"])
                .arg(downloaded)
                .status()
                .context("Failed to run sudo pacman -U")?;
            if !status.success() {
                bail!("pacman -U exited with status {status}");
            }
            Ok(Some(PathBuf::from("/usr/bin/loq-ambience")))
        }
        InstallMethod::LinuxDeb => {
            println!("Installing Debian package via sudo apt-get...");
            let status = Command::new("sudo")
                .args(["apt-get", "install", "-y", "--allow-downgrades"])
                .arg(downloaded)
                .status()
                .or_else(|_| {
                    Command::new("sudo")
                        .args(["dpkg", "-i"])
                        .arg(downloaded)
                        .status()
                })
                .context("Failed to install .deb package")?;
            if !status.success() {
                bail!("Debian package installer exited with status {status}");
            }
            Ok(Some(PathBuf::from("/usr/bin/loq-ambience")))
        }
        InstallMethod::LinuxRpm => {
            println!("Installing RPM package...");
            let status = if command_succeeds("which", &["dnf"]) {
                Command::new("sudo")
                    .args(["dnf", "install", "-y"])
                    .arg(downloaded)
                    .status()
            } else if command_succeeds("which", &["zypper"]) {
                Command::new("sudo")
                    .args(["zypper", "--non-interactive", "install", "--allow-unsigned-rpm"])
                    .arg(downloaded)
                    .status()
            } else {
                Command::new("sudo")
                    .args(["rpm", "-Uvh", "--replacepkgs"])
                    .arg(downloaded)
                    .status()
            }
            .context("Failed to install .rpm package")?;
            if !status.success() {
                bail!("RPM package installer exited with status {status}");
            }
            Ok(Some(PathBuf::from("/usr/bin/loq-ambience")))
        }
        InstallMethod::LinuxTarball {
            target_exe,
            needs_sudo,
        } => {
            let extracted = extract_linux_binary(downloaded, tmp_dir)?;
            fs::set_permissions(&extracted, fs::Permissions::from_mode(0o755))?;
            if *needs_sudo {
                println!(
                    "Installing updated binary to {} (requires sudo)...",
                    target_exe.display()
                );
                let status = Command::new("sudo")
                    .args(["install", "-Dm755"])
                    .arg(&extracted)
                    .arg(target_exe)
                    .status()
                    .context("Failed to run sudo install")?;
                if !status.success() {
                    bail!("sudo install exited with status {status}");
                }
            } else {
                let parent = target_exe.parent().unwrap_or_else(|| Path::new("."));
                let staged =
                    parent.join(format!(".loq-ambience.new.{}", std::process::id()));
                fs::copy(&extracted, &staged).with_context(|| {
                    format!("Failed to stage binary at {}", staged.display())
                })?;
                fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
                fs::rename(&staged, target_exe).with_context(|| {
                    let _ = fs::remove_file(&staged);
                    format!("Failed to replace {}", target_exe.display())
                })?;
                println!("Replaced binary at {}", target_exe.display());
            }
            Ok(Some(target_exe.clone()))
        }
        _ => bail!("Unsupported install method on Linux"),
    }
}

#[cfg(target_os = "linux")]
fn extract_linux_binary(archive_path: &Path, tmp_dir: &Path) -> Result<PathBuf> {
    let file = File::open(archive_path)?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        if path.file_name().and_then(|n| n.to_str()) == Some("loq-ambience")
            && entry.header().entry_type().is_file()
        {
            let dest = tmp_dir.join("loq-ambience");
            let mut out = File::create(&dest)?;
            std::io::copy(&mut entry, &mut out)?;
            out.flush()?;
            return Ok(dest);
        }
    }
    bail!("Archive did not contain a `loq-ambience` executable")
}

#[cfg(windows)]
fn install_windows_update(
    method: &InstallMethod,
    downloaded: &Path,
    tmp_dir: &Path,
) -> Result<Option<PathBuf>> {
    match method {
        InstallMethod::WindowsMsi => {
            println!("Launching Windows Installer (MSI) upgrade...");
            let status = Command::new("msiexec.exe")
                .arg("/i")
                .arg(downloaded)
                .status()
                .context("Failed to launch msiexec.exe")?;
            if !status.success() {
                bail!("Windows Installer exited with status {status}");
            }
            let exe = std::env::current_exe().ok();
            Ok(exe)
        }
        InstallMethod::WindowsPortableZip { target_exe } => {
            let extracted = extract_windows_binary(downloaded, tmp_dir)?;
            let old = old_exe_path(target_exe);
            if old.exists() {
                let _ = fs::remove_file(&old);
            }
            fs::rename(target_exe, &old).with_context(|| {
                format!(
                    "Failed to move running binary {} -> {}",
                    target_exe.display(),
                    old.display()
                )
            })?;
            if let Err(err) = fs::copy(&extracted, target_exe) {
                let _ = fs::rename(&old, target_exe);
                return Err(err)
                    .with_context(|| format!("Failed to write updated {}", target_exe.display()));
            }
            println!("Replaced binary at {}", target_exe.display());
            Ok(Some(target_exe.clone()))
        }
        _ => bail!("Unsupported install method on Windows"),
    }
}

#[cfg(windows)]
fn extract_windows_binary(zip_path: &Path, tmp_dir: &Path) -> Result<PathBuf> {
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file).context("Invalid Windows release ZIP archive")?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name()?.into_owned();
        if Path::new(&name)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("loq-ambience.exe"))
        {
            let dest = tmp_dir.join("loq-ambience.exe");
            let mut out = File::create(&dest)?;
            std::io::copy(&mut entry, &mut out)?;
            out.flush()?;
            return Ok(dest);
        }
    }
    bail!("ZIP archive did not contain `loq-ambience.exe`")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_and_comparison() {
        assert_eq!(parse_semver("v0.3.0"), Some((0, 3, 0)));
        assert_eq!(parse_semver("0.2.1-rc1"), Some((0, 2, 1)));
        assert_eq!(parse_semver("invalid"), None);
        assert!(is_newer_version("v0.3.0", "0.2.0"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.2.0", "0.2.0"));
        assert!(!is_newer_version("v0.1.9", "0.2.0"));
    }

    #[test]
    fn parses_sha256sums_lines_and_rejects_malformed() {
        let raw = "\
f670815d30842ddd3239aefa0000000000000000000000000000000000000001  loq-ambience-0.3.0-1-x86_64.pkg.tar.zst\r\n\
A8F801F8F0CE3CD9235FC8AF0000000000000000000000000000000000000002 *./loq-ambience-v0.3.0-x86_64-windows.msi\n\
short  bad.bin\n\
# comment line\n";
        let map = parse_sha256sums(raw);
        assert_eq!(map.len(), 2);
        assert_eq!(
            map.get("loq-ambience-0.3.0-1-x86_64.pkg.tar.zst").map(String::as_str),
            Some("f670815d30842ddd3239aefa0000000000000000000000000000000000000001")
        );
        assert_eq!(
            map.get("loq-ambience-v0.3.0-x86_64-windows.msi").map(String::as_str),
            Some("a8f801f8f0ce3cd9235fc8af0000000000000000000000000000000000000002")
        );
    }

    #[test]
    fn verify_sha256_detects_mismatches() {
        let h = "a".repeat(64);
        assert!(verify_sha256(&h, &h.to_uppercase(), "pkg").is_ok());
        assert!(verify_sha256(&h, &"b".repeat(64), "pkg").is_err());
    }

    #[test]
    fn selects_expected_asset_per_install_method() {
        let assets: Vec<ReleaseAsset> = [
            "loq-ambience_0.3.0_amd64.deb",
            "loq-ambience-0.3.0-1.x86_64.rpm",
            "loq-ambience-0.3.0-1-x86_64.pkg.tar.zst",
            "loq-ambience-v0.3.0-x86_64-unknown-linux-gnu.tar.gz",
            "loq-ambience-v0.3.0-x86_64-windows.msi",
            "loq-ambience-v0.3.0-x86_64-pc-windows-msvc.zip",
            "SHA256SUMS.txt",
        ]
        .into_iter()
        .map(|name| ReleaseAsset {
            name: name.to_string(),
            browser_download_url: format!("https://example.invalid/{name}"),
        })
        .collect();

        assert_eq!(
            InstallMethod::LinuxArchPkg.select_asset(&assets).unwrap().name,
            "loq-ambience-0.3.0-1-x86_64.pkg.tar.zst"
        );
        assert_eq!(
            InstallMethod::LinuxDeb.select_asset(&assets).unwrap().name,
            "loq-ambience_0.3.0_amd64.deb"
        );
        assert_eq!(
            InstallMethod::LinuxRpm.select_asset(&assets).unwrap().name,
            "loq-ambience-0.3.0-1.x86_64.rpm"
        );
        assert_eq!(
            InstallMethod::LinuxTarball {
                target_exe: PathBuf::from("/tmp/loq-ambience"),
                needs_sudo: false,
            }
            .select_asset(&assets)
            .unwrap()
            .name,
            "loq-ambience-v0.3.0-x86_64-unknown-linux-gnu.tar.gz"
        );
        assert_eq!(
            InstallMethod::WindowsMsi.select_asset(&assets).unwrap().name,
            "loq-ambience-v0.3.0-x86_64-windows.msi"
        );
        assert_eq!(
            InstallMethod::WindowsPortableZip {
                target_exe: PathBuf::from("loq-ambience.exe"),
            }
            .select_asset(&assets)
            .unwrap()
            .name,
            "loq-ambience-v0.3.0-x86_64-pc-windows-msvc.zip"
        );
    }
}
