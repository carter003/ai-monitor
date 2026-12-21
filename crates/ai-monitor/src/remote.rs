//! One remote host's system resources over a single long-lived SSH stream.
//!
//! Resource cost is the design constraint, on both ends:
//!
//! - One `ssh` process and one remote `sh` for the whole session. Reconnecting
//!   per sample would pay key exchange and process setup every interval.
//! - The remote side uses shell builtins only (`read`, `printf`, globbing), so
//!   a sample forks nothing. `/proc` reads are the entire remote workload.
//! - The local thread paces the stream by writing one newline per interval, so
//!   the remote shell sleeps in `read` instead of running a timer loop.
//! - Only the lines the parsers need are sent: the `cpu*` rows of
//!   `/proc/stat` (its `intr` row alone is kilobytes) and the nine `/proc/meminfo`
//!   keys. A sample is a couple of kilobytes over the LAN.
//!
//! Everything after the wire is the local sampler: `system::SystemSampler`
//! parses the same text it reads from this host's `/proc`.

use crate::system::{ProcSample, SystemSampler, SystemStats};
use std::{
    collections::HashSet,
    io::{self, BufRead, BufReader, Read, Write},
    os::fd::AsRawFd,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// Emits one framed snapshot per newline received on stdin.
///
/// Sections are `@<name>` headers terminated by `@end`; a `/proc` line never
/// starts with `@`, so the framing cannot collide with the payload.
const SCRIPT: &str = r#"while IFS= read -r want; do
  printf '@stat\n'
  while IFS= read -r line; do
    case $line in cpu*) printf '%s\n' "$line" ;; *) break ;; esac
  done < /proc/stat
  printf '@meminfo\n'
  while IFS= read -r line; do
    case $line in
      MemTotal:*|MemFree:*|MemAvailable:*|Buffers:*|Cached:*|SReclaimable:*|Shmem:*|SwapTotal:*|SwapFree:*) printf '%s\n' "$line" ;;
    esac
  done < /proc/meminfo
  printf '@loadavg\n'
  while IFS= read -r line; do printf '%s\n' "$line"; done < /proc/loadavg
  printf '@uptime\n'
  while IFS= read -r line; do printf '%s\n' "$line"; done < /proc/uptime
  printf '@dev\n'
  while IFS= read -r line; do printf '%s\n' "$line"; done < /proc/net/dev
  printf '@route\nIface Destination Gateway Flags\n'
  while read -r iface destination gateway flags rest; do
    [ "$destination" = 00000000 ] || continue
    case $flags in ''|*[!0-9a-fA-F]*) continue ;; esac
    case $flags in ?|??|???|????) ;; *) continue ;; esac
    case $flags in
      *[13579bBdDfF]) printf '%s %s %s %s\n' "$iface" "$destination" "$gateway" "$flags"; break ;;
    esac
  done < /proc/net/route
  printf '@diskstats\n'
  while IFS= read -r line; do printf '%s\n' "$line"; done < /proc/diskstats
  printf '@block\n'
  for d in /sys/block/*; do
    n=${d##*/}
    case $n in loop*|ram*|zram*) continue ;; esac
    set -- "$d"/holders/*
    if [ -e "$1" ]; then printf '%s 1\n' "$n"; else printf '%s 0\n' "$n"; fi
  done
  if [ "$want" = df ]; then
    printf '@df\n'
    if ! LC_ALL=C df -P -k / 2>/dev/null; then printf '\n@df-failed\n'; fi
  fi
  printf '@end\n'
done"#;

/// A single record is a few kilobytes; anything far beyond that means the
/// remote side is not speaking this protocol, and the session is dropped
/// instead of growing the buffer without bound.
const MAX_RECORD_BYTES: usize = 256 * 1024;

/// A complete response must arrive within this deadline, even if SSH remains
/// connected or keeps sending a partial record. This includes the request write
/// and leaves ample time for the occasional `df` on a responsive host.
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(15);

const RECONNECT_BASE: Duration = Duration::from_secs(2);
const RECONNECT_MAX: Duration = Duration::from_secs(60);
const STOP_SLICE: Duration = Duration::from_millis(100);
const DISK_REFRESH: Duration = Duration::from_secs(60);

/// `df` is the only remote fork, so it runs at most once per DISK_REFRESH.
fn wants_df(last: &mut Option<std::time::Instant>, now: std::time::Instant) -> bool {
    let due = last.is_none_or(|at| now.duration_since(at) >= DISK_REFRESH);
    if due {
        *last = Some(now);
    }
    due
}

#[derive(Clone, Debug)]
pub struct RemoteOptions {
    /// SSH client to run; `ssh` from `PATH` unless configured.
    pub ssh: String,
    /// `-F` file, so host key, identity and user stay in the operator's own
    /// SSH configuration rather than in this program's config.
    pub config: Option<String>,
    pub target: String,
    pub label: String,
    pub interval: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteStatus {
    Connecting,
    Live,
    Failed(String),
}

pub enum RemoteUpdate {
    Status(RemoteStatus),
    Sample(Box<SystemStats>),
}

/// What the panel renders: the last good sample plus why it is or is not fresh.
#[derive(Clone, Debug)]
pub struct RemoteView {
    pub label: String,
    pub configured: bool,
    pub status: RemoteStatus,
    pub stats: SystemStats,
    /// Receipt is independent of CPU deltas, which need two snapshots.
    pub received_sample: bool,
}

impl RemoteView {
    pub fn new(label: String, configured: bool) -> Self {
        Self {
            label,
            configured,
            status: RemoteStatus::Connecting,
            stats: SystemStats::default(),
            received_sample: false,
        }
    }

    pub fn apply(&mut self, update: RemoteUpdate) {
        match update {
            RemoteUpdate::Status(status) => {
                // Keep the last good numbers on screen, but say why they are
                // stale: the panel renders `stats.error` next to them.
                if let RemoteStatus::Failed(message) = &status {
                    self.stats.error = Some(message.clone());
                }
                self.status = status;
            }
            RemoteUpdate::Sample(stats) => {
                self.stats = *stats;
                self.received_sample = true;
                self.status = RemoteStatus::Live;
            }
        }
    }

    /// True once at least one sample has arrived, so the panel can show real
    /// numbers instead of a connection notice.
    pub fn has_data(&self) -> bool {
        self.received_sample
    }
}

/// Only a notification is queued; the state itself always replaces the last
/// one. Reusing `RemoteView::apply` preserves both good data and failure details
/// even when the UI misses an entire failure/reconnect cycle.
struct RemoteSender {
    view: Arc<Mutex<RemoteView>>,
    notify: mpsc::SyncSender<()>,
}

pub struct RemoteUpdates {
    view: Arc<Mutex<RemoteView>>,
    notify: mpsc::Receiver<()>,
}

fn latest_updates(label: String) -> (RemoteSender, RemoteUpdates) {
    let view = Arc::new(Mutex::new(RemoteView::new(label, true)));
    let (notify, receiver) = mpsc::sync_channel(1);
    (
        RemoteSender {
            view: Arc::clone(&view),
            notify,
        },
        RemoteUpdates {
            view,
            notify: receiver,
        },
    )
}

impl RemoteSender {
    fn publish(&self, update: RemoteUpdate) {
        self.view
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .apply(update);
        // A full queue already promises a read of the latest shared state.
        let _ = self.notify.try_send(());
    }
}

impl RemoteUpdates {
    /// Consume the notification before reading state so a concurrent publish
    /// cannot be acknowledged without its updated state being observed.
    pub fn try_take(&self) -> Option<RemoteView> {
        self.notify.try_recv().ok()?;
        Some(
            self.view
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone(),
        )
    }

    #[cfg(test)]
    fn recv_timeout(&self, timeout: Duration) -> Result<RemoteView, mpsc::RecvTimeoutError> {
        self.notify.recv_timeout(timeout)?;
        Ok(self
            .view
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone())
    }
}

/// Owns the sampler thread. Dropping it stops the thread and the SSH child.
pub struct RemoteHandle {
    pub updates: RemoteUpdates,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Drop for RemoteHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The thread may be blocked reading a record; ending the child is what
        // unblocks it, and the remote shell exits when its stdin closes.
        let mut slot = self.child.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(child) = slot.as_mut() {
            // Signaling and reaping share this lock. The Child can never be
            // reaped (and its PID reused) while another thread signals it.
            let _ = child.kill();
        }
    }
}

pub fn spawn(options: RemoteOptions) -> RemoteHandle {
    spawn_with_timeout(options, SAMPLE_TIMEOUT)
}

fn spawn_with_timeout(options: RemoteOptions, timeout: Duration) -> RemoteHandle {
    let (sender, updates) = latest_updates(options.label.clone());
    let stop = Arc::new(AtomicBool::new(false));
    let child = Arc::new(Mutex::new(None));
    let (worker_stop, worker_child) = (Arc::clone(&stop), Arc::clone(&child));
    thread::spawn(move || {
        let mut failures = 0u32;
        while !worker_stop.load(Ordering::Relaxed) {
            sender.publish(RemoteUpdate::Status(RemoteStatus::Connecting));
            let outcome = session(
                &options,
                &sender,
                &worker_stop,
                &worker_child,
                &mut failures,
                timeout,
            );
            if worker_stop.load(Ordering::Relaxed) {
                return;
            }
            let message = outcome.err().unwrap_or_else(|| "SSH 连接已断开".to_owned());
            failures = failures.saturating_add(1);
            sender.publish(RemoteUpdate::Status(RemoteStatus::Failed(message)));
            if !sleep_until_stopped(&worker_stop, backoff(failures)) {
                return;
            }
        }
    });
    RemoteHandle {
        updates,
        stop,
        child,
    }
}

fn backoff(failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(6);
    RECONNECT_BASE
        .checked_mul(1u32 << shift)
        .unwrap_or(RECONNECT_MAX)
        .min(RECONNECT_MAX)
}

/// Sleep in slices so a stop request is honoured within `STOP_SLICE`.
/// Returns false when the stop flag interrupted the wait.
fn sleep_until_stopped(stop: &AtomicBool, total: Duration) -> bool {
    let deadline = std::time::Instant::now() + total;
    while std::time::Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        thread::sleep(
            STOP_SLICE.min(deadline.saturating_duration_since(std::time::Instant::now())),
        );
    }
    !stop.load(Ordering::Relaxed)
}

fn session(
    options: &RemoteOptions,
    sender: &RemoteSender,
    stop: &AtomicBool,
    child_slot: &Mutex<Option<Child>>,
    failures: &mut u32,
    timeout: Duration,
) -> Result<(), String> {
    let mut command = Command::new(&options.ssh);
    if let Some(config) = &options.config {
        command.arg("-F").arg(config);
    }
    command
        .args([
            "-T",
            "-S",
            "none",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "-o",
            "LogLevel=ERROR",
        ])
        .arg(&options.target)
        .arg(shell_command(SCRIPT))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "linux")]
    // SAFETY: `pre_exec` runs in the forked child before `exec`; `prctl` only
    // sets a signal to receive when the parent dies, and the parent pid check
    // covers a parent that died between fork and exec.
    unsafe {
        let parent = std::process::id() as libc::pid_t;
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                libc::_exit(1);
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("无法启动 {}：{error}", options.ssh))?;
    let stdin = child.stdin.take().expect("stdin is piped");
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr_pipe = child.stderr.take().expect("stderr is piped");
    *child_slot.lock().unwrap_or_else(|error| error.into_inner()) = Some(child);
    let stderr_finished = Arc::new(AtomicBool::new(false));
    let collector_finished = Arc::clone(&stderr_finished);
    let stderr_reader = thread::spawn(move || capture_stderr(stderr_pipe, &collector_finished));

    let outcome = (|| {
        let deadline = Instant::now() + timeout;
        let mut stdin = DeadlinePipe::new(stdin, stop, deadline).map_err(SessionFailure::Write)?;
        let mut stdout = BufReader::new(
            DeadlinePipe::new(stdout, stop, deadline).map_err(SessionFailure::Read)?,
        );
        // Reconnects may cross a reboot or a different machine behind an alias.
        // Never calculate deltas against counters from the previous session.
        let mut sampler = SystemSampler::new();
        let mut last_df = None;
        while !stop.load(Ordering::Relaxed) {
            let deadline = Instant::now() + timeout;
            stdin.deadline = deadline;
            stdout.get_mut().deadline = deadline;
            let trigger: &[u8] = if wants_df(&mut last_df, Instant::now()) {
                b"df\n"
            } else {
                b"\n"
            };
            stdin
                .write_all(trigger)
                .and_then(|()| stdin.flush())
                .map_err(SessionFailure::Write)?;
            let record = read_record(&mut stdout).map_err(SessionFailure::Read)?;
            record
                .apply_to(&mut sampler)
                .map_err(SessionFailure::Parse)?;
            // A useful sample ends the consecutive-failure streak immediately.
            *failures = 0;
            sender.publish(RemoteUpdate::Sample(Box::new(sampler.stats.clone())));
            if !sleep_until_stopped(stop, options.interval) {
                break;
            }
        }
        Ok(())
    })();

    let allow_exit = match &outcome {
        Err(SessionFailure::Read(error) | SessionFailure::Write(error)) => matches!(
            error.kind(),
            io::ErrorKind::UnexpectedEof
                | io::ErrorKind::BrokenPipe
                | io::ErrorKind::ConnectionReset
        ),
        _ => false,
    };
    {
        let mut slot = child_slot.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(mut child) = slot.take() {
            // EOF may arrive just before SSH emits its final complaint. Allow
            // a short normal exit, while keeping signaling and every reap
            // (including try_wait) under the same lock.
            let exit_deadline = Instant::now() + STOP_SLICE;
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None)
                        if allow_exit
                            && !stop.load(Ordering::Relaxed)
                            && Instant::now() < exit_deadline =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
    }
    // EOF can beat the stderr collector. Resolve both read and write errors
    // only after the child is reaped and its diagnostics are fully collected.
    stderr_finished.store(true, Ordering::Release);
    let stderr = stderr_reader.join().unwrap_or_default();
    outcome.map_err(|error| describe(&error, &stderr))
}

/// SSH invokes a user's login shell. Select POSIX sh explicitly, with its
/// program in an argument so stdin stays available for sampling requests.
fn shell_command(script: &str) -> String {
    format!("exec sh -c '{}'", script.replace('\'', "'\\''"))
}

enum SessionFailure {
    Read(io::Error),
    Write(io::Error),
    Parse(io::Error),
}

/// Prefer ssh's own complaint over a bare EOF, but never show a multi-line
/// banner as if it were the reason.
fn describe(failure: &SessionFailure, stderr: &str) -> String {
    let (operation, error) = match failure {
        SessionFailure::Read(error) => ("读取", error),
        SessionFailure::Write(error) => ("写入", error),
        SessionFailure::Parse(error) => return format!("远端指标解析失败：{error}"),
    };
    let reported = stderr.trim().lines().last().unwrap_or("");
    if reported.is_empty() {
        format!("SSH {operation}失败：{error}")
    } else {
        format!("SSH：{reported}")
    }
}

fn capture_stderr(mut reader: impl Read + AsRawFd, finished: &AtomicBool) -> String {
    let mut bytes = Vec::new();
    if nonblocking(reader.as_raw_fd()).is_err() {
        return String::new();
    }
    let mut buffer = [0u8; 1024];
    let mut final_drain = 8192usize;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                // Keep the tail: SSH's actionable reason often follows a
                // long banner. Continue draining without growing the capture.
                let discard = (bytes.len() + count).saturating_sub(8192);
                bytes.drain(..discard);
                bytes.extend_from_slice(&buffer[..count]);
                if finished.load(Ordering::Acquire) {
                    final_drain = final_drain.saturating_sub(count);
                    if final_drain == 0 {
                        break;
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                // A descendant retaining stderr cannot hold teardown open.
                // Drain available diagnostics before obeying this flag.
                if finished.load(Ordering::Acquire) {
                    break;
                }
                let mut fd = libc::pollfd {
                    fd: reader.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: reader owns fd, and poll receives one valid pollfd.
                unsafe { libc::poll(&mut fd, 1, STOP_SLICE.as_millis() as i32) };
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn nonblocking(fd: libc::c_int) -> io::Result<()> {
    // SAFETY: callers own this live descriptor; fcntl borrows no memory.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Nonblocking pipes enforce one wall-clock deadline across all partial reads.
/// Short poll slices also honour stop when the child has not been installed yet.
struct DeadlinePipe<'a, T> {
    inner: T,
    stop: &'a AtomicBool,
    deadline: Instant,
}

impl<'a, T: AsRawFd> DeadlinePipe<'a, T> {
    fn new(inner: T, stop: &'a AtomicBool, deadline: Instant) -> io::Result<Self> {
        nonblocking(inner.as_raw_fd())?;
        Ok(Self {
            inner,
            stop,
            deadline,
        })
    }

    fn check(&self) -> io::Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            // Interrupted would make read_line/write_all retry forever.
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "SSH 采样已停止",
            ));
        }
        if Instant::now() >= self.deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "远端采样超时"));
        }
        Ok(())
    }

    fn wait_ready(&self, events: libc::c_short) -> io::Result<()> {
        self.check()?;
        let slice = STOP_SLICE.min(self.deadline.saturating_duration_since(Instant::now()));
        let mut fd = libc::pollfd {
            fd: self.inner.as_raw_fd(),
            events,
            revents: 0,
        };
        let timeout = slice.as_millis().saturating_add(1).min(i32::MAX as u128) as i32;
        // SAFETY: fd points to one initialized pollfd and remains live here.
        let result = unsafe { libc::poll(&mut fd, 1, timeout) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        self.check()
    }
}

impl<T: Read + AsRawFd> Read for DeadlinePipe<'_, T> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        loop {
            self.check()?;
            match self.inner.read(bytes) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.wait_ready(libc::POLLIN)?
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => return result,
            }
        }
    }
}

impl<T: Write + AsRawFd> Write for DeadlinePipe<'_, T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            self.check()?;
            match self.inner.write(bytes) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.wait_ready(libc::POLLOUT)?
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.check()?;
        self.inner.flush()
    }
}

#[derive(Default)]
struct Record {
    stat: String,
    meminfo: String,
    loadavg: String,
    uptime: String,
    net_dev: String,
    net_route: String,
    diskstats: String,
    /// None means skipped; an empty Some means a failed refresh.
    df: Option<String>,
    /// `(device, has holders)`; devices stacked on another one are excluded
    /// so their IO is not counted twice.
    block: Vec<(String, bool)>,
}

impl Record {
    fn apply_to(&self, sampler: &mut SystemSampler) -> io::Result<()> {
        if self.stat.is_empty() || self.meminfo.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "记录缺少 /proc/stat 或 /proc/meminfo",
            ));
        }
        let marker_nanos = self
            .uptime
            .split_whitespace()
            .next()
            .and_then(|value| value.parse::<f64>().ok())
            .map(|seconds| seconds * 1e9)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "缺少 /proc/uptime"))?;
        let devices: HashSet<String> = self
            .block
            .iter()
            .filter(|(_, holders)| !*holders)
            .map(|(name, _)| name.clone())
            .collect();
        sampler.apply(&ProcSample {
            stat: &self.stat,
            meminfo: &self.meminfo,
            loadavg: &self.loadavg,
            interface: crate::system::default_interface(self.net_route.as_bytes()).as_deref(),
            net_dev: &self.net_dev,
            diskstats: &self.diskstats,
            devices: &devices,
            disk: self.df.as_deref().map(crate::system::disk_usage),
            marker_nanos,
        })
    }
}

fn read_record(reader: &mut impl BufRead) -> io::Result<Record> {
    let mut record = Record::default();
    let mut section = String::new();
    let mut line = String::new();
    let mut size = 0usize;
    loop {
        line.clear();
        // Limit read_line itself: checking only after it returns would allow
        // a single unterminated line to allocate without bound.
        let remaining = MAX_RECORD_BYTES - size;
        let read = (&mut *reader)
            .take((remaining + 1) as u64)
            .read_line(&mut line)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "SSH 输出已结束",
            ));
        }
        size += read;
        if size > MAX_RECORD_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "远端采样记录过大",
            ));
        }
        let text = line.trim_end_matches(['\n', '\r']);
        if let Some(name) = text.strip_prefix('@') {
            if name == "end" {
                return Ok(record);
            }
            if matches!(name, "df" | "df-failed") {
                record.df = Some(String::new());
            }
            section = name.to_owned();
            continue;
        }
        let target = match section.as_str() {
            "stat" => &mut record.stat,
            "meminfo" => &mut record.meminfo,
            "loadavg" => &mut record.loadavg,
            "uptime" => &mut record.uptime,
            "dev" => &mut record.net_dev,
            "route" => &mut record.net_route,
            "diskstats" => &mut record.diskstats,
            "df" => record.df.as_mut().expect("df section initialized"),
            "block" => {
                if let Some((device, holders)) = text.split_once(' ') {
                    record.block.push((device.to_owned(), holders == "1"));
                }
                continue;
            }
            _ => continue,
        };
        target.push_str(text);
        target.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Cursor, os::unix::fs::PermissionsExt};

    fn fake_ssh(body: &str) -> (tempfile::TempDir, RemoteOptions) {
        let directory = tempfile::tempdir().expect("fixture directory");
        let executable = directory.path().join("fake ssh");
        let pid_file = directory.path().join("pid");
        fs::write(
            &executable,
            format!(
                "#!/bin/sh\nprintf '%s' \"$$\" > '{}'\n{body}\n",
                pid_file.display()
            ),
        )
        .expect("fixture script");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).expect("executable");
        (
            directory,
            RemoteOptions {
                ssh: executable.to_string_lossy().into_owned(),
                config: None,
                target: "fixture-host".into(),
                label: "fixture".into(),
                interval: Duration::ZERO,
            },
        )
    }

    fn fixture_sample() -> String {
        format!("printf '%s' '{}'", SNAPSHOT.replace('\'', "'\\''"))
    }

    fn script_fixture(route: &str, df_body: &str, requests: &[u8]) -> Vec<u8> {
        let directory = tempfile::Builder::new()
            .prefix("remote script ")
            .tempdir()
            .unwrap();
        // Relative paths keep TMPDIR out of the shell source; the prefix exercises spaces.
        let mut script = SCRIPT.to_owned();
        for (name, contents) in [
            ("stat", "cpu 100 0 0 900\ncpu0 50 0 0 450\n"),
            ("meminfo", "MemTotal: 1000 kB\nMemAvailable: 400 kB\n"),
            ("loadavg", "0.50 0.40 0.30 1/200 1\n"),
            ("uptime", "1234.56 2000.00\n"),
            ("net/dev", "h\nh\neth0: 1000 0 0 0 0 0 0 0 2000 0\n"),
            ("net/route", route),
            ("diskstats", "8 0 sda 1 0 10 0 2 0 20 0 0\n"),
        ] {
            let path = directory.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, contents).unwrap();
            script = script.replace(&format!("/proc/{name}"), &format!("./{name}"));
        }
        let block = directory.path().join("block");
        fs::create_dir_all(block.join("sda/holders")).unwrap();
        script = script.replace("/sys/block/", "./block/");
        let df = directory.path().join("df");
        fs::write(&df, format!("#!/bin/sh\n{df_body}\n")).unwrap();
        fs::set_permissions(&df, fs::Permissions::from_mode(0o700)).unwrap();
        let mut child = Command::new("/bin/sh")
            .args(["-c", &script])
            .current_dir(directory.path())
            .env("PATH", directory.path())
            .env("LC_ALL", "C.utf8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(requests).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        output.stdout
    }

    #[test]
    fn the_owned_ssh_connection_disables_multiplexing() {
        let (directory, options) = fake_ssh(&format!(
            "disabled=no\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = -S ] && [ \"${{2-}}\" = none ]; then disabled=yes; fi\n  shift\ndone\n[ \"$disabled\" = yes ] || exit 99\nIFS= read -r request\n{}",
            fixture_sample()
        ));
        let (_, samples) = run_session(&options, &mut 0, Duration::from_secs(2));
        assert_eq!(samples.len(), 1, "SSH must receive -S none");
        assert_reaped(&directory);
    }

    #[test]
    fn the_script_filters_large_route_tables_before_framing() {
        let mut route = "Iface Destination Gateway Flags\n".to_owned();
        for _ in 0..4096 {
            route.push_str(&format!("{:<127}\n", "eth1 01000000 00000000 0001"));
        }
        route.push_str("down0 00000000 00000000 0002\n");
        route.push_str("invalid0 00000000 00000000 garbage1\n");
        route.push_str("invalid1 00000000 00000000 10001\n");
        route.push_str("eth0 00000000 0100007F 8001\n");
        route.push_str("eth2 00000000 0100007F 0003\n");
        assert!(route.len() > MAX_RECORD_BYTES);
        let output = script_fixture(&route, "exit 99", b"\n");
        assert!(output.len() < MAX_RECORD_BYTES);
        let record = read_record(&mut Cursor::new(output)).unwrap();
        assert_eq!(record.net_route.lines().count(), 2);
        assert!(
            record
                .net_route
                .lines()
                .nth(1)
                .unwrap()
                .starts_with("eth0 ")
        );
        let mut sampler = SystemSampler::new();
        record.apply_to(&mut sampler).unwrap();
        assert_eq!(sampler.stats.memory_used, 600 * 1024);
    }

    #[test]
    fn the_script_makes_df_output_independent_of_the_login_locale() {
        let output = script_fixture(
            "Iface Destination Gateway Flags\n",
            "if [ \"$LC_ALL\" != C ]; then printf '\\377\\n'; exit 1; fi\nprintf 'Filesystem 1024-blocks Used Available Capacity Mounted on\\n/dev/sda1 100 25 75 25%% /\\n'",
            b"df\n",
        );
        let record = read_record(&mut Cursor::new(output)).expect("ASCII df header");
        let mut sampler = SystemSampler::new();
        record.apply_to(&mut sampler).unwrap();
        assert_eq!(sampler.stats.disk_total, 100 * 1024);
    }

    #[test]
    fn an_empty_requested_df_makes_the_previous_disk_reading_unavailable() {
        let mut sampler = SystemSampler::new();
        for text in [SNAPSHOT.to_owned(), SNAPSHOT.replace(DF_SECTION, "@df\n")] {
            read_record(&mut Cursor::new(text))
                .unwrap()
                .apply_to(&mut sampler)
                .unwrap();
        }
        assert_eq!((sampler.stats.disk_used, sampler.stats.disk_total), (0, 0));
        assert_eq!(sampler.stats.memory_used, 600 * 1024);
    }

    #[test]
    fn disk_refreshes_distinguish_skips_failures_and_recovery_on_the_wire() {
        let output = script_fixture(
            "Iface Destination Gateway Flags\n",
            r#"count=0
if [ -f "$0.count" ]; then read -r count < "$0.count"; fi
count=$((count + 1))
printf '%s\n' "$count" > "$0.count"
printf 'Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 100 25 75 25%% /\n'
if [ "$count" -eq 2 ]; then printf 'unterminated partial output'; exit 1; fi"#,
            b"df\n\ndf\n\ndf\n",
        );
        let mut reader = Cursor::new(output);
        let mut sampler = SystemSampler::new();
        for (requested, total) in [
            (true, 100 * 1024),
            (false, 100 * 1024),
            (true, 0),
            (false, 0),
            (true, 100 * 1024),
        ] {
            let record = read_record(&mut reader).unwrap();
            assert_eq!(record.df.is_some(), requested);
            record.apply_to(&mut sampler).unwrap();
            assert_eq!(sampler.stats.disk_total, total);
            assert_eq!(sampler.stats.memory_total, 1000 * 1024);
        }
    }

    #[test]
    fn route_filter_preserves_active_flag_variants_and_no_default_fallback() {
        for flags in ["0001", "0003", "0005", "000B", "FFFF"] {
            let output = script_fixture(
                &format!(
                    "Iface Destination Gateway Flags\ndown0 00000000 00000000 0002\neth0 00000000 0100007F {flags}\neth1 00000000 0100007F 0003\n"
                ),
                "exit 99",
                b"\n",
            );
            let record = read_record(&mut Cursor::new(output)).unwrap();
            assert_eq!(
                record.net_route,
                format!("Iface Destination Gateway Flags\neth0 00000000 0100007F {flags}\n")
            );
        }
        let output = script_fixture(
            "Iface Destination Gateway Flags\neth1 01000000 00000000 0001\n",
            "exit 99",
            b"\n\n",
        );
        let mut reader = Cursor::new(output);
        let mut sampler = SystemSampler::new();
        for index in 0..2 {
            let mut record = read_record(&mut reader).unwrap();
            assert_eq!(record.net_route, "Iface Destination Gateway Flags\n");
            // The fixture emits both records with the same fixed uptime.
            // Advance its clock so the fallback's counters can yield a rate.
            record.uptime = format!("{} 2000.00\n", 1234 + index);
            record.apply_to(&mut sampler).unwrap();
        }
        assert_eq!(sampler.stats.network_rx_per_sec, Some(0.0));
    }

    #[test]
    fn a_stalled_ui_keeps_only_the_latest_sample_and_current_connection_state() {
        let (sender, updates) = latest_updates("fixture".into());
        for value in 0..10_000 {
            sender.publish(RemoteUpdate::Sample(Box::new(SystemStats {
                memory_used: value,
                cores: vec![value as f64; 192],
                cpu_history: std::iter::repeat_n(value as f64, 240).collect(),
                ..SystemStats::default()
            })));
        }
        sender.publish(RemoteUpdate::Status(RemoteStatus::Failed("offline".into())));
        sender.publish(RemoteUpdate::Status(RemoteStatus::Connecting));
        let latest = updates.try_take().unwrap();
        assert!(latest.has_data());
        assert_eq!(latest.stats.memory_used, 9_999);
        assert_eq!(latest.stats.cores, vec![9_999.0; 192]);
        assert_eq!(latest.stats.cpu_history.len(), 240);
        assert_eq!(latest.stats.error.as_deref(), Some("offline"));
        assert_eq!(latest.status, RemoteStatus::Connecting);
        assert!(
            updates.try_take().is_none(),
            "obsolete frames must not queue"
        );

        sender.publish(RemoteUpdate::Sample(Box::new(SystemStats {
            memory_used: 10_000,
            ..SystemStats::default()
        })));
        let recovered = updates.try_take().unwrap();
        assert_eq!(recovered.status, RemoteStatus::Live);
        assert_eq!(recovered.stats.memory_used, 10_000);
        assert!(recovered.stats.error.is_none());
        assert!(updates.try_take().is_none());

        sender.publish(RemoteUpdate::Status(RemoteStatus::Failed(
            "offline again".into(),
        )));
        let failed = updates.try_take().unwrap();
        assert_eq!(failed.stats.memory_used, 10_000);
        assert_eq!(failed.status, RemoteStatus::Failed("offline again".into()));
        assert!(updates.try_take().is_none());
    }

    fn run_session(
        options: &RemoteOptions,
        failures: &mut u32,
        timeout: Duration,
    ) -> (Result<(), String>, Vec<SystemStats>) {
        let (sender, updates) = latest_updates(options.label.clone());
        let slot = Mutex::new(None);
        let result = session(
            options,
            &sender,
            &AtomicBool::new(false),
            &slot,
            failures,
            timeout,
        );
        assert!(
            slot.lock().unwrap().is_none(),
            "session must clear its owned Child"
        );
        let samples = updates
            .try_take()
            .filter(|view| view.received_sample)
            .map(|view| view.stats)
            .into_iter()
            .collect();
        (result, samples)
    }

    fn assert_reaped(directory: &tempfile::TempDir) {
        let pid: libc::pid_t = fs::read_to_string(directory.path().join("pid"))
            .expect("fixture pid")
            .parse()
            .expect("numeric pid");
        // SAFETY: waitpid only queries/reaps this known fixture child. ECHILD
        // proves production cleanup has already reaped it.
        assert_eq!(
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    const SNAPSHOT: &str = "@stat\ncpu 100 0 0 900\ncpu0 50 0 0 450\n\
@meminfo\nMemTotal: 1000 kB\nMemAvailable: 400 kB\n\
@loadavg\n0.50 0.40 0.30 1/200 1\n\
@uptime\n1234.56 2000.00\n\
@dev\nh\nh\neth0: 1000 0 0 0 0 0 0 0 2000 0\n\
@route\nIface Destination Gateway Flags\neth0 00000000 0100007F 0003\n\
@diskstats\n8 0 sda 1 0 10 0 2 0 20 0 0\n\
@block\nsda 0\ndm-0 1\nloop0 0\n\
@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n\
/dev/sda1 52428800 12582912 39845888 24% /\n\
@end\n";

    const DF_SECTION: &str = "@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n\
/dev/sda1 52428800 12582912 39845888 24% /\n";

    #[test]
    fn a_record_is_framed_and_parsed_into_a_snapshot() {
        let mut reader = Cursor::new(SNAPSHOT.as_bytes());
        let record = read_record(&mut reader).expect("record");
        assert_eq!(record.stat, "cpu 100 0 0 900\ncpu0 50 0 0 450\n");
        assert_eq!(record.meminfo, "MemTotal: 1000 kB\nMemAvailable: 400 kB\n");
        assert_eq!(record.uptime, "1234.56 2000.00\n");
        assert_eq!(
            record.block,
            vec![
                ("sda".to_owned(), false),
                ("dm-0".to_owned(), true),
                ("loop0".to_owned(), false),
            ]
        );
        let mut sampler = SystemSampler::new();
        record.apply_to(&mut sampler).expect("apply");
        assert_eq!(sampler.stats.memory_used, 600 * 1024);
        assert_eq!(sampler.stats.load, "0.50  0.40  0.30");
        assert_eq!(
            record.df.as_deref(),
            Some(
                "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
/dev/sda1 52428800 12582912 39845888 24% /\n"
            )
        );
        assert_eq!(sampler.stats.disk_used, 12_582_912 * 1024);
        assert_eq!(sampler.stats.disk_total, 52_428_800 * 1024);
    }

    #[test]
    fn a_record_without_df_keeps_the_last_disk_figures() {
        let without_df = SNAPSHOT.replace(DF_SECTION, "");
        let mut sampler = SystemSampler::new();
        read_record(&mut Cursor::new(SNAPSHOT.as_bytes()))
            .expect("first")
            .apply_to(&mut sampler)
            .expect("apply first");
        read_record(&mut Cursor::new(without_df.as_bytes()))
            .expect("second")
            .apply_to(&mut sampler)
            .expect("apply second");
        assert_eq!(sampler.stats.disk_used, 12_582_912 * 1024);
        assert_eq!(sampler.stats.disk_total, 52_428_800 * 1024);
    }

    #[test]
    fn df_is_requested_at_most_once_per_refresh_window() {
        let start = std::time::Instant::now();
        let mut last = None;
        assert!(wants_df(&mut last, start));
        assert!(!wants_df(&mut last, start));
        assert!(wants_df(&mut last, start + DISK_REFRESH));
    }

    #[test]
    fn a_second_record_reads_from_the_same_stream_and_produces_rates() {
        let mut text = SNAPSHOT.to_owned();
        text.push_str(
            &SNAPSHOT
                .replace("1000 0 0", "3000 0 0")
                .replace("1234.56", "1236.56"),
        );
        let mut reader = Cursor::new(text.into_bytes());
        let mut sampler = SystemSampler::new();
        read_record(&mut reader)
            .expect("first")
            .apply_to(&mut sampler)
            .expect("apply first");
        read_record(&mut reader)
            .expect("second")
            .apply_to(&mut sampler)
            .expect("apply second");
        assert_eq!(sampler.stats.cpu, Some(0.0));
        assert_eq!(sampler.stats.network_rx_per_sec, Some(1000.0));
        assert_eq!(sampler.stats.network_tx_per_sec, Some(0.0));
    }

    #[test]
    fn a_truncated_stream_is_an_error_not_a_silent_empty_sample() {
        let mut reader = Cursor::new(b"@stat\ncpu 1 2 3 4\n".as_slice());
        assert!(read_record(&mut reader).is_err());
    }

    #[test]
    fn a_record_without_stat_or_uptime_is_rejected() {
        let mut sampler = SystemSampler::new();
        let record = Record {
            meminfo: "MemTotal: 1 kB\n".into(),
            ..Record::default()
        };
        assert!(record.apply_to(&mut sampler).is_err());
        let record = Record {
            stat: "cpu 1 2 3 4\n".into(),
            meminfo: "MemTotal: 1 kB\n".into(),
            ..Record::default()
        };
        assert!(record.apply_to(&mut sampler).is_err());
    }

    #[test]
    fn an_oversized_record_is_dropped_instead_of_buffered() {
        let mut text = String::from("@stat\n");
        text.push_str(&"cpu 1 2 3 4\n".repeat(MAX_RECORD_BYTES / 12 + 2));
        let mut reader = Cursor::new(text.into_bytes());
        assert!(read_record(&mut reader).is_err());
    }

    #[test]
    fn reconnect_backoff_grows_and_stays_bounded() {
        assert_eq!(backoff(1), RECONNECT_BASE);
        assert_eq!(backoff(2), Duration::from_secs(4));
        assert_eq!(backoff(30), RECONNECT_MAX);
    }

    #[test]
    fn receipt_does_not_wait_for_a_cpu_delta_and_survives_reconnect() {
        let mut view = RemoteView::new("fixture".into(), true);
        assert!(!view.has_data());
        let mut sampler = SystemSampler::new();
        read_record(&mut Cursor::new(SNAPSHOT))
            .unwrap()
            .apply_to(&mut sampler)
            .unwrap();
        assert_eq!(sampler.stats.cpu, None);
        view.apply(RemoteUpdate::Sample(Box::new(sampler.stats)));
        assert!(view.has_data());
        assert_eq!(view.stats.memory_used, 600 * 1024);
        view.apply(RemoteUpdate::Status(RemoteStatus::Failed(
            "disconnected".into(),
        )));
        view.apply(RemoteUpdate::Status(RemoteStatus::Connecting));
        assert!(view.has_data());
        assert_eq!(view.stats.error.as_deref(), Some("disconnected"));
    }

    #[test]
    fn a_new_session_establishes_fresh_cpu_and_io_baselines_and_resets_failures() {
        let (directory, options) = fake_ssh(&format!(
            "IFS= read -r request\n{}\nexit 0",
            fixture_sample()
        ));
        let mut failures = 12;
        for _ in 0..2 {
            let (result, samples) = run_session(&options, &mut failures, Duration::from_secs(2));
            assert!(result.is_err(), "closed fixture must end the session");
            assert_eq!(samples.len(), 1);
            assert_eq!(samples[0].cpu, None);
            assert_eq!(samples[0].network_rx_per_sec, None);
            assert_eq!(samples[0].disk_read_per_sec, None);
            assert!(samples[0].cpu_history.is_empty());
            assert_eq!(samples[0].disk_used, 12_582_912 * 1024);
            assert_eq!(
                failures, 0,
                "a valid sample resets the consecutive-failure streak"
            );
            failures += 1;
            assert_eq!(backoff(failures), RECONNECT_BASE);
            assert_reaped(&directory);
        }
    }

    #[test]
    fn a_record_deadline_is_not_extended_by_partial_output() {
        let (directory, options) =
            fake_ssh("IFS= read -r request\nwhile :; do printf x; sleep 0.01; done");
        let started = Instant::now();
        let (result, samples) = run_session(&options, &mut 3, Duration::from_millis(50));
        assert!(result.unwrap_err().contains("采样超时"));
        assert!(samples.is_empty());
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_reaped(&directory);
    }

    #[test]
    fn a_stalled_session_fails_and_the_worker_reconnects() {
        let (directory, options) = fake_ssh("IFS= read -r request\nexec sleep 30");
        let mut handle = spawn_with_timeout(options, Duration::from_millis(40));
        let first_pid = loop {
            let view = handle
                .updates
                .recv_timeout(Duration::from_secs(2))
                .expect("timeout failure");
            if let RemoteStatus::Failed(message) = view.status {
                assert!(message.contains("采样超时"));
                break fs::read_to_string(directory.path().join("pid")).unwrap();
            }
        };
        assert_reaped(&directory);
        // Connecting is transient and may be coalesced. A different child
        // reaching the same timeout proves that the worker really reconnected.
        loop {
            let view = handle
                .updates
                .recv_timeout(Duration::from_secs(3))
                .expect("reconnect");
            if matches!(view.status, RemoteStatus::Failed(_))
                && fs::read_to_string(directory.path().join("pid")).unwrap() != first_pid
            {
                break;
            }
        }
        let child = Arc::clone(&handle.child);
        let (_unused_sender, replacement) = latest_updates("fixture".into());
        let updates = std::mem::replace(&mut handle.updates, replacement);
        drop(handle);
        // Ignore a status already queued before Drop; disconnection confirms
        // the production worker has finished teardown, including its collector.
        loop {
            match updates.recv_timeout(Duration::from_secs(2)) {
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(_) => continue,
                Err(error) => panic!("worker did not stop: {error}"),
            }
        }
        assert!(child.lock().unwrap().is_none());
    }

    #[test]
    fn stopping_before_child_registration_still_reaps_the_spawned_child() {
        let (directory, options) = fake_ssh("exec sleep 30");
        let (sender, _updates) = latest_updates("fixture".into());
        let child = Mutex::new(None);
        let stop = AtomicBool::new(true);
        assert!(
            session(
                &options,
                &sender,
                &stop,
                &child,
                &mut 0,
                Duration::from_secs(2)
            )
            .is_ok()
        );
        assert!(child.lock().unwrap().is_none());
        // A stopped session can kill before the fixture gets CPU to write pid.
        if directory.path().join("pid").exists() {
            assert_reaped(&directory);
        }
    }

    #[test]
    fn drop_serializes_signaling_with_child_reaping() {
        let owned_child = Command::new("sh").args(["-c", "exit 0"]).spawn().unwrap();
        let child = Arc::new(Mutex::new(Some(owned_child)));
        let stop = Arc::new(AtomicBool::new(false));
        let (_sender, updates) = latest_updates("fixture".into());
        let handle = RemoteHandle {
            updates,
            child: Arc::clone(&child),
            stop: Arc::clone(&stop),
        };
        let mut slot = child.lock().unwrap();
        let dropper = thread::spawn(move || drop(handle));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::yield_now();
        }
        assert!(stop.load(Ordering::Relaxed));
        assert!(
            !dropper.is_finished(),
            "Drop must wait on the reaper's ownership lock"
        );
        slot.as_mut().unwrap().wait().unwrap();
        *slot = None;
        drop(slot);
        dropper.join().unwrap();
        assert!(child.lock().unwrap().is_none());
    }

    #[test]
    fn final_ssh_diagnostics_are_collected_after_stdout_eof() {
        let (directory, options) = fake_ssh(
            "IFS= read -r request\nexec 1>&-\nsleep 0.02\nprintf 'banner\\nPermission denied (publickey).\\n' >&2\nexit 255",
        );
        let (result, samples) = run_session(&options, &mut 0, Duration::from_secs(2));
        assert_eq!(result.unwrap_err(), "SSH：Permission denied (publickey).");
        assert!(samples.is_empty());
        assert_reaped(&directory);
    }

    #[test]
    fn a_broken_request_write_uses_the_final_ssh_diagnostic() {
        let (directory, options) = fake_ssh(&format!(
            "IFS= read -r request\nexec 0<&-\n{}\nsleep 0.02\nprintf 'banner\\nConnection closed by fixture\\n' >&2\nexit 255",
            fixture_sample(),
        ));
        let (result, samples) = run_session(&options, &mut 0, Duration::from_secs(2));
        assert_eq!(samples.len(), 1);
        assert_eq!(result.unwrap_err(), "SSH：Connection closed by fixture");
        assert_reaped(&directory);
    }

    #[test]
    fn a_long_stderr_banner_keeps_the_final_reason_in_bounded_storage() {
        let (mut writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
        let collector = thread::spawn(move || capture_stderr(reader, &AtomicBool::new(false)));
        writer.write_all(&vec![b'b'; 32 * 1024]).unwrap();
        writer
            .write_all(b"\nHost key verification failed.\n")
            .unwrap();
        drop(writer);
        let captured = collector.join().unwrap();
        assert!(captured.len() <= 8192);
        assert_eq!(
            describe(
                &SessionFailure::Read(io::ErrorKind::UnexpectedEof.into()),
                &captured
            ),
            "SSH：Host key verification failed."
        );
    }

    #[test]
    fn an_inherited_stderr_pipe_cannot_hold_the_collector_open() {
        let (mut writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
        writer.write_all(b"last SSH reason\n").unwrap();
        let (sender, result) = mpsc::channel();
        thread::spawn(move || {
            let captured = capture_stderr(reader, &AtomicBool::new(true));
            sender.send(captured).unwrap();
        });
        assert_eq!(
            result.recv_timeout(Duration::from_secs(1)).unwrap(),
            "last SSH reason\n"
        );
        drop(writer);
    }

    #[test]
    fn a_busy_stderr_pipe_has_a_bounded_final_drain() {
        let (mut writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
        writer.write_all(&vec![b'x'; 32 * 1024]).unwrap();
        let mut remaining = reader.try_clone().unwrap();
        let (sender, result) = mpsc::channel();
        thread::spawn(move || {
            let captured = capture_stderr(reader, &AtomicBool::new(true));
            sender.send(captured).unwrap();
        });
        let captured = result.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(captured.len() <= 8192);
        // Readable stderr must not postpone shutdown until it becomes idle.
        // Some queued bytes must remain after the collector's bounded drain.
        assert!(remaining.read(&mut [0u8; 1024]).unwrap() > 0);
        drop(writer);
    }

    #[test]
    fn a_single_unterminated_line_is_bounded_before_read_line_allocates() {
        struct EndlessLine {
            consumed: usize,
        }
        impl Read for EndlessLine {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                bytes.fill(b'x');
                self.consumed += bytes.len();
                Ok(bytes.len())
            }
        }
        impl BufRead for EndlessLine {
            fn fill_buf(&mut self) -> io::Result<&[u8]> {
                Ok(&[b'x'; 8192])
            }
            fn consume(&mut self, count: usize) {
                self.consumed += count;
            }
        }
        let mut reader = EndlessLine { consumed: 0 };
        let result = read_record(&mut reader);
        assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::InvalidData));
        assert_eq!(reader.consumed, MAX_RECORD_BYTES + 1);
    }

    #[test]
    fn explicit_posix_shell_command_preserves_program_quotes_and_request_stdin() {
        let script = "IFS= read -r request; printf '%s\\n' \"$request\"; printf '%s\\n' \"an apostrophe: '\"";
        let mut child = Command::new("sh")
            .args(["-c", &shell_command(script)])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"df quoted\\payload\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"df quoted\\payload\nan apostrophe: '\n");
    }

    #[test]
    fn production_session_explicitly_invokes_sh_without_consuming_trigger_stdin() {
        let (_directory, mut options) = fake_ssh(
            "while [ \"$#\" -gt 1 ]; do shift; done\ncase $1 in 'exec sh -c '*) ;; *) printf 'missing POSIX sh\\n' >&2; exit 99 ;; esac\nexec sh -c \"$1\"",
        );
        options.interval = Duration::from_secs(30);
        let handle = spawn(options);
        loop {
            let latest = handle
                .updates
                .recv_timeout(Duration::from_secs(3))
                .expect("local shell snapshot");
            if let RemoteStatus::Failed(message) = latest.status {
                panic!("POSIX shell failed: {message}");
            }
            if latest.has_data() {
                assert!(latest.stats.memory_total > 0);
                assert_eq!(latest.stats.cpu, None);
                break;
            }
        }
        drop(handle);
    }
}
