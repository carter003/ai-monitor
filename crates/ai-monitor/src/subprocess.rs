//! Run a dashboard probe with bounded output and lifetime.
use std::{
    io::{self, Read},
    os::unix::process::CommandExt,
    process::{Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) fn output(
    command: Command,
    stop: &AtomicBool,
    timeout: Duration,
) -> io::Result<(ExitStatus, String)> {
    run(command, stop, timeout, None)
}

/// Like [`output`], but stops the process as soon as `marker` appears on stderr.
///
/// The CLI prints its interactive-login URL to stderr before waiting for a
/// browser callback. Callers use this to abort that wait instead of hanging
/// until the generic timeout.
pub(crate) fn output_aborting_on_stderr(
    command: Command,
    stop: &AtomicBool,
    timeout: Duration,
    marker: &str,
) -> io::Result<(ExitStatus, String)> {
    run(command, stop, timeout, Some(marker.as_bytes()))
}

fn run(
    mut command: Command,
    stop: &AtomicBool,
    timeout: Duration,
    marker: Option<&[u8]>,
) -> io::Result<(ExitStatus, String)> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if marker.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .process_group(0);
    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id() as libc::pid_t;
        // Also cover abrupt dashboard exit when Drop cannot run.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
    }
    let mut child = command.spawn()?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let n = stdout.read(&mut chunk)?;
            if n == 0 {
                return Ok::<_, io::Error>(String::from_utf8_lossy(&output).into_owned());
            }
            output.extend_from_slice(&chunk[..n]);
            if output.len() > 65536 {
                output.drain(..output.len() - 65536);
            }
        }
    });
    let marker_found = Arc::new(AtomicBool::new(false));
    let stderr_reader = marker.map(|marker| {
        let mut stderr = child.stderr.take().expect("piped stderr");
        let marker_found = marker_found.clone();
        let marker = marker.to_vec();
        thread::spawn(move || {
            let mut chunk = [0; 4096];
            let mut window = Vec::with_capacity(marker.len());
            loop {
                let n = stderr.read(&mut chunk)?;
                if n == 0 {
                    return Ok::<_, io::Error>(());
                }
                if marker_found.load(Ordering::Relaxed) {
                    continue;
                }
                window.extend_from_slice(&chunk[..n]);
                if window.windows(marker.len()).any(|part| part == marker) {
                    marker_found.store(true, Ordering::Relaxed);
                }
                if window.len() >= marker.len() {
                    window.drain(..window.len() - marker.len() + 1);
                }
            }
        })
    });
    let started = Instant::now();
    let status = loop {
        if stop.load(Ordering::Relaxed) {
            break Err(io::ErrorKind::Interrupted.into());
        }
        if marker_found.load(Ordering::Relaxed) {
            break Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "interactive login requested",
            ));
        }
        if started.elapsed() >= timeout {
            break Err(io::ErrorKind::TimedOut.into());
        }
        // A CLI helper can still hold an output pipe after its parent exits.
        // Keep the deadline active and the process group leader unreaped until EOF.
        if !reader.is_finished()
            || stderr_reader
                .as_ref()
                .is_some_and(|reader| !reader.is_finished())
        {
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(error) => break Err(error),
        }
    };
    let status = status.inspect_err(|_| {
        // The child leads its own group, including any CLI helper processes.
        unsafe {
            libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = child.wait();
    })?;
    let body = reader
        .join()
        .map_err(|_| io::Error::other("stdout reader stopped"))?;
    if let Some(reader) = stderr_reader {
        reader
            .join()
            .map_err(|_| io::Error::other("stderr reader stopped"))??;
    }
    if marker_found.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "interactive login requested",
        ));
    }
    Ok((status, body?))
}
