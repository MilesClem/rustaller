use crate::command::{
    CommandError, CommandInput, CommandRunner, CommandSpec, OutputMode, capture_checked,
    run_checked,
};
use crate::fsutil::replace_config as atomic_replace;
use crate::host::sources::{DEBIAN_ARCHIVE as DEFAULT_ARCHIVE, DEBIAN_SECURITY_ARCHIVE};
use crate::model::{InstallPlan, PlanError, Target};
use crate::postinstall::required_kernel;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

const ARCHIVE_KEYRING: &str = "/usr/share/keyrings/debian-archive-keyring.gpg";
const INRELEASE_MAX_BYTES: u64 = 2 * 1024 * 1024;
const PACKAGES_XZ_MAX_BYTES: u64 = 64 * 1024 * 1024;
const PACKAGES_XZ_PATH: &str = "main/binary-amd64/Packages.xz";
const MINBASE_MARKERS: &[&str] = &["apt", "base-files", "bash", "dpkg"];

#[derive(Debug)]
pub enum DebianError {
    InvalidCodename,
    InvalidArchive,
    UnavailableKernel,
    MissingPackages(Vec<String>),
    Command(CommandError),
    Filesystem(io::Error),
}

impl fmt::Display for DebianError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCodename => f.write_str("Invalid Debian stable codename."),
            Self::InvalidArchive => f.write_str("Invalid Debian archive URL."),
            Self::UnavailableKernel => f.write_str("Selected Debian kernel package or initramfs dependencies are unavailable in this release."),
            Self::MissingPackages(packages) => write!(f, "Authenticated Debian base archive lacks required amd64 packages: {}", packages.join(", ")),
            Self::Command(error) => write!(f, "Debian: {error}"),
            Self::Filesystem(error) => write!(f, "Debian configuration write failed: {error}"),
        }
    }
}

impl std::error::Error for DebianError {}

pub fn validate_codename(codename: &str) -> Result<(), DebianError> {
    if !codename.is_empty() && codename.bytes().all(|byte| byte.is_ascii_lowercase()) {
        Ok(())
    } else {
        Err(DebianError::InvalidCodename)
    }
}

fn validate_archive(archive: &str) -> Result<(), DebianError> {
    if archive.len() > "https://".len()
        && archive.starts_with("https://")
        && archive
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._~:/-".contains(&byte))
    {
        Ok(())
    } else {
        Err(DebianError::InvalidArchive)
    }
}

pub fn apt_sources_text(codename: &str, archive: Option<&str>) -> Result<String, DebianError> {
    validate_codename(codename)?;
    let archive = archive.unwrap_or(DEFAULT_ARCHIVE);
    validate_archive(archive)?;
    Ok(format!(
        "# Debian stable repositories\ndeb {archive} {codename} main contrib non-free non-free-firmware\ndeb {archive} {codename}-updates main contrib non-free non-free-firmware\ndeb {DEBIAN_SECURITY_ARCHIVE} {codename}-security main contrib non-free non-free-firmware\n"
    ))
}

pub fn write_apt_sources(
    root: &Path,
    codename: &str,
    archive: Option<&str>,
) -> Result<(), DebianError> {
    let contents = apt_sources_text(codename, archive)?;
    let apt = root.join("etc/apt");
    let sources = apt.join("sources.list");
    fs::create_dir_all(apt.join("sources.list.d")).map_err(DebianError::Filesystem)?;
    atomic_replace(&sources, contents.as_bytes()).map_err(DebianError::Filesystem)?;
    remove_if_exists(&apt.join("sources.list.d/debian.sources")).map_err(DebianError::Filesystem)
}

pub fn apt_package_list_for_plan(
    plan: &InstallPlan,
    firmware_packages: &[String],
) -> Result<Vec<String>, PlanError> {
    let configuration = super::packages::configuration_for_plan(plan, Target::Debian)?;
    let mut packages = vec![
        "ca-certificates".to_owned(),
        "systemd-sysv".to_owned(),
        "openssh-server".to_owned(),
        plan.system.root_filesystem.maintenance_package().to_owned(),
        configuration.kernel.to_owned(),
        "dosfstools".to_owned(),
        "initramfs-tools".to_owned(),
        "iproute2".to_owned(),
        "dhcpcd".to_owned(),
    ];
    if plan.account_name() != "root" {
        packages.push("sudo".to_owned());
    }
    packages.extend(firmware_packages.iter().cloned());
    packages.extend(configuration.extra_packages.into_iter().map(str::to_owned));
    Ok(packages)
}

