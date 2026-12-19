use std::path::{Path, PathBuf};

pub(crate) struct ChildPipe(std::fs::File);

impl ChildPipe {
    pub(crate) fn new_reader(pipe: impl Into<std::os::fd::OwnedFd>) -> std::io::Result<Self> {
        use std::os::fd::AsRawFd as _;
        let file = std::fs::File::from(pipe.into());
        let fd = file.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self(file))
    }

    pub(crate) fn new_writer(pipe: impl Into<std::os::fd::OwnedFd>) -> std::io::Result<Self> {
        Self::new_reader(pipe)
    }

    pub(crate) fn wait(&self, writing: bool) -> std::io::Result<()> {
        use std::os::fd::AsRawFd as _;
        let mut descriptor = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: if writing { libc::POLLOUT } else { libc::POLLIN },
            revents: 0,
        };
        if unsafe { libc::poll(&mut descriptor, 1, 50) } < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        Ok(())
    }
}

impl std::io::Read for ChildPipe {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        std::io::Read::read(&mut self.0, buffer)
    }
}

impl std::io::Write for ChildPipe {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        std::io::Write::write(&mut self.0, buffer)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn classify_child_exit(status: &portable_pty::ExitStatus) -> super::ChildExitReason {
    if status.signal().is_some() {
        super::ChildExitReason::Interrupted
    } else {
        super::ChildExitReason::Exited
    }
}

pub(crate) fn read_fd(fd: std::os::fd::RawFd, data: &mut [u8]) -> std::io::Result<usize> {
    let result = unsafe { libc::read(fd, data.as_mut_ptr().cast(), data.len()) };
    if result < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(result as usize)
    }
}

/// The tty's erase character (VERASE) on stdin, when one is set.
pub(super) fn terminal_erase_byte() -> Option<u8> {
    let mut termios: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut termios) } != 0 {
        return None;
    }
    let erase = termios.c_cc[libc::VERASE];
    // 0 (Linux) and 0xff (BSD) disable the special character.
    (erase != 0 && erase != 0xff).then_some(erase)
}

pub(crate) fn poll_fd_readable(fd: std::os::fd::RawFd, timeout_ms: i32) -> std::io::Result<bool> {
    let mut descriptor = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let result = unsafe { libc::poll(&mut descriptor, 1, timeout_ms) };
    if result < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(result > 0)
    }
}

pub(crate) fn shutdown_client_stream(stream: &crate::ipc::LocalStream) -> std::io::Result<()> {
    let crate::ipc::LocalStream::UdSocket(stream) = stream;
    stream.inner().shutdown(std::net::Shutdown::Both)
}

pub(crate) struct ClientStreamReader<'a>(pub(crate) &'a mut crate::ipc::LocalStream);

impl std::io::Read for ClientStreamReader<'_> {
    fn read(&mut self, data: &mut [u8]) -> std::io::Result<usize> {
        use std::os::fd::AsRawFd as _;

        loop {
            match self.0.read(data) {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    let crate::ipc::LocalStream::UdSocket(stream) = &*self.0;
                    let mut descriptor = libc::pollfd {
                        fd: stream.inner().as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    // Sleep until input or shutdown, without polling quiet observers.
                    if unsafe { libc::poll(&mut descriptor, 1, -1) } < 0 {
                        let error = std::io::Error::last_os_error();
                        if error.kind() != std::io::ErrorKind::Interrupted {
                            return Err(error);
                        }
                    }
                }
                result => return result,
            }
        }
    }
}

