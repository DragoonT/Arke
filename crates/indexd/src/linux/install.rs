//! Installing the service (`arke --indexd install --user <uid>`, as root through `pkexec`) and
//! removing it (`uninstall`).
//!
//! - The program systemd starts as root must be one only root can change, or whoever could
//!   change it would run what they like as root at the next boot. A package's `/usr/bin/arke`
//!   is used where it is (an update of the package updates the service at its next start);
//!   another copy, in a home folder say, is copied to `/usr/local/lib/arke-indexd` first.
//! - The unit runs it with only the rights it uses ([`unit`]).

use std::io::{self, Write as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::service::Config;

pub(crate) const UNIT_PATH: &str = "/etc/systemd/system/arke-indexd.service";
const UNIT_NAME: &str = "arke-indexd.service";
/// Where a program that isn't root's is copied to.
const COPY_DIR: &str = "/usr/local/lib/arke-indexd";

/// The systemd unit that runs `program` (with `prefix`, `--indexd` in Arke's own program).
pub(crate) fn unit(program: &Path, prefix: Option<&str>) -> String {
    let command = match prefix {
        Some(prefix) => format!("\"{}\" {prefix} run", program.display()),
        None => format!("\"{}\" run", program.display()),
    };
    let program = program.display();
    format!(
        "\
[Unit]
Description=Arke index service: keeps whole-computer search up to date
Documentation=https://github.com/Koimsurai/Arke/blob/main/docs/change-journal.md
After=local-fs.target
# Arke removed without removing the service first (packages run no scripts): nothing to start.
ConditionPathExists={program}

[Service]
ExecStart={command}
Restart=on-failure
RestartSec=5
# The journals, and the socket with the service's own mounts.
StateDirectory=arke-indexd
StateDirectoryMode=0755
RuntimeDirectory=arke-indexd
RuntimeDirectoryMode=0755
# fanotify and btrfs mounts; folder handles to paths; checking paths as each user.
CapabilityBoundingSet=CAP_SYS_ADMIN CAP_DAC_READ_SEARCH CAP_SETUID CAP_SETGID
AmbientCapabilities=
NoNewPrivileges=yes
PrivateMounts=yes
ProtectSystem=strict
ProtectHome=read-only
PrivateTmp=yes
PrivateDevices=no
PrivateNetwork=yes
RestrictAddressFamilies=AF_UNIX
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
SystemCallArchitectures=native
Nice=5
IOSchedulingClass=idle
MemoryMax=1G

[Install]
WantedBy=multi-user.target
"
    )
}

/// Installs the service, or adds a user to it, and (re)starts it.
pub(crate) fn install(uid: u32, prefix: Option<&str>) -> io::Result<()> {
    need_root()?;
    let program = program()?;
    let config = Config::installed();
    std::fs::create_dir_all(&config.state)?;
    std::fs::set_permissions(&config.state, std::fs::Permissions::from_mode(0o755))?;
    add_user(&config.users(), uid)?;
    write(
        Path::new(UNIT_PATH),
        unit(&program, prefix).as_bytes(),
        0o644,
    )?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", UNIT_NAME])?;
    // Restarted: an update runs the new program, a new user is read at once.
    systemctl(&["restart", UNIT_NAME])?;
    log::info!("installed, running {}", program.display());
    Ok(())
}

/// Stops and removes the service, its copy of the program and its journals.
pub(crate) fn uninstall() -> io::Result<()> {
    need_root()?;
    if Path::new(UNIT_PATH).exists() {
        // Failing to stop it (already stopped, systemd not running) doesn't stop the removal.
        let _ = systemctl(&["disable", "--now", UNIT_NAME]);
        std::fs::remove_file(UNIT_PATH)?;
        let _ = systemctl(&["daemon-reload"]);
    }
    for dir in [Path::new(COPY_DIR), &Config::installed().state] {
        match std::fs::remove_dir_all(dir) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    Ok(())
}

fn need_root() -> io::Result<()> {
    // SAFETY: no arguments.
    if unsafe { libc::geteuid() } == 0 {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "needs to run as root",
        ))
    }
}

/// The program for systemd to run: this one where only root can change it, a copy otherwise.
fn program() -> io::Result<PathBuf> {
    let this = std::env::current_exe()?.canonicalize()?;
    if roots_alone(&this) {
        return Ok(this);
    }
    let copy = Path::new(COPY_DIR).join("arke");
    std::fs::create_dir_all(COPY_DIR)?;
    std::fs::set_permissions(COPY_DIR, std::fs::Permissions::from_mode(0o755))?;
    write(&copy, &std::fs::read(&this)?, 0o755)?;
    Ok(copy)
}

/// Whether only root can change `path`: it and every folder above are root's, and nobody else
/// may write to them.
fn roots_alone(path: &Path) -> bool {
    path.ancestors().all(|p| {
        std::fs::symlink_metadata(p).is_ok_and(|meta| meta.uid() == 0 && meta.mode() & 0o022 == 0)
    })
}

/// Adds `uid` to the users the service answers.
fn add_user(file: &Path, uid: u32) -> io::Result<()> {
    let mut users: Vec<String> = match std::fs::read_to_string(file) {
        Ok(text) => text.lines().map(|l| l.trim().to_string()).collect(),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(err),
    };
    let uid = uid.to_string();
    if !users.contains(&uid) {
        users.push(uid);
    }
    users.retain(|u| !u.is_empty());
    let mut text = users.join("\n");
    text.push('\n');
    write(file, text.as_bytes(), 0o644)
}

/// Writes a whole file through one beside it, renamed into place.
fn write(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let partial = path.with_extension("partial");
    let mut file = std::fs::File::create(&partial)?;
    file.write_all(bytes)?;
    file.set_permissions(std::fs::Permissions::from_mode(mode))?;
    file.sync_all()?;
    std::fs::rename(&partial, path)
}

fn systemctl(args: &[&str]) -> io::Result<()> {
    let status = Command::new("systemctl").args(args).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "systemctl {} failed: {status}",
            args.join(" ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_runs_the_program_with_few_rights() {
        let text = unit(Path::new("/usr/bin/arke"), Some("--indexd"));
        assert!(
            text.contains("ExecStart=\"/usr/bin/arke\" --indexd run\n"),
            "{text}"
        );
        assert!(text.contains(
            "CapabilityBoundingSet=CAP_SYS_ADMIN CAP_DAC_READ_SEARCH CAP_SETUID CAP_SETGID\n"
        ));
        assert!(text.contains("WantedBy=multi-user.target"));
        assert!(
            text.contains("ConditionPathExists=/usr/bin/arke\n"),
            "removed with Arke"
        );
        let text = unit(Path::new("/opt/x/arke-indexd"), None);
        assert!(text.contains("ExecStart=\"/opt/x/arke-indexd\" run\n"));
    }

    #[test]
    fn users_are_added_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("users");
        add_user(&file, 1000).unwrap();
        add_user(&file, 1001).unwrap();
        add_user(&file, 1000).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "1000\n1001\n");
    }

    #[test]
    fn a_program_in_a_users_folder_is_not_roots_alone() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("arke");
        std::fs::write(&program, b"x").unwrap();
        // SAFETY: no arguments.
        if unsafe { libc::geteuid() } != 0 {
            assert!(!roots_alone(&program));
        }
        assert!(roots_alone(Path::new("/")));
    }
}