/// Authenticate the selected base archive with the Debian archive keyring
/// (`gpgv` on `InRelease` + SHA-256 verification of `Packages.xz`) and stream
/// package availability directly from the compressed index without unpacking
/// ~55 MiB to `/run` tmpfs or invoking debootstrap's single-threaded Perl
/// solver before erasure.
pub(super) fn prepare_packages(
    runner: &mut impl CommandRunner,
    work: &Path,
    codename: &str,
    packages: &[String],
) -> Result<(), DebianError> {
    validate_codename(codename)?;
    if !Path::new(ARCHIVE_KEYRING).is_file() {
        return Err(DebianError::Filesystem(io::Error::other(
            "authenticated Debian archive keyring is missing",
        )));
    }
    let directory = work.join("debian-index-check");
    fs::create_dir(&directory).map_err(DebianError::Filesystem)?;
    let result = (|| {
        let inrelease = directory.join("InRelease");
        let verified = directory.join("Release.verified");
        let gnupg_home = directory.join("gnupg");
        let packages_xz = directory.join("Packages.xz");
        let wanted_file = directory.join("wanted-packages");
        fs::create_dir(&gnupg_home).map_err(DebianError::Filesystem)?;
        fs::set_permissions(&gnupg_home, fs::Permissions::from_mode(0o700))
            .map_err(DebianError::Filesystem)?;

        let inrelease_url = format!("{DEFAULT_ARCHIVE}/dists/{codename}/InRelease");
        download_asset(
            runner,
            &inrelease_url,
            &inrelease,
            INRELEASE_MAX_BYTES,
            "debian-prewipe-fetch-inrelease",
        )?;

        let verify_cmd = super::install::command(
            "gpg",
            [
                OsStr::new("--batch"),
                OsStr::new("--homedir"),
                gnupg_home.as_os_str(),
                OsStr::new("--no-default-keyring"),
                OsStr::new("--keyring"),
                OsStr::new(ARCHIVE_KEYRING),
                OsStr::new("--status-fd=1"),
                OsStr::new("--output"),
                verified.as_os_str(),
                OsStr::new("--decrypt"),
                inrelease.as_os_str(),
            ],
            "debian-prewipe-verify-inrelease",
        )
        .stdout_mode(OutputMode::Capture)
        .stderr_mode(OutputMode::Capture);
        let verify_out = capture_checked(runner, &verify_cmd).map_err(DebianError::Command)?;
        let status = std::str::from_utf8(&verify_out).unwrap_or("");
        if !valid_debian_signature(status) {
            return Err(DebianError::Filesystem(io::Error::other(
                "Debian InRelease signature failed keyring authentication",
            )));
        }

        let verified_text = fs::read_to_string(&verified).map_err(DebianError::Filesystem)?;
        let (expected_sha256, expected_size) = parse_inrelease_packages_xz(&verified_text)
            .ok_or_else(|| {
                DebianError::Filesystem(io::Error::other(
                    "authenticated Debian InRelease lacks a valid amd64 Packages.xz SHA256 entry",
                ))
            })?;

        let packages_url = format!("{DEFAULT_ARCHIVE}/dists/{codename}/{PACKAGES_XZ_PATH}");
        download_asset(
            runner,
            &packages_url,
            &packages_xz,
            expected_size,
            "debian-prewipe-fetch-packages-index",
        )?;
        verify_sha256_file(&packages_xz, &expected_sha256, expected_size)?;

        let mut expected = packages.iter().cloned().collect::<BTreeSet<_>>();
        for marker in MINBASE_MARKERS {
            expected.insert((*marker).to_owned());
        }
        let wanted_body = expected
            .iter()
            .map(|name| format!("Package: {name}\n"))
            .collect::<String>();
        crate::fsutil::atomic_replace(&wanted_file, wanted_body.as_bytes(), 0o600)
            .map_err(DebianError::Filesystem)?;

        let decompress = super::install::command(
            "xz",
            [OsStr::new("-dc"), OsStr::new("--"), packages_xz.as_os_str()],
            "debian-prewipe-decompress-packages",
        )
        .env("XZ_DEFAULTS", "");
        let filter = super::install::command(
            "grep",
            [
                OsStr::new("-F"),
                OsStr::new("-x"),
                OsStr::new("-f"),
                wanted_file.as_os_str(),
            ],
            "debian-prewipe-match-packages",
        )
        .env("LC_ALL", "C")
        .stdout_mode(OutputMode::Capture);
        let pipe = runner
            .run_pipeline(&[decompress, filter])
            .map_err(|error| {
                DebianError::Command(CommandError::Start {
                    program: OsString::from("xz | grep"),
                    error,
                })
            })?;
        if !matches!(pipe.statuses.as_slice(), [Some(0), Some(0) | Some(1)]) {
            return Err(DebianError::Filesystem(io::Error::other(
                "Debian Packages.xz streaming verification failed",
            )));
        }

        let matched = std::str::from_utf8(&pipe.stdout).map_err(|_| {
            DebianError::Filesystem(io::Error::other(
                "Debian Packages index output is not valid UTF-8",
            ))
        })?;
        for line in matched.lines() {
            if let Some(package) = line.strip_prefix("Package: ") {
                expected.remove(package);
            }
        }
        if expected.is_empty() {
            Ok(())
        } else {
            Err(DebianError::MissingPackages(expected.into_iter().collect()))
        }
    })();
    let cleanup = fs::remove_dir_all(&directory).map_err(DebianError::Filesystem);
    result.and(cleanup)
}