pub(crate) fn write_client_stream(
    stream: &crate::ipc::LocalStream,
    mut data: &[u8],
) -> std::io::Result<()> {
    use std::io::{self, Write as _};
    use std::os::fd::AsRawFd as _;
    use std::time::Instant;

    let crate::ipc::LocalStream::UdSocket(socket) = stream;
    let mut socket = socket.inner();
    let Some(timeout) = socket.write_timeout()? else {
        return socket.write_all(data);
    };
    let timed_out = || {
        // Dropping the writer clone alone would leave the reader blocked.
        let _ = shutdown_client_stream(stream);
        io::Error::new(
            io::ErrorKind::TimedOut,
            "terminal observer stopped receiving output",
        )
    };
    let mut progress = Instant::now();
    while !data.is_empty() {
        match socket.write(data) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => {
                data = &data[written..];
                progress = Instant::now();
                continue;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
        let remaining = timeout
            .checked_sub(progress.elapsed())
            .ok_or_else(timed_out)?;
        let mut descriptor = libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        let wait_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        let ready = unsafe { libc::poll(&mut descriptor, 1, wait_ms) };
        if ready == 0 {
            return Err(timed_out());
        }
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
    Ok(())
}

pub(crate) fn wait_client_stream_readable(
    stream: &crate::ipc::LocalStream,
    timeout: std::time::Duration,
) -> std::io::Result<()> {
    use std::os::fd::{AsFd as _, AsRawFd as _};
    let crate::ipc::LocalStream::UdSocket(stream) = stream;
    let mut descriptor = libc::pollfd {
        fd: stream.as_fd().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // Bound cancellation latency without polling idle connections hundreds of times per second.
    let wait_ms = timeout.as_millis().clamp(1, 100) as i32;
    let result = unsafe { libc::poll(&mut descriptor, 1, wait_ms) };
    if result < 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}

pub(crate) fn forward_remote_bridge_stdio(
    stream: crate::ipc::LocalStream,
    idle_timeout: bool,
) -> std::io::Result<()> {
    forward_remote_bridge_stdio_with_timeout(
        stream,
        idle_timeout.then_some(super::remote_bridge::IDLE_TIMEOUT),
    )
}

pub(super) fn forward_remote_bridge_stdio_with_timeout(
    stream: crate::ipc::LocalStream,
    idle_timeout: Option<std::time::Duration>,
) -> std::io::Result<()> {
    use super::remote_bridge::{Activity, TrackedIo};
    use interprocess::TryClone as _;

    let activity = idle_timeout.map(Activity::start).transpose()?;
    let mut stdout = TrackedIo::new(std::io::stdout().lock(), activity.clone());
    let mut socket_to_stdout = TrackedIo::new(stream.try_clone()?, activity.clone());
    let mut stdin_to_socket = stream;
    let _upload = std::thread::spawn(move || {
        let mut stdin = TrackedIo::new(std::io::stdin(), activity.clone());
        let _ = copy_flush(
            &mut stdin,
            &mut TrackedIo::new(&mut stdin_to_socket, activity),
        );
        let crate::ipc::LocalStream::UdSocket(stream) = stdin_to_socket;
        let _ = stream.inner().shutdown(std::net::Shutdown::Write);
    });
    copy_flush(&mut socket_to_stdout, &mut stdout)
}

fn copy_flush<R: std::io::Read, W: std::io::Write>(
    reader: &mut R,
    writer: &mut W,
) -> std::io::Result<()> {
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        writer.write_all(&buffer[..read])?;
        writer.flush()?;
    }
}

pub(crate) struct RemoteBridgeWake {
    reader: std::os::unix::net::UnixStream,
    writer: std::os::unix::net::UnixStream,
}

impl RemoteBridgeWake {
    pub(crate) fn new() -> std::io::Result<Self> {
        let (reader, writer) = std::os::unix::net::UnixStream::pair()?;
        Ok(Self { reader, writer })
    }

    pub(crate) fn cancel(&self) -> std::io::Result<()> {
        // EOF stays readable, including when cancellation precedes the wait.
        self.writer.shutdown(std::net::Shutdown::Write)
    }

    pub(crate) fn wait(&self, stream: &crate::ipc::LocalStream) -> std::io::Result<()> {
        use std::os::fd::{AsFd as _, AsRawFd as _};
        let crate::ipc::LocalStream::UdSocket(stream) = stream;
        let mut descriptors = [
            libc::pollfd {
                fd: stream.as_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: self.reader.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        loop {
            // SAFETY: both descriptors remain borrowed and the array has two entries.
            if unsafe { libc::poll(descriptors.as_mut_ptr(), 2, -1) } >= 0 {
                return Ok(());
            }
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}

pub(super) fn read_terminal_grid_size() -> std::io::Result<(u16, u16)> {
    crossterm::terminal::window_size().map(|size| (size.columns, size.rows))
}

fn set_sigpipe_disposition(handler: libc::sighandler_t) {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = handler;
    unsafe {
        libc::sigemptyset(&mut action.sa_mask);
        // Rust starts with SIGPIPE ignored. If this best-effort transition
        // fails, stdout retains the existing Rust behavior.
        libc::sigaction(libc::SIGPIPE, &action, std::ptr::null_mut());
    }
}

static LAST_SERVER_HANGUP_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn monotonic_millis() -> u64 {
    let mut now: libc::timespec = unsafe { std::mem::zeroed() };
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) } != 0 {
        return 0;
    }
    (now.tv_sec as u64)
        .saturating_mul(1000)
        .saturating_add(now.tv_nsec as u64 / 1_000_000)
        .saturating_add(1)
}

fn record_server_hangup() {
    LAST_SERVER_HANGUP_MS.store(monotonic_millis(), std::sync::atomic::Ordering::Relaxed);
}

fn within_server_hangup_window(hangup_ms: u64, now_ms: u64) -> bool {
    hangup_ms != 0
        && now_ms
            .checked_sub(hangup_ms)
            .is_some_and(|elapsed| elapsed <= 5_000)
}

pub(crate) fn server_hangup_is_recent() -> bool {
    within_server_hangup_window(
        LAST_SERVER_HANGUP_MS.load(std::sync::atomic::Ordering::Relaxed),
        monotonic_millis(),
    )
}

/// The server must outlive the terminal or shell that launched it, like tmux.
/// Installed at process start so SIGHUP cannot stop the server before its event
/// loop runs. A handler, unlike SIG_IGN, resets to the default on exec, so
/// child processes keep normal hangup behavior.
pub(crate) fn ignore_server_hangup() {
    // Record before async pane-exit handling, even if Tokio has not polled SIGHUP yet.
    if let Err(err) =
        unsafe { signal_hook::low_level::register(libc::SIGHUP, record_server_hangup) }
    {
        tracing::warn!(%err, "failed to install SIGHUP handler");
    }
}

/// Routes SIGINT and SIGTERM to `on_quit`, and logs SIGHUP without stopping.
pub(crate) fn spawn_server_signal_monitor(
    on_quit: impl Fn(super::ServerQuitSignal) + Send + Sync + 'static,
) {
    use tokio::signal::unix::{signal, SignalKind};
    use tracing::{info, warn};

    let on_quit = std::sync::Arc::new(on_quit);
    for (kind, quit_signal) in [
        (SignalKind::interrupt(), super::ServerQuitSignal::Interrupt),
        (SignalKind::terminate(), super::ServerQuitSignal::Terminate),
    ] {
        match signal(kind) {
            Ok(mut stream) => {
                let on_quit = on_quit.clone();
                tokio::spawn(async move {
                    while stream.recv().await.is_some() {
                        on_quit(quit_signal);
                    }
                });
            }
            Err(err) => warn!(%err, signal = %quit_signal, "failed to install server stop handler"),
        }
    }
    match signal(SignalKind::hangup()) {
        Ok(mut stream) => {
            tokio::spawn(async move {
                while stream.recv().await.is_some() {
                    info!("ignoring SIGHUP; server keeps running");
                }
            });
        }
        Err(err) => warn!(%err, "failed to install SIGHUP handler"),
    }
}

/// Describes the process on the other end of a local socket, for logs.
pub(crate) fn local_stream_peer_description(stream: &crate::ipc::LocalStream) -> Option<String> {
    use std::os::fd::{AsFd as _, AsRawFd as _};

    let crate::ipc::LocalStream::UdSocket(socket) = stream;
    let pid = super::socket_peer_pid(socket.as_fd().as_raw_fd())?;
    let Some((name, parent)) = super::process_name_and_parent(pid) else {
        return Some(format!("pid {pid}"));
    };
    let mut description = format!("pid {pid} ({name})");
    if parent > 1 {
        description.push_str(&format!(", parent pid {parent}"));
        if let Some((parent_name, _)) = super::process_name_and_parent(parent) {
            description.push_str(&format!(" ({parent_name})"));
        }
    }
    Some(description)
}

pub(crate) fn begin_cli_output() {
    set_sigpipe_disposition(libc::SIG_DFL);
}

pub(crate) fn end_cli_output() {
    set_sigpipe_disposition(libc::SIG_IGN);
}

pub(crate) fn remote_ssh_config_paths() -> super::RemoteSshConfigPaths {
    super::RemoteSshConfigPaths {
        user_config: std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(".ssh").join("config")),
        system_config: Some(PathBuf::from("/etc/ssh/ssh_config")),
        multiplexing: true,
    }
}

pub(crate) fn create_remote_ssh_config_dir(control_socket_name: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;

    let mut bases = vec![std::env::temp_dir()];
    let short_tmp = PathBuf::from("/tmp");
    if bases.first() != Some(&short_tmp) {
        bases.push(short_tmp);
    }

    let mut last_error = None;
    let mut path_fits = false;
    for base in bases {
        for attempt in 0..100 {
            let dir = base.join(format!("herdr-ssh-{}-{attempt}", std::process::id()));
            if !fits_unix_socket_path(&dir.join(control_socket_name)) {
                continue;
            }
            path_fits = true;
            match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(dir),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    last_error = Some(err);
                    break;
                }
            }
        }
    }

    if let Some(err) = last_error {
        return Err(err);
    }
    let message = if path_fits {
        "failed to create private herdr ssh config directory"
    } else {
        "SSH control socket path exceeds the Unix socket length limit"
    };
    Err(std::io::Error::new(
        if path_fits {
            std::io::ErrorKind::AlreadyExists
        } else {
            std::io::ErrorKind::InvalidInput
        },
        message,
    ))
}

pub(crate) fn create_remote_ssh_config_file(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;

    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

pub(crate) fn create_remote_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;

    std::fs::DirBuilder::new().mode(0o700).create(path)
}

pub(crate) fn remote_private_temp_base() -> PathBuf {
    std::env::temp_dir()
}

pub(crate) fn remote_bridge_endpoint_path(readable_name: &str, short_name: &str) -> PathBuf {
    let tmp = std::env::temp_dir();
    let readable = tmp.join(readable_name);
    if fits_unix_socket_path(&readable) {
        return readable;
    }
    let short = tmp.join(short_name);
    if fits_unix_socket_path(&short) {
        return short;
    }
    PathBuf::from("/tmp").join(short_name)
}

pub(crate) fn remote_reattach_program(program: &str) -> String {
    shell_quote(if program.is_empty() { "herdr" } else { program })
}

pub(crate) fn remote_reattach_argument(value: &str) -> String {
    shell_quote(value)
}

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(
                    ch,
                    '@' | '%' | '_' | '+' | '=' | ':' | ',' | '.' | '/' | '-'
                )
        })
    {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn fits_unix_socket_path(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().len() <= 103
}

/// The machine's node name, as shown by tmux's `#h`.
pub(crate) fn hostname() -> Option<String> {
    let mut buffer = [0_u8; 256];
    let result =
        unsafe { libc::gethostname(buffer.as_mut_ptr().cast::<libc::c_char>(), buffer.len()) };
    if result != 0 {
        return None;
    }
    let end = buffer
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(buffer.len());
    let name = String::from_utf8_lossy(&buffer[..end]).into_owned();
    (!name.is_empty()).then_some(name)
}

pub(crate) fn local_datetime() -> Option<time::PrimitiveDateTime> {
    let mut timestamp: libc::time_t = 0;
    if unsafe { libc::time(&mut timestamp) } == -1 {
        return None;
    }
    local_datetime_of(timestamp)
}

/// Local wall-clock time of `seconds` since the Unix epoch.
pub(crate) fn local_datetime_at(seconds: i64) -> Option<time::PrimitiveDateTime> {
    local_datetime_of(libc::time_t::try_from(seconds).ok()?)
}

fn local_datetime_of(timestamp: libc::time_t) -> Option<time::PrimitiveDateTime> {
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&timestamp, &mut local) }.is_null() {
        return None;
    }
    datetime_from_tm(&local)
}

