//! Everything that differs between macOS, Windows and Linux.

use std::net::{IpAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn home() -> PathBuf {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name).map_or_else(std::env::temp_dir, PathBuf::from)
}

/// The system's folder for things shared with others; empty if there is none.
pub fn public_folder() -> PathBuf {
    let folder = match std::env::var_os("PUBLIC") {
        Some(p) if cfg!(windows) => p.into(),
        _ => home().join("Public"),
    };
    if folder.is_dir() { folder } else { PathBuf::new() }
}

pub fn settings_file() -> PathBuf {
    if let Some(p) = std::env::var_os("RETRO_FTP_SETTINGS") {
        return p.into();
    }
    let dir = if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Retro FTP Server")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map_or_else(home, PathBuf::from).join("Retro FTP Server")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home().join(".config"))
            .join("retro-ftp-server")
    };
    dir.join("settings.json")
}

/// A new file only this user can read. On Windows the profile folder it goes
/// into is already private.
pub fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

pub fn open_folder(path: &Path) -> std::io::Result<()> {
    let program = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    };
    let mut child = Command::new(program).arg(path).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// The system's own (proportional, monospace) fonts. Linux has no fixed place
/// for them, so egui's are used there.
pub fn fonts() -> [PathBuf; 2] {
    if cfg!(windows) {
        let dir = std::env::var_os("WINDIR").map_or_else(|| "C:\\Windows".into(), PathBuf::from).join("Fonts");
        [dir.join("segoeui.ttf"), dir.join("consola.ttf")]
    } else if cfg!(target_os = "macos") {
        ["/System/Library/Fonts/SFNS.ttf".into(), "/System/Library/Fonts/SFNSMono.ttf".into()]
    } else {
        Default::default()
    }
}

/// IPv4 addresses other devices can reach, the likeliest first: real network
/// cards before VPNs and virtual machines, then the one that leads outside.
pub fn addresses() -> Vec<String> {
    // Connecting a UDP socket sends nothing; it only picks the route.
    let primary = UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("192.0.2.1:9").and_then(|()| s.local_addr()))
        .map(|a| a.ip())
        .ok();
    const VIRTUAL: [&str; 14] = [
        "utun", "tun", "tap", "wg", "ppp", "tailscale", "zt", "docker", "br-", "veth", "virbr", "vmnet", "bridge", "vbox",
    ];
    let mut found: Vec<(bool, bool, String, String)> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local() => Some((
                VIRTUAL.iter().any(|v| i.name.starts_with(v)),
                Some(IpAddr::V4(ip)) != primary,
                i.name.clone(),
                ip.to_string(),
            )),
            _ => None,
        })
        .collect();
    found.sort();
    if let (true, Some(ip)) = (found.is_empty(), primary.filter(|ip| !ip.is_loopback() && !ip.is_unspecified())) {
        return vec![ip.to_string()];
    }
    found.into_iter().map(|f| f.3).collect()
}

/// Holds off idle sleep until dropped. The helper programs also end by
/// themselves when this process does, even after a crash.
#[cfg(unix)]
pub struct Awake(std::process::Child);

#[cfg(unix)]
impl Awake {
    pub fn new() -> Option<Self> {
        let pid = std::process::id().to_string();
        let mut command = if cfg!(target_os = "macos") {
            let mut c = Command::new("/usr/bin/caffeinate");
            c.args(["-i", "-w", &pid]);
            c
        } else {
            let mut c = Command::new("systemd-inhibit");
            c.args(["--what=idle:sleep", "--who=Retro FTP Server", "--why=Sharing files"])
                .args(["tail", "-f", "/dev/null", &format!("--pid={pid}")]);
            c
        };
        command.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().ok().map(Self)
    }
}

#[cfg(unix)]
impl Drop for Awake {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Belongs to the calling thread, so it is made and dropped by the window's.
#[cfg(windows)]
pub struct Awake;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn SetThreadExecutionState(flags: u32) -> u32;
}

#[cfg(windows)]
impl Awake {
    pub fn new() -> Option<Self> {
        // ES_CONTINUOUS | ES_SYSTEM_REQUIRED
        (unsafe { SetThreadExecutionState(0x8000_0001) } != 0).then_some(Self)
    }
}

#[cfg(windows)]
impl Drop for Awake {
    fn drop(&mut self) {
        unsafe { SetThreadExecutionState(0x8000_0000) };
    }
}