fn download_asset<R: CommandRunner>(
    runner: &mut R,
    url: &str,
    path: &Path,
    limit: u64,
    phase: &str,
) -> Result<(), DebianError> {
    let args = vec![
        OsString::from("--disable"),
        "--fail".into(),
        "--silent".into(),
        "--show-error".into(),
        "--location".into(),
        "--proto".into(),
        "=https".into(),
        "--proto-redir".into(),
        "=https".into(),
        "--connect-timeout".into(),
        "15".into(),
        "--max-time".into(),
        "300".into(),
        "--retry".into(),
        "2".into(),
        "--max-filesize".into(),
        limit.to_string().into(),
        "--output".into(),
        path.as_os_str().to_owned(),
        url.into(),
    ];
    run_checked(
        runner,
        &super::install::command("curl", args, phase)
            .deadline(Duration::from_secs(330))
            .capture_limit(64 * 1024)
            .stderr_mode(OutputMode::Capture),
    )
    .map_err(DebianError::Command)?;
    let metadata = fs::symlink_metadata(path).map_err(DebianError::Filesystem)?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > limit {
        return Err(DebianError::Filesystem(io::Error::other(
            "downloaded Debian metadata payload has unexpected size",
        )));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(DebianError::Filesystem)
}

fn verify_sha256_file(
    path: &Path,
    expected_hex: &str,
    expected_size: u64,
) -> Result<(), DebianError> {
    let mut file = fs::File::open(path).map_err(DebianError::Filesystem)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let count = file.read(&mut buffer).map_err(DebianError::Filesystem)?;
        if count == 0 {
            break;
        }
        total = total.checked_add(count as u64).ok_or_else(|| {
            DebianError::Filesystem(io::Error::other("Debian Packages.xz size overflowed"))
        })?;
        hash.update(&buffer[..count]);
    }
    if total != expected_size {
        return Err(DebianError::Filesystem(io::Error::other(
            "Debian Packages.xz byte length differs from signed InRelease",
        )));
    }
    let digest = format!("{:x}", hash.finalize());
    if !digest.eq_ignore_ascii_case(expected_hex) {
        return Err(DebianError::Filesystem(io::Error::other(
            "Debian Packages.xz SHA-256 digest differs from signed InRelease",
        )));
    }
    Ok(())
}

pub(crate) fn valid_debian_signature(status: &str) -> bool {
    if status.lines().any(|line| {
        [
            "BADSIG",
            "ERRSIG",
            "EXPKEYSIG",
            "EXPSIG",
            "REVKEYSIG",
            "KEYEXPIRED",
            "NO_PUBKEY",
        ]
        .iter()
        .any(|bad| line.starts_with(&format!("[GNUPG:] {bad} ")))
    }) {
        return false;
    }
    let valid_sigs = status
        .lines()
        .filter(|line| line.starts_with("[GNUPG:] VALIDSIG "))
        .count();
    let good_sigs = status
        .lines()
        .filter(|line| line.starts_with("[GNUPG:] GOODSIG "))
        .count();
    valid_sigs >= 1 && good_sigs >= 1
}