pub(crate) fn status_commands_supported() -> bool {
    true
}

pub(crate) fn configure_status_command(process: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    process.process_group(0);
}

pub(crate) struct StatusCommandGuard {
    process_group_id: Option<i32>,
}

impl StatusCommandGuard {
    pub(crate) fn new(child: &tokio::process::Child) -> std::io::Result<Self> {
        let process_id = child
            .id()
            .ok_or_else(|| std::io::Error::other("status command has no process id"))?;
        let process_group_id = i32::try_from(process_id)
            .map_err(|_| std::io::Error::other("status command process id exceeds i32"))?;
        Ok(Self {
            process_group_id: Some(process_group_id),
        })
    }
}

impl StatusCommandGuard {
    pub(crate) fn terminate(&mut self) {
        if let Some(process_group_id) = self.process_group_id.take() {
            // The command was spawned as this process group's leader. Killing the
            // group also cleans up background descendants on completion/cancellation.
            unsafe {
                libc::kill(-process_group_id, libc::SIGKILL);
            }
        }
    }
}

impl Drop for StatusCommandGuard {
    fn drop(&mut self) {
        self.terminate();
    }
}

fn datetime_from_tm(value: &libc::tm) -> Option<time::PrimitiveDateTime> {
    let month = time::Month::try_from(u8::try_from(value.tm_mon + 1).ok()?).ok()?;
    let date = time::Date::from_calendar_date(
        value.tm_year + 1900,
        month,
        u8::try_from(value.tm_mday).ok()?,
    )
    .ok()?;
    let time = time::Time::from_hms(
        u8::try_from(value.tm_hour).ok()?,
        u8::try_from(value.tm_min).ok()?,
        u8::try_from(value.tm_sec).ok()?,
    )
    .ok()?;
    Some(time::PrimitiveDateTime::new(date, time))
}

