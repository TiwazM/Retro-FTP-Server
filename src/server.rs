//! The FTP server: libunftp serving one folder, with every session and
//! transfer reported to a shared [`Monitor`] that the window draws.

use async_trait::async_trait;
use libunftp::options::{ActivePassiveMode, FailedLoginsBlock, FailedLoginsPolicy, SiteMd5};
use libunftp::ServerBuilder;
use std::collections::{BTreeMap, VecDeque};
use std::fmt::{self, Debug, Display};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncRead, ReadBuf};
use unftp_core::auth::{
    AuthenticationError, Authenticator, Credentials, Principal, UserDetail, UserDetailError,
    UserDetailProvider,
};
use unftp_core::storage::{Error, ErrorKind, Fileinfo, Metadata, Result as FtpResult, StorageBackend};
use unftp_sbe_fs::{Filesystem, Meta};

const LOG_LIMIT: usize = 500;

#[derive(Clone)]
pub struct Config {
    pub folder: PathBuf,
    pub port: u16,
    /// `None` lets anyone in without a password.
    pub login: Option<(String, String)>,
    pub writable: bool,
    /// Accept PORT, where the server connects back to the client.
    pub active_mode: bool,
}

// ---- What the window shows -------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Info,
    Download,
    Upload,
    Change,
    Problem,
}

#[derive(Clone)]
pub struct Entry {
    pub when: SystemTime,
    pub kind: Kind,
    pub text: String,
    pub client: String,
}

#[derive(Clone)]
pub struct Transfer {
    pub name: String,
    pub client: String,
    pub upload: bool,
    /// Zero when unknown; FTP uploads never announce their size.
    pub total: u64,
    pub done: Arc<AtomicU64>,
    pub offset: u64,
    pub started: Instant,
}

#[derive(Default)]
pub struct Activity {
    pub sessions: usize,
    pub transfers: BTreeMap<u64, Transfer>,
    pub log: VecDeque<Entry>,
    pub sent: u64,
    pub received: u64,
    next_id: u64,
}

#[derive(Clone)]
pub struct Monitor {
    activity: Arc<Mutex<Activity>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Debug for Monitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Monitor")
    }
}

impl Monitor {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self { activity: Arc::default(), wake: Arc::new(wake) }
    }

    pub fn lock(&self) -> MutexGuard<'_, Activity> {
        self.activity.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn log(&self, kind: Kind, client: &str, text: impl Into<String>) {
        {
            let mut a = self.lock();
            if a.log.len() == LOG_LIMIT {
                a.log.pop_front();
            }
            a.log.push_back(Entry {
                when: SystemTime::now(),
                kind,
                text: text.into(),
                client: client.into(),
            });
        }
        (self.wake)();
    }
}

pub fn human_bytes(n: u64) -> String {
    let mut value = n as f64;
    for unit in ["bytes", "KB", "MB", "GB"] {
        if value < 1000.0 {
            return match unit {
                "bytes" if n == 1 => "1 byte".into(),
                "bytes" => format!("{n} bytes"),
                _ => format!("{value:.1} {unit}"),
            };
        }
        value /= 1000.0;
    }
    format!("{value:.1} TB")
}

// ---- Login -----------------------------------------------------------------

/// A logged-in client. The session owns it, so dropping it means "left".
#[derive(Debug)]
pub struct Guest {
    client: String,
    monitor: Monitor,
}

impl Display for Guest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.client)
    }
}

impl UserDetail for Guest {}

impl Drop for Guest {
    fn drop(&mut self) {
        self.monitor.lock().sessions -= 1;
        self.monitor.log(Kind::Info, &self.client, "Disconnected");
    }
}

#[derive(Debug)]
struct Door {
    login: Option<(String, String)>,
    monitor: Monitor,
}