pub(crate) fn parse_inrelease_packages_xz(contents: &str) -> Option<(String, u64)> {
    let mut in_sha256 = false;
    let mut found: Option<(String, u64)> = None;
    for line in contents.lines() {
        let trimmed = line.trim_end_matches('\r');
        if !in_sha256 {
            if trimmed == "SHA256:" {
                in_sha256 = true;
            }
            continue;
        }
        if !trimmed.starts_with([' ', '\t']) {
            break;
        }
        let mut fields = trimmed.split_ascii_whitespace();
        let (Some(digest), Some(size_str), Some(path), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if path != PACKAGES_XZ_PATH {
            continue;
        }
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let size = size_str.parse::<u64>().ok()?;
        if size == 0 || size > PACKAGES_XZ_MAX_BYTES || found.is_some() {
            return None;
        }
        found = Some((digest.to_ascii_lowercase(), size));
    }
    found
}

pub(super) fn bootstrap_checked(
    runner: &mut impl CommandRunner,
    root: &Path,
    work: &Path,
    codename: &str,
) -> Result<(), DebianError> {
    validate_codename(codename)?;
    if !Path::new(ARCHIVE_KEYRING).is_file() {
        return Err(DebianError::Filesystem(io::Error::other(
            "authenticated Debian archive keyring is missing",
        )));
    }
    let args = vec![
        OsString::from("--arch=amd64"),
        "--variant=minbase".into(),
        "--force-check-gpg".into(),
        format!("--keyring={ARCHIVE_KEYRING}").into(),
        "--include=ca-certificates".into(),
        codename.into(),
        root.as_os_str().to_owned(),
        DEFAULT_ARCHIVE.into(),
    ];
    let mut bootstrap = super::install::command("debootstrap", args, "debian-verified-minbase")
        .deadline(Duration::from_secs(2 * 3600));
    if Path::new(super::install::LIVE_TRANSPORT_CA).is_file() {
        let wgetrc = work.join("debootstrap-wgetrc");
        crate::fsutil::atomic_replace(
            &wgetrc,
            format!("ca_certificate = {}\n", super::install::LIVE_TRANSPORT_CA).as_bytes(),
            0o600,
        )?;
        bootstrap = bootstrap.env("WGETRC", wgetrc);
    }
    run_checked(runner, &bootstrap).map_err(DebianError::Command)
}

impl From<io::Error> for DebianError {
    fn from(error: io::Error) -> Self {
        Self::Filesystem(error)
    }
}

/// Configure native Debian kernel and initramfs scripts for regular files on
/// FAT32. Preserve unrelated settings; enforce one unambiguous assignment.
pub fn configure_fat32_boot(root: &Path) -> Result<(), DebianError> {
    use crate::shared::configure::{read_config, validate_planned_file, validate_root};
    validate_root(root)
        .map_err(|_| DebianError::Filesystem(io::Error::other("invalid target root")))?;
    let path = root.join("etc/kernel-img.conf");
    validate_planned_file(&path)
        .map_err(|_| DebianError::Filesystem(io::Error::other("unsafe kernel-img.conf")))?;
    let existing = read_config(&path)
        .map_err(|_| DebianError::Filesystem(io::Error::other("invalid kernel-img.conf")))?;
    let mut contents = existing
        .lines()
        .filter(|line| {
            *line != "# Rustaller: FAT32 /boot uses versioned regular files."
                && !line
                    .split_once('=')
                    .is_some_and(|(key, _)| matches!(key.trim(), "do_symlinks" | "link_in_boot"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if !contents.is_empty() {
        contents.push('\n');
    }
    contents.push_str("# Rustaller: FAT32 /boot uses versioned regular files.\ndo_symlinks = no\nlink_in_boot = no\n");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(DebianError::Filesystem)?;
    }
    atomic_replace(&path, contents.as_bytes()).map_err(DebianError::Filesystem)
}

pub fn install_apt_packages<R: CommandRunner>(
    runner: &mut R,
    root: &Path,
    packages: &[String],
) -> Result<(), DebianError> {
    let update = CommandSpec::new(
        "chroot",
        [
            root.as_os_str(),
            std::ffi::OsStr::new("apt-get"),
            std::ffi::OsStr::new("update"),
            std::ffi::OsStr::new("-o"),
            std::ffi::OsStr::new("APT::Update::Error-Mode=any"),
        ],
    )
    .phase("debian-apt-update")
    .env("DEBIAN_FRONTEND", "noninteractive")
    .stdin(CommandInput::Null)
    .stdout_mode(OutputMode::Stream)
    .stderr_mode(OutputMode::Stream);
    run_checked(runner, &update).map_err(DebianError::Command)?;

    // Debian's image packages otherwise maintain vmlinuz/initrd symlinks.
    // FAT32 /boot cannot represent them; versioned regular files remain the
    // authoritative package-owned inputs to Rustaller's immutable generations.
    configure_fat32_boot(root)?;
    let kernel = required_kernel(Target::Debian).unwrap();
    if packages
        .iter()
        .filter(|name| name.as_str() == kernel)
        .count()
        != 1
        || packages
            .iter()
            .any(|name| name != kernel && name.starts_with("linux-image-"))
    {
        return Err(DebianError::UnavailableKernel);
    }
    let mut args = vec![
        root.as_os_str().to_owned(),
        "apt-get".into(),
        "install".into(),
        "--no-install-recommends".into(),
    ];
    args.extend(packages.iter().map(Into::into));
    let mut simulation = args.clone();
    simulation.insert(2, "--simulate".into());
    run_checked(
        runner,
        &super::install::command("chroot", simulation, "debian-resolve-target-packages"),
    )
    .map_err(DebianError::Command)?;
    args.insert(3, "-y".into());
    let install = CommandSpec::new("chroot", args)
        .phase("debian-apt-install")
        .deadline(Duration::from_secs(2 * 3600))
        .env("DEBIAN_FRONTEND", "noninteractive")
        // Defer initramfs generation until after package installation so
        // linux-image postinst and initramfs-tools triggers do not build the
        // same initramfs twice before rustaller's final single generation.
        .env("INITRD", "No")
        .stdin(CommandInput::Null)
        .stdout_mode(OutputMode::Stream)
        .stderr_mode(OutputMode::Stream);
    run_checked(runner, &install).map_err(DebianError::Command)
}

pub fn bootstrap_rootfs<R: CommandRunner>(
    runner: &mut R,
    root: &Path,
    codename: &str,
    archive: Option<&str>,
) -> Result<(), DebianError> {
    validate_codename(codename)?;
    let archive = archive.unwrap_or(DEFAULT_ARCHIVE);
    validate_archive(archive)?;
    let apk_add = CommandSpec::new("apk", ["add", "debootstrap", "debian-archive-keyring"])
        .phase("debian-bootstrap-prerequisite")
        .stdin(CommandInput::Null)
        .stdout_mode(OutputMode::Stream)
        .stderr_mode(OutputMode::Stream);
    run_checked(runner, &apk_add).map_err(DebianError::Command)?;

    let command = CommandSpec::new(
        "debootstrap",
        [
            "--arch=amd64",
            "--variant=minbase",
            "--include=ca-certificates",
            "--force-check-gpg",
            &format!("--keyring={ARCHIVE_KEYRING}"),
            codename,
        ],
    )
    .phase("debian-bootstrap")
    .deadline(Duration::from_secs(2 * 3600))
    .cwd("/")
    .stdin(CommandInput::Null)
    .stdout_mode(OutputMode::Stream)
    .stderr_mode(OutputMode::Stream);
    let mut command = command;
    command.args.push(root.as_os_str().to_owned());
    command.args.push(archive.into());
    run_checked(runner, &command).map_err(DebianError::Command)
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_signed_inrelease_packages_xz_entry_strictly() {
        let digest = "a".repeat(64);
        let text = format!(
            "Suite: stable\nCodename: trixie\nMD5Sum:\n 0123456789abcdef0123456789abcdef 123 main/binary-amd64/Packages.xz\nSHA256:\n {digest} 9876543 main/binary-amd64/Packages.xz\n {} 111 main/binary-arm64/Packages.xz\nAcquire-By-Hash: yes\n",
            "b".repeat(64)
        );
        assert_eq!(
            parse_inrelease_packages_xz(&text),
            Some((digest.clone(), 9_876_543))
        );
        // Reject duplicate entries, zero size, oversized payloads, or bad hex.
        let dup = format!(
            "SHA256:\n {digest} 100 {PACKAGES_XZ_PATH}\n {digest} 100 {PACKAGES_XZ_PATH}\n"
        );
        assert_eq!(parse_inrelease_packages_xz(&dup), None);
        let bad_hex = format!("SHA256:\n {} 100 {PACKAGES_XZ_PATH}\n", "z".repeat(64));
        assert_eq!(parse_inrelease_packages_xz(&bad_hex), None);
        let too_big = format!(
            "SHA256:\n {digest} {} {PACKAGES_XZ_PATH}\n",
            PACKAGES_XZ_MAX_BYTES + 1
        );
        assert_eq!(parse_inrelease_packages_xz(&too_big), None);
    }

    #[test]
    fn validates_gpgv_debian_signature_status() {
        let good =
            "[GNUPG:] GOODSIG 1234 Debian\n[GNUPG:] VALIDSIG ABCD 2026-01-01 1 0 0 0 1 8 01 ABCD\n";
        assert!(valid_debian_signature(good));
        assert!(!valid_debian_signature(&format!(
            "{good}[GNUPG:] EXPKEYSIG 1234 Debian\n"
        )));
        assert!(!valid_debian_signature("[GNUPG:] GOODSIG 1234 Debian\n"));
        assert!(!valid_debian_signature("[GNUPG:] ERRSIG 1234 1 8 01 1 9\n"));
    }
}