/// Whether `name` can be one entry of a directory here: anything without `/`
/// or NUL, which callers already refuse.
pub(crate) fn stores_file_name(_name: &str) -> bool {
    true
}

/// Creates `link` pointing at `target` as written; the target is never resolved.
pub(crate) fn create_symlink(target: &str, link: &std::path::Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Names a file by device and inode, so a path swapped for another file shows.
pub(crate) fn metadata_identity(metadata: &std::fs::Metadata) -> Option<super::FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    Some(super::FileIdentity {
        volume: metadata.dev(),
        index: metadata.ino(),
    })
}

/// Opens `path` for reading only if its last component is a regular file.
/// Why not `File::open` and then check: a path swapped for a FIFO would block
/// the open, and one swapped for a symlink would be followed. `O_NONBLOCK`
/// lets a FIFO open at once so it can be refused, and is cleared afterwards.
pub(crate) fn open_regular_nofollow(
    path: &std::path::Path,
) -> std::io::Result<(std::fs::File, super::FileIdentity)> {
    use std::os::fd::AsRawFd as _;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let fd = file.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let identity = metadata_identity(&metadata)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::Unsupported, "no file identity"))?;
    Ok((file, identity))
}

/// The rwx bits of `metadata`, without setuid, setgid, or sticky.
pub(crate) fn permission_bits(metadata: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o777
}

/// Opens a user file in the editor or the pager, at `line` when given. The
/// script is the one off-host panes run, so both sides fall back alike.
pub(crate) fn file_open_argv(
    path: &std::path::Path,
    line: Option<std::num::NonZeroU32>,
    mode: crate::api::schema::OpenFileMode,
) -> std::io::Result<Vec<String>> {
    let mode = match mode {
        crate::api::schema::OpenFileMode::Editor => "editor",
        crate::api::schema::OpenFileMode::Pager => "pager",
    };
    Ok(vec![
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        crate::offhost::editor::OPEN_SCRIPT.to_owned(),
        "sh".to_owned(),
        path.display().to_string(),
        line.map(|line| line.to_string()).unwrap_or_default(),
        mode.to_owned(),
    ])
}

/// Permission bits for display, including setuid, setgid and sticky.
pub(crate) fn display_mode(metadata: &std::fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(metadata.permissions().mode() & 0o7777)
}

/// Owner name of `metadata`, or the numeric uid when no account matches.
pub(crate) fn owner_name(metadata: &std::fs::Metadata) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let uid = metadata.uid();
    Some(user_name(uid).unwrap_or_else(|| uid.to_string()))
}

// Why not `getpwuid`: it returns a static buffer, and up to eight filesystem
// workers run at once.
fn user_name(uid: u32) -> Option<String> {
    let mut buffer = vec![0u8; 1024];
    loop {
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        let status = unsafe {
            libc::getpwuid_r(
                uid,
                &mut entry,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut found,
            )
        };
        if status == libc::ERANGE && buffer.len() < 1 << 20 {
            buffer.resize(buffer.len() * 2, 0);
            continue;
        }
        if status != 0 || found.is_null() || entry.pw_name.is_null() {
            return None;
        }
        let name = unsafe { std::ffi::CStr::from_ptr(entry.pw_name) };
        return Some(name.to_string_lossy().into_owned());
    }
}

pub(crate) fn set_permission_bits(path: &std::path::Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o777))
}

/// Sets the modification time of a file or directory, following symlinks.
pub(crate) fn set_path_modified(
    path: &std::path::Path,
    modified: std::time::SystemTime,
) -> std::io::Result<()> {
    std::fs::File::open(path)?.set_modified(modified)
}