fn same(a: &str, b: &str) -> bool {
    // Compares every byte, so timing says nothing about how much matched.
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

#[async_trait]
impl Authenticator for Door {
    async fn authenticate(&self, user: &str, creds: &Credentials) -> Result<Principal, AuthenticationError> {
        let client = creds.source_ip.to_string();
        if let Some((name, password)) = &self.login {
            let given = creds.password.as_deref().unwrap_or("");
            if !(same(user, name) & same(given, password)) {
                self.monitor.log(Kind::Problem, &client, "Wrong user name or password");
                return Err(AuthenticationError::BadPassword);
            }
        }
        // The principal carries the address: it is all the next step is given.
        Ok(Principal { username: client })
    }
}

#[async_trait]
impl UserDetailProvider for Door {
    type User = Guest;

    async fn provide_user_detail(&self, who: &Principal) -> Result<Guest, UserDetailError> {
        self.monitor.lock().sessions += 1;
        self.monitor.log(Kind::Info, &who.username, "Connected");
        Ok(Guest { client: who.username.clone(), monitor: self.monitor.clone() })
    }
}

// ---- Files -----------------------------------------------------------------

/// The shared folder. `Filesystem` resolves every path beneath an open
/// directory handle, so `..` and symlinks cannot lead out of it.
#[derive(Debug, Clone)]
struct Share {
    files: Arc<Filesystem>,
    writable: bool,
    monitor: Monitor,
}

/// One running transfer; logs the outcome when dropped.
struct Ticket {
    id: u64,
    complete: bool,
    monitor: Monitor,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let Some(t) = ({
            let mut a = self.monitor.lock();
            let t = a.transfers.remove(&self.id);
            if let Some(t) = &t {
                let done = t.done.load(Ordering::Relaxed);
                if t.upload {
                    a.received += done;
                } else {
                    a.sent += done;
                }
            }
            t
        }) else {
            return;
        };
        let size = human_bytes(t.done.load(Ordering::Relaxed));
        let (kind, text) = match (self.complete, t.upload) {
            (true, true) => (Kind::Upload, format!("Received {} ({size})", t.name)),
            (true, false) => (Kind::Download, format!("Sent {} ({size})", t.name)),
            (false, true) => (Kind::Problem, format!("Upload of {} stopped after {size}", t.name)),
            (false, false) => (Kind::Problem, format!("Download of {} stopped after {size}", t.name)),
        };
        self.monitor.log(kind, &t.client, text);
    }
}

/// Counts bytes as they pass. Owns the ticket for downloads, where the end of
/// the file is the only sign of completion.
struct Counted<R> {
    inner: R,
    done: Arc<AtomicU64>,
    ticket: Option<Ticket>,
}

impl<R: AsyncRead + Unpin> AsyncRead for Counted<R> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = result {
            let n = (buf.filled().len() - before) as u64;
            self.done.fetch_add(n, Ordering::Relaxed);
            if n == 0 {
                if let Some(t) = &mut self.ticket {
                    t.complete = true;
                }
            }
        }
        result
    }
}

fn shown(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = if cfg!(windows) { text.replace('\\', "/") } else { text.into_owned() };
    text.trim_start_matches('/').to_string()
}

impl Share {
    fn begin(&self, guest: &Guest, path: &Path, upload: bool, total: u64, offset: u64) -> (Ticket, Arc<AtomicU64>) {
        let done = Arc::new(AtomicU64::new(0));
        let id = {
            let mut a = self.monitor.lock();
            a.next_id += 1;
            let id = a.next_id;
            a.transfers.insert(
                id,
                Transfer {
                    name: shown(path),
                    client: guest.client.clone(),
                    upload,
                    total,
                    done: done.clone(),
                    offset,
                    started: Instant::now(),
                },
            );
            id
        };
        (self.monitor.wake)();
        (Ticket { id, complete: false, monitor: self.monitor.clone() }, done)
    }

    fn may_write(&self, guest: &Guest, what: &str, path: &Path) -> FtpResult<()> {
        if self.writable {
            return Ok(());
        }
        self.monitor.log(
            Kind::Problem,
            &guest.client,
            format!("Refused to {what} {}: the folder is read-only", shown(path)),
        );
        Err(Error::from(ErrorKind::PermissionDenied))
    }

    fn changed(&self, guest: &Guest, result: FtpResult<()>, text: String) -> FtpResult<()> {
        if result.is_ok() {
            self.monitor.log(Kind::Change, &guest.client, text);
        }
        result
    }
}

#[async_trait]
impl StorageBackend<Guest> for Share {
    type Metadata = Meta;

    fn supported_features(&self) -> u32 {
        unftp_core::storage::FEATURE_RESTART
    }

    async fn metadata<P: AsRef<Path> + Send + Debug>(&self, g: &Guest, path: P) -> FtpResult<Meta> {
        self.files.metadata(g, path).await
    }

    async fn list<P: AsRef<Path> + Send + Debug>(&self, g: &Guest, path: P) -> FtpResult<Vec<Fileinfo<PathBuf, Meta>>> {
        self.files.list(g, path).await
    }

    async fn get<P: AsRef<Path> + Send + Debug>(
        &self,
        g: &Guest,
        path: P,
        start: u64,
    ) -> FtpResult<Box<dyn AsyncRead + Send + Sync + Unpin>> {
        let path = path.as_ref().to_path_buf();
        // A symlink's own length says nothing about the file behind it.
        let total = match self.files.metadata(g, &path).await {
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        };
        let inner = self.files.get(g, &path, start).await?;
        let (ticket, done) = self.begin(g, &path, false, total, start);
        Ok(Box::new(Counted { inner, done, ticket: Some(ticket) }))
    }

    async fn put<P: AsRef<Path> + Send + Debug, R: AsyncRead + Send + Sync + Unpin + 'static>(
        &self,
        g: &Guest,
        input: R,
        path: P,
        start: u64,
    ) -> FtpResult<u64> {
        let path = path.as_ref().to_path_buf();
        self.may_write(g, "store", &path)?;
        let (mut ticket, done) = self.begin(g, &path, true, 0, start);
        let result = self.files.put(g, Counted { inner: input, done, ticket: None }, &path, start).await;
        ticket.complete = result.is_ok();
        result
    }

    async fn del<P: AsRef<Path> + Send + Debug>(&self, g: &Guest, path: P) -> FtpResult<()> {
        let path = path.as_ref().to_path_buf();
        self.may_write(g, "delete", &path)?;
        self.changed(g, self.files.del(g, &path).await, format!("Deleted {}", shown(&path)))
    }

    async fn rmd<P: AsRef<Path> + Send + Debug>(&self, g: &Guest, path: P) -> FtpResult<()> {
        let path = path.as_ref().to_path_buf();
        self.may_write(g, "delete folder", &path)?;
        self.changed(g, self.files.rmd(g, &path).await, format!("Deleted folder {}", shown(&path)))
    }

    async fn mkd<P: AsRef<Path> + Send + Debug>(&self, g: &Guest, path: P) -> FtpResult<()> {
        let path = path.as_ref().to_path_buf();
        self.may_write(g, "create folder", &path)?;
        self.changed(g, self.files.mkd(g, &path).await, format!("Created folder {}", shown(&path)))
    }

    async fn rename<P: AsRef<Path> + Send + Debug>(&self, g: &Guest, from: P, to: P) -> FtpResult<()> {
        let (from, to) = (from.as_ref().to_path_buf(), to.as_ref().to_path_buf());
        self.may_write(g, "rename", &from)?;
        self.changed(
            g,
            self.files.rename(g, &from, &to).await,
            format!("Renamed {} to {}", shown(&from), shown(&to)),
        )
    }

    async fn cwd<P: AsRef<Path> + Send + Debug>(&self, g: &Guest, path: P) -> FtpResult<()> {
        self.files.cwd(g, path).await
    }
}

// ---- Start and stop --------------------------------------------------------

/// A running server. Dropping it closes the port and every connection.
pub struct Running {
    runtime: Option<tokio::runtime::Runtime>,
    monitor: Monitor,
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_timeout(Duration::from_secs(1));
        }
        self.monitor.log(Kind::Info, "", "Sharing stopped");
    }
}