pub(crate) fn set_default_plugin_pane_pwd(env: &mut Vec<(String, String)>, cwd: &std::path::Path) {
    if !env.iter().any(|(key, _)| key == "PWD") {
        env.push(("PWD".to_string(), cwd.display().to_string()));
    }
}

/// The `kill` target that names exactly one process, or `None`.
///
/// Why not `pid as pid_t`: values above `i32::MAX` wrap to zero or negative
/// targets, and `kill(-1, ..)` signals every process the user owns.
pub(crate) fn single_process_target(pid: u32) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pid).ok().filter(|&target| target > 0)
}

/// Whether `pid`, a child of this process, has exited but may not be reaped yet.
///
/// Why not `kill(pid, 0)`: a zombie still accepts signals, so a child whose reaper
/// task cannot run yet would look alive for the whole shutdown grace period.
/// `WNOWAIT` leaves the status for the owner of the child handle to collect.
pub(crate) fn child_has_exited(pid: u32) -> bool {
    let Some(target) = single_process_target(pid) else {
        return false;
    };
    let Ok(id) = libc::id_t::try_from(target) else {
        return false;
    };
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            id,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    // WNOHANG leaves the zeroed info untouched while the child is still running.
    result == 0 && info.si_signo == libc::SIGCHLD
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exited_child_is_reported_without_being_reaped() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "exit 7"])
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !child_has_exited(child.id()) {
            assert!(std::time::Instant::now() < deadline, "child never exited");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        assert_eq!(child.wait().unwrap().code(), Some(7));
    }

    #[test]
    fn a_running_child_has_not_exited() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();

        assert!(!child_has_exited(child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_process_that_is_not_our_child_is_never_reported_exited() {
        assert!(!child_has_exited(std::process::id()));
        assert!(!child_has_exited(0));
    }

    #[test]
    fn only_ids_of_one_process_become_kill_targets() {
        assert_eq!(single_process_target(0), None, "0 is the caller's group");
        assert_eq!(single_process_target(u32::MAX), None, "-1 is every process");
        assert_eq!(
            single_process_target(1 << 31),
            None,
            "wraps to a negative group"
        );
        assert_eq!(single_process_target(1), Some(1));
        assert_eq!(
            single_process_target(i32::MAX as u32),
            Some(libc::pid_t::MAX)
        );
    }

    #[test]
    fn server_hangup_evidence_expires() {
        assert!(!within_server_hangup_window(0, 100));
        assert!(within_server_hangup_window(100, 100));
        assert!(within_server_hangup_window(100, 5_100));
        assert!(!within_server_hangup_window(100, 5_101));
        assert!(!within_server_hangup_window(100, 99));
    }

    #[test]
    fn server_hangup_is_recorded_before_async_handling() {
        ignore_server_hangup();
        assert_eq!(unsafe { libc::raise(libc::SIGHUP) }, 0);
        assert!(server_hangup_is_recent());
    }

    #[test]
    fn server_signal_monitor_survives_hangup_and_reports_terminate() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            ignore_server_hangup();
            spawn_server_signal_monitor(move |signal| {
                let _ = tx.send(signal);
            });

            // An unhandled SIGHUP would end the test process here.
            // raise() runs the handler on this thread before returning, unlike kill().
            assert_eq!(unsafe { libc::raise(libc::SIGHUP) }, 0);
            assert!(server_hangup_is_recent());
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            assert!(rx.try_recv().is_err());

            assert_eq!(unsafe { libc::kill(libc::getpid(), libc::SIGTERM) }, 0);
            let signal = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
                .await
                .unwrap();
            assert_eq!(signal, Some(super::super::ServerQuitSignal::Terminate));
        });
    }

    #[test]
    fn plugin_pane_pwd_defaults_to_cwd_without_overriding_explicit_env() {
        let cwd = Path::new("/plugin-cwd");
        let mut derived = vec![("OTHER".to_string(), "value".to_string())];
        set_default_plugin_pane_pwd(&mut derived, cwd);
        assert!(derived.contains(&("PWD".to_string(), "/plugin-cwd".to_string())));

        let mut explicit = vec![("PWD".to_string(), "/caller-pwd".to_string())];
        set_default_plugin_pane_pwd(&mut explicit, cwd);
        assert_eq!(explicit, [("PWD".to_string(), "/caller-pwd".to_string())]);
    }

    #[test]
    fn remote_ssh_config_dir_rejects_overlong_control_socket_name() {
        let err = create_remote_ssh_config_dir(&"x".repeat(200)).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    }
}

/// Shared OpenSSH sockets outlive individual helpers. Never adopt a directory
/// belonging to another uid, a symlink, or a directory accessible by others.
pub(crate) fn shared_ssh_control_path(namespace: &Path, target: &str) -> std::io::Result<PathBuf> {
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStrExt;

    let dir = shared_ssh_dir()?;
    create_private_ssh_dir(&dir)?;
    let namespace = if namespace.is_absolute() {
        namespace.to_owned()
    } else {
        std::env::current_dir()?.join(namespace)
    };
    let mut hash = Sha256::new();
    hash.update(namespace.as_os_str().as_bytes());
    hash.update([0]);
    hash.update(target.as_bytes());
    // %C additionally scopes the socket to OpenSSH's resolved destination,
    // port and jump host, rather than merely the spelling of an alias.
    // Keep 96 bits of namespace/target hash plus OpenSSH's 160-bit %C.
    let hash = format!("{:x}", hash.finalize());
    let path = dir.join(format!("{}-%C", &hash[..24]));
    // OpenSSH first binds ControlPath + '.' + 16 random characters, then
    // renames it. Reserve those 17 bytes, not just the final socket's length.
    let expanded = path.to_string_lossy().replace("%C", &"0".repeat(40));
    let staging = PathBuf::from(format!("{expanded}.{}", "0".repeat(16)));
    if !fits_unix_socket_path(&staging) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "SSH control socket staging path exceeds the Unix socket length limit",
        ));
    }
    Ok(path)
}