pub fn start(config: Config, monitor: Monitor) -> Result<Running, String> {
    let files = Filesystem::new(&config.folder)
        .map_err(|e| format!("Cannot open {}: {e}", config.folder.display()))?;
    let share = Share { files: Arc::new(files), writable: config.writable, monitor: monitor.clone() };
    let door = Arc::new(Door { login: config.login, monitor: monitor.clone() });

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;

    let server = ServerBuilder::with_user_detail_provider(Box::new(move || share.clone()), door.clone())
        .authenticator(door)
        .greeting("Retro FTP Server ready")
        .active_passive_mode(if config.active_mode {
            ActivePassiveMode::ActiveAndPassive
        } else {
            ActivePassiveMode::PassiveOnly
        })
        .failed_logins_policy(FailedLoginsPolicy::new(5, Duration::from_secs(60), FailedLoginsBlock::IP))
        .sitemd5(SiteMd5::None)
        .build()
        .map_err(|e| e.to_string())?;

    let port = config.port;
    let mut listening = Box::pin(server.listen(format!("0.0.0.0:{port}")));
    // The port is bound on the first poll, so a failure shows up at once.
    let early = runtime.block_on(async { tokio::time::timeout(Duration::from_millis(50), &mut listening).await });
    if let Ok(result) = early {
        let Err(e) = result else {
            return Err("The server ended unexpectedly.".into());
        };
        // The cause is the innermost error; the outer ones only wrap it.
        let mut cause: &(dyn std::error::Error + 'static) = &e;
        while let Some(inner) = cause.source() {
            cause = inner;
        }
        return Err(match cause.downcast_ref::<std::io::Error>().map(|e| e.kind()) {
            Some(std::io::ErrorKind::AddrInUse) => {
                format!("Port {port} is already used by another program. Pick a different port.")
            }
            Some(std::io::ErrorKind::PermissionDenied) => {
                format!("The system does not allow port {port}. Try 2121; on Linux, ports below 1024 need extra rights.")
            }
            _ => format!("Cannot listen on port {port}: {cause}"),
        });
    }
    let watcher = monitor.clone();
    runtime.spawn(async move {
        if let Err(e) = listening.await {
            watcher.log(Kind::Problem, "", format!("The server stopped: {e}"));
        }
    });
    monitor.log(Kind::Info, "", format!("Sharing {} on port {port}", config.folder.display()));
    Ok(Running { runtime: Some(runtime), monitor })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::process::{Command, Output};

    struct Rig {
        dir: tempfile::TempDir,
        port: u16,
        monitor: Monitor,
        _server: Running,
        _turn: MutexGuard<'static, ()>,
    }

    /// One server at a time: a curl being launched for another test holds a
    /// copy of every open socket for a moment, and a closed port stays busy.
    static TURN: Mutex<()> = Mutex::new(());

    fn free_port() -> u16 {
        (21000..).find(|p| TcpListener::bind(("0.0.0.0", *p)).is_ok()).unwrap()
    }

    fn rig(login: bool, writable: bool, active_mode: bool) -> Rig {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("share");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("hello.txt"), "hello").unwrap();
        std::fs::write(dir.path().join("secret.txt"), "secret").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), root.join("link")).unwrap();
        let port = free_port();
        let monitor = Monitor::new(|| {});
        let config = Config {
            folder: root,
            port,
            login: login.then(|| ("mac".into(), "pw".into())),
            writable,
            active_mode,
        };
        let server = start(config, monitor.clone()).unwrap();
        Rig { dir, port, monitor, _server: server, _turn: turn }
    }

    impl Rig {
        fn curl(&self, path: &str, args: &[&str]) -> Output {
            Command::new("curl")
                .args(["-sS", "-m", "20"])
                .args(args)
                .arg(format!("ftp://127.0.0.1:{}/{path}", self.port))
                .output()
                .unwrap()
        }
        fn share(&self, name: &str) -> PathBuf {
            self.dir.path().join("share").join(name)
        }
        fn logged(&self, text: &str) -> bool {
            // The log line can trail the client's exit by a moment.
            for _ in 0..40 {
                if self.monitor.lock().log.iter().any(|e| e.text.contains(text)) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        }
    }

    #[test]
    fn lists_and_downloads_with_the_password() {
        let r = rig(true, false, false);
        let list = r.curl("", &["-u", "mac:pw"]);
        assert!(String::from_utf8_lossy(&list.stdout).contains("hello.txt"), "{list:?}");
        assert_eq!(r.curl("hello.txt", &["-u", "mac:pw"]).stdout, b"hello");
        assert!(r.logged("Sent hello.txt (5 bytes)"));
        assert!(r.logged("Disconnected"));
        assert_eq!(r.monitor.lock().sent, 5);
    }

    #[test]
    fn resumes_a_download() {
        let r = rig(false, false, false);
        assert_eq!(r.curl("hello.txt", &["-r", "2-"]).stdout, b"llo");
    }

    #[test]
    fn refuses_bad_logins() {
        let r = rig(true, true, false);
        assert!(!r.curl("hello.txt", &["-u", "mac:no"]).status.success());
        assert!(!r.curl("hello.txt", &[]).status.success());
        assert!(r.logged("Wrong user name or password"));
        assert_eq!(r.monitor.lock().sessions, 0);
    }

    #[test]
    fn read_only_refuses_every_change() {
        let r = rig(false, false, false);
        let src = r.dir.path().join("secret.txt");
        assert!(!r.curl("new.txt", &["-T", src.to_str().unwrap()]).status.success());
        assert!(!r.curl("", &["-T", src.to_str().unwrap(), "--append"]).status.success());
        for q in [&["-Q", "DELE hello.txt"][..], &["-Q", "MKD d"], &["-Q", "RNFR hello.txt", "-Q", "RNTO x"]] {
            assert!(!r.curl("", q).status.success(), "{q:?}");
        }
        assert_eq!(std::fs::read(r.share("hello.txt")).unwrap(), b"hello");
        assert_eq!(std::fs::read_dir(r.share("")).unwrap().count(), if cfg!(unix) { 2 } else { 1 });
        assert!(r.logged("read-only"));
    }

    #[test]
    fn writable_share_takes_uploads_and_changes() {
        let r = rig(true, true, false);
        let src = r.dir.path().join("secret.txt");
        let up = r.curl("sub/new.txt", &["-u", "mac:pw", "--ftp-create-dirs", "-T", src.to_str().unwrap()]);
        assert!(up.status.success(), "{up:?}");
        assert_eq!(std::fs::read(r.share("sub/new.txt")).unwrap(), b"secret");
        assert!(r.logged("Received sub/new.txt (6 bytes)"));
        let q = ["-u", "mac:pw", "-Q", "RNFR hello.txt", "-Q", "RNTO hi.txt", "-Q", "DELE sub/new.txt"];
        assert!(r.curl("", &q).status.success());
        assert!(r.share("hi.txt").exists() && !r.share("sub/new.txt").exists());
    }

    #[test]
    fn nothing_outside_the_folder_is_reachable() {
        let r = rig(false, true, false);
        for path in ["link", "%2E%2E/secret.txt", "%2F%2E%2E/secret.txt"] {
            let out = r.curl(path, &["--path-as-is"]);
            assert!(!out.status.success() && out.stdout.is_empty(), "{path}: {out:?}");
        }
        assert!(!r.curl("", &["-Q", "DELE ../secret.txt"]).status.success());
        assert!(r.dir.path().join("secret.txt").exists());
    }

    #[test]
    fn active_mode_only_when_enabled() {
        let args = ["-P", "127.0.0.1", "--disable-eprt"];
        assert_eq!(rig(false, false, true).curl("hello.txt", &args).stdout, b"hello");
        assert!(!rig(false, false, false).curl("hello.txt", &args).status.success());
    }

    #[test]
    fn big_files_arrive_intact_both_ways() {
        let r = rig(false, true, false);
        let data: Vec<u8> = (0..200_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
        std::fs::write(r.share("big"), &data).unwrap();
        let copy = r.dir.path().join("copy");
        let t = Instant::now();
        assert!(r.curl("big", &["-o", copy.to_str().unwrap()]).status.success());
        println!("download {:.0} MB/s", 200.0 / t.elapsed().as_secs_f64());
        assert!(std::fs::read(&copy).unwrap() == data);
        let t = Instant::now();
        assert!(r.curl("back", &["-T", copy.to_str().unwrap()]).status.success());
        println!("upload {:.0} MB/s", 200.0 / t.elapsed().as_secs_f64());
        assert!(std::fs::read(r.share("back")).unwrap() == data);
    }

    #[test]
    fn interrupted_download_is_reported() {
        let r = rig(false, false, false);
        std::fs::write(r.share("big"), vec![0u8; 50_000_000]).unwrap();
        let sink = r.dir.path().join("sink");
        let out = r.curl("big", &["-o", sink.to_str().unwrap(), "--limit-rate", "100k", "-m", "1"]);
        assert!(!out.status.success());
        assert!(r.logged("Download of big stopped"));
        assert!(r.monitor.lock().transfers.is_empty());
    }

    #[test]
    fn a_busy_port_is_explained_and_stop_frees_it() {
        let r = rig(false, false, false);
        let again = Config {
            folder: r.share(""),
            port: r.port,
            login: None,
            writable: false,
            active_mode: false,
        };
        let err = start(again.clone(), Monitor::new(|| {})).err().unwrap();
        assert!(err.contains("already used"), "{err}");
        drop(r._server);
        let second = start(again, Monitor::new(|| {}));
        assert!(second.is_ok(), "{:?}", second.err());
    }

    /// A bare FTP client, for what curl never does.
    struct Wire(std::io::BufReader<std::net::TcpStream>);

    impl Wire {
        fn open(port: u16) -> Self {
            let s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut w = Wire(std::io::BufReader::new(s));
            w.reply();
            w.ask("USER anonymous");
            assert!(w.ask("PASS me@mac").starts_with("230"));
            w
        }
        fn send(&mut self, line: &str) {
            use std::io::Write;
            self.0.get_mut().write_all(format!("{line}\r\n").as_bytes()).unwrap();
        }
        fn reply(&mut self) -> String {
            use std::io::BufRead;
            let mut line = String::new();
            self.0.read_line(&mut line).unwrap();
            line.trim_end().to_string()
        }
        fn ask(&mut self, line: &str) -> String {
            self.send(line);
            self.reply()
        }
        /// Sends the command first and opens the data connection afterwards.
        fn late(&mut self, line: &str, delay: Duration) -> Vec<u8> {
            use std::io::Read;
            let pasv = self.ask("PASV");
            let n: Vec<u16> = pasv[pasv.find('(').unwrap() + 1..pasv.find(')').unwrap()]
                .split(',')
                .map(|x| x.parse().unwrap())
                .collect();
            self.send(line);
            std::thread::sleep(delay);
            let mut data = Vec::new();
            std::net::TcpStream::connect(("127.0.0.1", n[4] * 256 + n[5])).unwrap().read_to_end(&mut data).unwrap();
            assert!(self.reply().starts_with("150"));
            assert!(self.reply().starts_with("226"));
            data
        }
    }

    /// The commands Fetch 4.0.3 sent from Mac OS 8 on MegaPPC, whose data
    /// connection stands some 60 ms after the server has the command.
    /// FileZilla Server 1.13 cut such downloads short.
    #[test]
    fn fetch_on_mac_os_8_gets_whole_files() {
        let r = rig(false, false, false);
        let data: Vec<u8> = (0..20_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
        std::fs::write(r.share("big.zip"), &data).unwrap();
        let mut w = Wire::open(r.port);
        assert!(w.ask("SYST").starts_with("215 UNIX"));
        assert!(w.ask("PWD").starts_with("257 \"/\""));
        assert!(w.ask("MACB ENABLE").starts_with('5'));
        let late = Duration::from_millis(60);
        assert!(String::from_utf8(w.late("LIST", late)).unwrap().contains("big.zip"));
        assert!(w.ask("TYPE I").starts_with("200"));
        assert_eq!(w.ask("SIZE big.zip"), "213 20000000");
        assert!(w.ask("MDTM big.zip").starts_with("213"));
        assert!(w.late("RETR big.zip", late) == data);
    }

    #[test]
    fn going_up_a_folder_really_goes_up() {
        let r = rig(false, false, false);
        std::fs::create_dir_all(r.share("a/b")).unwrap();
        let mut w = Wire::open(r.port);
        for (command, now) in [("CWD a", "/a"), ("CWD b", "/a/b"), ("CWD ..", "/a"), ("CDUP", "/"), ("CWD ..", "/"), ("CDUP", "/"), ("CWD /a/b", "/a/b"), ("CWD ../../a", "/a")] {
            assert!(w.ask(command).starts_with("250"), "{command}");
            assert!(w.ask("PWD").starts_with(&format!("257 \"{now}\"")), "{command}");
        }
        assert!(w.ask("CWD nowhere").starts_with("550"));
    }

    /// On Windows a drive or a backslash must not lead out of the folder.
    #[test]
    fn foreign_paths_stay_inside() {
        let r = rig(false, true, false);
        let outside = r.dir.path().join("secret.txt");
        let mut w = Wire::open(r.port);
        for path in [outside.to_str().unwrap(), "..\\secret.txt", "/../secret.txt", "C:\\secret.txt", "C:secret.txt"] {
            assert!(w.ask(&format!("SIZE {path}")).starts_with('5'), "{path}");
            assert!(w.ask(&format!("DELE {path}")).starts_with('5'), "{path}");
        }
        assert!(outside.exists());
    }
}