/// Makes the directory of a `ControlPath` from [`shared_ssh_control_path`]
/// usable again after a `/tmp` cleaner removed it, so OpenSSH can bind the
/// master socket there.
///
/// Why not trust a saved path and create its parent: a pane keeps the path
/// across reconnects and cold restores, and a path outside this user's herdr
/// directory is one herdr cannot vouch for.
pub(crate) fn ensure_shared_ssh_control_dir(control_path: &Path) -> std::io::Result<()> {
    ensure_ssh_control_dir_in(&shared_ssh_dir()?, control_path)
}

fn ensure_ssh_control_dir_in(dir: &Path, control_path: &Path) -> std::io::Result<()> {
    if control_path.parent() != Some(dir) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "SSH control path is outside the herdr control directory",
        ));
    }
    create_private_ssh_dir(dir)
}

/// `/tmp/hssh-<euid>`, once `/tmp` itself is a root-owned sticky directory.
fn shared_ssh_dir() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;

    // Validate the resolved system temp directory, but retain the short /tmp
    // spelling for sockets. On macOS /tmp resolves to /private/tmp; those extra
    // bytes would consume the space OpenSSH needs for its staging suffix.
    let base = Path::new("/tmp");
    let resolved_base = std::fs::canonicalize(base)?;
    let metadata = std::fs::symlink_metadata(&resolved_base)?;
    if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o1000 == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "unsafe SSH control directory parent",
        ));
    }
    Ok(base.join(format!("hssh-{}", unsafe { libc::geteuid() })))
}

/// Creates `dir` with mode 0700 unless it exists, then refuses it unless it
/// is private to the current user.
fn create_private_ssh_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    validate_shared_ssh_dir(dir)
}

fn validate_shared_ssh_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(dir)?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o7777 != 0o700
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "SSH control directory must be owned by the current user, mode 0700, and not a symlink",
        ));
    }
    Ok(())
}

pub(crate) struct PinnedSshControlSocket {
    pub(crate) alias: PathBuf,
    original: PathBuf,
    dev: u64,
    ino: u64,
}

impl PinnedSshControlSocket {
    pub(crate) fn new(path: &Path) -> std::io::Result<Self> {
        use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt};
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_PIN: AtomicU64 = AtomicU64::new(0);

        let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        validate_shared_ssh_dir(parent)?;
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.file_type().is_socket() || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "SSH control path must be a socket owned by the current user",
            ));
        }
        let directory = parent.join(format!(
            "r-{}-{}",
            std::process::id(),
            NEXT_PIN.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let pinned = Self {
            alias: directory.join("ctl"),
            original: path.to_owned(),
            dev: metadata.dev(),
            ino: metadata.ino(),
        };
        // A separate name pins the old inode; a replacement cannot receive its stop request.
        std::fs::hard_link(path, &pinned.alias)?;
        let linked = std::fs::symlink_metadata(&pinned.alias)?;
        if (linked.dev(), linked.ino()) != (pinned.dev, pinned.ino) {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        Ok(pinned)
    }

    pub(crate) fn is_current(&self) -> std::io::Result<bool> {
        use std::os::unix::fs::MetadataExt;
        match std::fs::symlink_metadata(&self.original) {
            Ok(metadata) => Ok((metadata.dev(), metadata.ino()) == (self.dev, self.ino)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

impl Drop for PinnedSshControlSocket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.alias);
        if let Some(directory) = self.alias.parent() {
            let _ = std::fs::remove_dir(directory);
        }
    }
}

#[cfg(test)]
mod shared_ssh_tests {
    use super::*;

    #[test]
    fn pinned_ssh_socket_connects_old_listener_after_original_is_replaced() {
        use std::io::{Read as _, Write as _};
        use std::os::unix::net::{UnixListener, UnixStream};

        let directory = create_remote_ssh_config_dir("ctl").unwrap();
        let path = directory.join("ctl");
        let old = UnixListener::bind(&path).unwrap();
        let pinned = PinnedSshControlSocket::new(&path).unwrap();
        assert!(pinned.is_current().unwrap());
        std::fs::remove_file(&path).unwrap();
        let replacement = UnixListener::bind(&path).unwrap();
        assert!(!pinned.is_current().unwrap());
        let mut client = UnixStream::connect(&pinned.alias).unwrap();
        let (mut server, _) = old.accept().unwrap();
        server.write_all(b"old").unwrap();
        let mut reply = [0; 3];
        client.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"old");
        let alias = pinned.alias.clone();
        drop(pinned);
        assert!(!alias.exists());
        let _client = UnixStream::connect(&path).unwrap();
        replacement.accept().unwrap();
        drop((old, replacement));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ssh_socket_pin_rejects_files_symlinks_and_public_parent() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        use std::os::unix::net::UnixListener;

        let directory = create_remote_ssh_config_dir("ctl").unwrap();
        let file = directory.join("file");
        std::fs::write(&file, b"not a socket").unwrap();
        assert!(PinnedSshControlSocket::new(&file).is_err());
        let path = directory.join("ctl");
        let _listener = UnixListener::bind(&path).unwrap();
        let link = directory.join("link");
        symlink(&path, &link).unwrap();
        assert!(PinnedSshControlSocket::new(&link).is_err());
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(PinnedSshControlSocket::new(&path).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn shared_ssh_control_path_is_stable_scoped_and_bounded() {
        let path = shared_ssh_control_path(Path::new("/config/one"), "user@host").unwrap();
        assert_eq!(
            path,
            shared_ssh_control_path(Path::new("/config/one"), "user@host").unwrap()
        );
        assert_ne!(
            path,
            shared_ssh_control_path(Path::new("/config/two"), "user@host").unwrap()
        );
        assert_ne!(
            path,
            shared_ssh_control_path(Path::new("/config/one"), "other@host").unwrap()
        );
        let expanded = path.to_string_lossy().replace("%C", &"f".repeat(40));
        assert!(fits_unix_socket_path(&PathBuf::from(&expanded)));
        // OpenSSH binds this temporary socket before renaming it to ControlPath.
        assert!(fits_unix_socket_path(&PathBuf::from(format!(
            "{expanded}.QuuYe7ZFE2HYeAE4"
        ))));
        validate_shared_ssh_dir(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn shared_ssh_staging_path_fits_with_maximum_uid_width() {
        let path = shared_ssh_control_path(Path::new("/config/one"), "user@host").unwrap();
        let directory = path.parent().unwrap();
        let name = directory.file_name().unwrap().to_string_lossy();
        let prefix = name.trim_end_matches(|ch: char| ch.is_ascii_digit());
        let maximum_uid_directory = directory
            .parent()
            .unwrap()
            .join(format!("{prefix}{}", u32::MAX));
        let expanded = maximum_uid_directory
            .join(path.file_name().unwrap())
            .to_string_lossy()
            .replace("%C", &"f".repeat(40));
        assert!(fits_unix_socket_path(&PathBuf::from(format!(
            "{expanded}.QuuYe7ZFE2HYeAE4"
        ))));
    }

    #[test]
    fn shared_ssh_directory_rejects_symlinks_and_public_modes() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = create_remote_ssh_config_dir("ctl").unwrap();
        let link = dir.join("link");
        symlink(&dir, &link).unwrap();
        assert_eq!(
            validate_shared_ssh_dir(&link).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            validate_shared_ssh_dir(&dir).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_removed_control_directory_is_recreated_private() {
        use std::os::unix::fs::PermissionsExt;
        let parent = create_remote_ssh_config_dir("ctl").unwrap();
        let dir = parent.join("hssh");
        std::fs::create_dir(&dir).unwrap();
        std::fs::remove_dir(&dir).unwrap();

        ensure_ssh_control_dir_in(&dir, &dir.join("abc-%C")).unwrap();

        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o700);
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn an_existing_private_control_directory_is_kept_with_its_sockets() {
        let parent = create_remote_ssh_config_dir("ctl").unwrap();
        let dir = parent.join("hssh");
        ensure_ssh_control_dir_in(&dir, &dir.join("abc-%C")).unwrap();
        let socket = dir.join("abc-live");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();

        ensure_ssh_control_dir_in(&dir, &dir.join("abc-%C")).unwrap();

        assert!(socket.exists());
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn an_unsafe_control_directory_is_refused() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let parent = create_remote_ssh_config_dir("ctl").unwrap();
        let public = parent.join("public");
        std::fs::create_dir(&public).unwrap();
        std::fs::set_permissions(&public, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = parent.join("link");
        symlink(&parent, &link).unwrap();

        for dir in [&public, &link] {
            assert_eq!(
                ensure_ssh_control_dir_in(dir, &dir.join("abc-%C"))
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::PermissionDenied
            );
        }
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn a_control_path_outside_the_herdr_directory_is_refused_untouched() {
        let parent = create_remote_ssh_config_dir("ctl").unwrap();
        let dir = parent.join("hssh");
        let elsewhere = parent.join("elsewhere");

        let err = ensure_ssh_control_dir_in(&dir, &elsewhere.join("abc-%C")).unwrap_err();

        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(!dir.exists() && !elsewhere.exists());
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn the_control_path_herdr_computes_is_ready_to_use() {
        let path = shared_ssh_control_path(Path::new("/config/one"), "user@host").unwrap();

        ensure_shared_ssh_control_dir(&path).unwrap();
    }
}

#[cfg(test)]
mod open_regular_nofollow_tests {
    use super::*;

    fn dir(label: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("herdr-nofollow-{}-{label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn a_regular_file_opens_with_the_identity_its_metadata_reports() {
        let dir = dir("regular");
        let file = dir.join("f");
        std::fs::write(&file, b"abc").unwrap();

        let (_, identity) = open_regular_nofollow(&file).unwrap();

        let metadata = std::fs::symlink_metadata(&file).unwrap();
        assert_eq!(Some(identity), metadata_identity(&metadata));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_symlink_is_refused_even_when_it_points_at_a_regular_file() {
        let dir = dir("link");
        std::fs::write(dir.join("f"), b"abc").unwrap();
        std::os::unix::fs::symlink(dir.join("f"), dir.join("l")).unwrap();

        assert!(open_regular_nofollow(&dir.join("l")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fifo_is_refused_without_blocking_for_a_writer() {
        let dir = dir("fifo");
        let fifo = std::ffi::CString::new(dir.join("p").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);

        let error = open_regular_nofollow(&dir.join("p")).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_is_refused() {
        let dir = dir("dir");
        assert!(open_regular_nofollow(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_opened_file_blocks_instead_of_returning_would_block() {
        use std::io::Read as _;
        let dir = dir("blocking");
        std::fs::write(dir.join("f"), b"abc").unwrap();
        let (mut file, _) = open_regular_nofollow(&dir.join("f")).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert_eq!(text, "abc");
        let flags = unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&file), libc::F_GETFL) };
        assert_eq!(flags & libc::O_NONBLOCK, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod file_open_tests {
    use super::file_open_argv;
    use crate::api::schema::OpenFileMode;
    use std::num::NonZeroU32;

    struct Dir(std::path::PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir(name: &str) -> Dir {
        let path =
            std::env::temp_dir().join(format!("herdr-file-open-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Dir(path)
    }

    /// A stand-in program that prints its arguments, one per line.
    fn tool(dir: &Dir, name: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.0.join(name);
        std::fs::write(&path, format!("#!/bin/sh\nprintf '{name}:%s\\n' \"$@\"\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn run(
        argv: &[String],
        path_env: &std::path::Path,
        vars: &[(&str, &str)],
        stdin: &[u8],
    ) -> String {
        use std::io::Write;
        let mut command = std::process::Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .env("PATH", path_env)
            .env_remove("PAGER")
            .env_remove("EDITOR")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        for (key, value) in vars {
            command.env(key, value);
        }
        let mut child = command.spawn().unwrap();
        child.stdin.take().unwrap().write_all(stdin).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// A stand-in that refuses `--version`, like a BusyBox applet.
    fn busybox_tool(dir: &Dir, name: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.0.join(name);
        std::fs::write(
            &path,
            format!("#!/bin/sh\n[ \"$1\" = --version ] && exit 1\nprintf '{name}:%s\\n' \"$@\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_editor_and_a_configured_pager_get_the_line_before_the_quoted_path() {
        let tools = dir("configured");
        tool(&tools, "vim");
        tool(&tools, "most");
        let file = tools.0.join("it's a file.txt");
        std::fs::write(&file, "text").unwrap();
        let line = NonZeroU32::new(12);

        let editor = run(
            &file_open_argv(&file, line, OpenFileMode::Editor).unwrap(),
            &tools.0,
            &[("EDITOR", "vim -u NONE")],
            b"",
        );
        let pager = run(
            &file_open_argv(&file, line, OpenFileMode::Pager).unwrap(),
            &tools.0,
            &[("PAGER", "most")],
            b"",
        );
        let no_line = run(
            &file_open_argv(&file, None, OpenFileMode::Editor).unwrap(),
            &tools.0,
            &[("EDITOR", "vim")],
            b"",
        );

        assert_eq!(
            editor,
            format!("vim:-u\nvim:NONE\nvim:+12\nvim:{}\n", file.display())
        );
        // A pager other than `less` may end at the last line, so Enter closes it.
        assert_eq!(
            pager,
            format!("most:+12\nmost:{}\n\n[press Enter] ", file.display())
        );
        assert_eq!(no_line, format!("vim:{}\n", file.display()));
    }

    #[test]
    fn programs_that_would_read_the_line_as_a_file_name_get_only_the_path() {
        let tools = dir("no-line");
        tool(&tools, "code");
        busybox_tool(&tools, "vi");
        busybox_tool(&tools, "less");
        let file = tools.0.join("a.txt");
        std::fs::write(&file, "text").unwrap();
        let line = NonZeroU32::new(5);
        let shown = file.display();

        let code = run(
            &file_open_argv(&file, line, OpenFileMode::Editor).unwrap(),
            &tools.0,
            &[("EDITOR", "code --wait")],
            b"",
        );
        let busybox_vi = run(
            &file_open_argv(&file, line, OpenFileMode::Editor).unwrap(),
            &tools.0,
            &[],
            b"",
        );
        let busybox_less = run(
            &file_open_argv(&file, line, OpenFileMode::Pager).unwrap(),
            &tools.0,
            &[],
            b"",
        );

        assert_eq!(code, format!("code:--wait\ncode:{shown}\n"));
        assert_eq!(busybox_vi, format!("vi:{shown}\n"));
        assert_eq!(busybox_less, format!("less:{shown}\n"));
    }

    #[test]
    fn without_pager_the_pager_falls_back_to_less_then_more_then_cat() {
        let less = dir("less");
        tool(&less, "less");
        tool(&less, "more");
        let more = dir("more");
        tool(&more, "more");
        let none = dir("none");
        let file = less.0.join("a.txt");
        std::fs::write(&file, "body\n").unwrap();
        let argv = file_open_argv(&file, NonZeroU32::new(3), OpenFileMode::Pager).unwrap();
        let shown = file.display();

        assert_eq!(
            run(&argv, &less.0, &[], b""),
            format!("less:-+F\nless:+3\nless:{shown}\n")
        );
        assert_eq!(
            run(&argv, &more.0, &[], b""),
            format!("more:+3\nmore:{shown}\n\n[press Enter] ")
        );
        let cat_path = String::from_utf8(
            std::process::Command::new("/bin/sh")
                .args(["-c", "command -v cat"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        std::os::unix::fs::symlink(cat_path.trim(), none.0.join("cat")).unwrap();
        let cat = run(&argv, &none.0, &[], b"\n");
        assert!(cat.starts_with("body\n"), "{cat}");
        assert!(!cat.contains("+3"), "{cat}");
    }
}
