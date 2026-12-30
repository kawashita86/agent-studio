//! PTY abstraction used by the agent manager.
//!
//! [`NativePtyBackend`] wraps `portable-pty` (ConPTY on Windows). The manager only
//! talks to the [`PtyBackend`] trait so tests can use [`super::fake_pty::FakePtyBackend`].

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::sync::Arc;

use anyhow::{Context, Result};
use parking_lot::Mutex;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// Everything needed to start one process in a PTY.
#[derive(Debug, Clone)]
pub struct PtySpawnRequest {
    pub cmd: String,
    pub args: Vec<String>,
    /// Working directory; empty means inherit.
    pub cwd: String,
    /// The complete environment (the parent env is NOT inherited).
    pub env: HashMap<String, String>,
    pub cols: u16,
    pub rows: u16,
}

/// Resize / signal handle of a running PTY. Dropping it closes the PTY.
pub trait PtyControl: Send {
    fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()>;
    /// `force == false`: graceful (SIGTERM on Unix; Windows has no graceful signal, so it kills).
    /// `force == true`: SIGKILL / TerminateProcess.
    fn terminate(&mut self, force: bool);
}

/// Blocks until the process exits and returns its exit code (1 when unknown).
pub trait PtyWaiter: Send {
    fn wait(&mut self) -> i32;
}

/// A spawned process: blocking reader/writer plus control and wait handles.
pub struct PtyProcess {
    pub pid: Option<u32>,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub control: Box<dyn PtyControl>,
    pub waiter: Box<dyn PtyWaiter>,
}

pub trait PtyBackend: Send + Sync + 'static {
    fn spawn(&self, request: &PtySpawnRequest) -> Result<PtyProcess>;
}

/// Run the reader and waiter of a spawned process on two threads.
///
/// `on_data` gets every chunk, then `on_exit` the exit code once the process ended and the reader
/// had up to 500 ms to deliver the last output (ConPTY only closes the reader with the console).
/// Shared by free terminals and the agent manager (which adds run ids in its callbacks).
pub fn pump(
    name: &str,
    reader: Box<dyn Read + Send>,
    waiter: Box<dyn PtyWaiter>,
    on_data: impl Fn(&[u8]) + Send + 'static,
    on_exit: impl FnOnce(i32) + Send + 'static,
) {
    pump_with_eof(name, reader, waiter, on_data, || {}, on_exit);
}

/// [`pump`] with `on_eof`, called on the reader thread once the reader ended (before the exit
/// is announced, so everything the process printed has been delivered by then).
pub fn pump_with_eof(
    name: &str,
    mut reader: Box<dyn Read + Send>,
    mut waiter: Box<dyn PtyWaiter>,
    on_data: impl Fn(&[u8]) + Send + 'static,
    on_eof: impl FnOnce() + Send + 'static,
    on_exit: impl FnOnce(i32) + Send + 'static,
) {
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let spawned = std::thread::Builder::new()
        .name(format!("{name}-read"))
        .spawn(move || {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => on_data(&buf[..n]),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break, // EIO on Linux once the child closed the PTY
                }
            }
            on_eof();
            let _ = done_tx.send(());
        });
    if let Err(err) = spawned {
        tracing::error!(%err, "cannot start the PTY reader thread");
    }
    let spawned = std::thread::Builder::new()
        .name(format!("{name}-wait"))
        .spawn(move || {
            let code = waiter.wait();
            let _ = done_rx.recv_timeout(std::time::Duration::from_millis(500));
            on_exit(code);
        });
    if let Err(err) = spawned {
        tracing::error!(%err, "cannot start the PTY waiter thread");
    }
}

/// The real thing: `portable-pty`.
#[derive(Debug, Default, Clone, Copy)]
pub struct NativePtyBackend;

struct NativeControl {
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    #[cfg_attr(not(unix), allow(dead_code))]
    pid: Option<u32>,
}

impl PtyControl for NativeControl {
    fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        self.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| io::Error::other(e.to_string()))
    }

    fn terminate(&mut self, force: bool) {
        #[cfg(unix)]
        if let Some(pid) = self.pid.and_then(|p| i32::try_from(p).ok()) {
            use nix::sys::signal::{Signal, kill};
            let signal = if force {
                Signal::SIGKILL
            } else {
                Signal::SIGTERM
            };
            // ESRCH (already gone) is fine.
            let _ = kill(nix::unistd::Pid::from_raw(pid), signal);
            return;
        }
        let _ = force;
        let _ = self.killer.kill();
    }
}

struct NativeWaiter(Box<dyn portable_pty::Child + Send>);

impl PtyWaiter for NativeWaiter {
    fn wait(&mut self) -> i32 {
        match self.0.wait() {
            Ok(status) => i32::try_from(status.exit_code()).unwrap_or(1),
            Err(_) => 1,
        }
    }
}

impl PtyBackend for NativePtyBackend {
    fn spawn(&self, req: &PtySpawnRequest) -> Result<PtyProcess> {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: req.rows,
                cols: req.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("opening a PTY")?;
        let mut cmd = CommandBuilder::new(&req.cmd);
        cmd.args(&req.args);
        if !req.cwd.is_empty() {
            cmd.cwd(&req.cwd);
        }
        cmd.env_clear();
        for (k, v) in &req.env {
            cmd.env(k, v);
        }
        let child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("spawning {}", req.cmd))?;
        // Drop our slave handle, otherwise the reader never sees EOF after the child exits.
        drop(pair.slave);
        let pid = child.process_id();
        let killer = child.clone_killer();
        let reader = pair
            .master
            .try_clone_reader()
            .context("cloning the PTY reader")?;
        let writer = pair.master.take_writer().context("taking the PTY writer")?;
        // ConPTY emits a cursor-position query (`ESC [ 6 n`) at startup and the child does not
        // run until the terminal answers it, so answer it ourselves (Windows only).
        let (reader, writer): (Box<dyn Read + Send>, Box<dyn Write + Send>) = if cfg!(windows) {
            let shared = Arc::new(Mutex::new(writer));
            (
                Box::new(DsrResponder::new(reader, shared.clone())),
                Box::new(SharedWriter(shared)),
            )
        } else {
            (reader, writer)
        };
        Ok(PtyProcess {
            pid,
            reader,
            writer,
            control: Box::new(NativeControl {
                master: pair.master,
                killer,
                pid,
            }),
            waiter: Box::new(NativeWaiter(child)),
        })
    }
}

/// Writer shared between the manager and the [`DsrResponder`].
struct SharedWriter(Arc<Mutex<Box<dyn Write + Send>>>);

impl Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().flush()
    }
}

const DSR_QUERY: &[u8] = b"\x1b[6n";
const DSR_REPLY: &[u8] = b"\x1b[1;1R";
/// Least size of a read from the PTY, however small the caller's buffer is.
const DSR_READ: usize = 4096;

/// Reader that answers every cursor-position query (DSR) found in the output stream and removes
/// it from what it passes on, so that no terminal widget answers a second time (a second reply
/// reaches the program as typed input). A query may be split across reads: a trailing start of
/// one is held back until the next read tells, or passed on at the end of the stream.
struct DsrResponder<R> {
    inner: R,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    /// Trailing bytes that may start a split query.
    held: Vec<u8>,
    /// Output not yet taken by the caller.
    ready: Vec<u8>,
    ended: bool,
}

impl<R> DsrResponder<R> {
    fn new(inner: R, writer: Arc<Mutex<Box<dyn Write + Send>>>) -> Self {
        Self {
            inner,
            writer,
            held: Vec::new(),
            ready: Vec::new(),
            ended: false,
        }
    }

    fn scan(&mut self, chunk: &[u8]) {
        let mut data = std::mem::take(&mut self.held);
        data.extend_from_slice(chunk);
        let mut rest = data.as_slice();
        while let Some(at) = rest.windows(DSR_QUERY.len()).position(|w| w == DSR_QUERY) {
            self.ready.extend_from_slice(&rest[..at]);
            rest = &rest[at + DSR_QUERY.len()..];
            let mut w = self.writer.lock();
            let _ = w.write_all(DSR_REPLY).and_then(|()| w.flush());
        }
        // The longest tail that is a proper prefix of the query.
        let first = rest.len().saturating_sub(DSR_QUERY.len() - 1);
        let split = (first..rest.len())
            .find(|i| DSR_QUERY.starts_with(&rest[*i..]))
            .unwrap_or(rest.len());
        self.ready.extend_from_slice(&rest[..split]);
        self.held = rest[split..].to_vec();
    }

    fn end(&mut self) {
        self.ended = true;
        self.ready.append(&mut self.held);
    }
}

impl<R: Read> Read for DsrResponder<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        // Returning 0 means the end: read on while there is nothing to pass on.
        while self.ready.is_empty() && !self.ended {
            let mut chunk = vec![0; buf.len().max(DSR_READ)];
            match self.inner.read(&mut chunk) {
                Ok(0) => self.end(),
                Ok(n) => self.scan(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted || self.held.is_empty() => {
                    return Err(e);
                }
                // The held bytes go out first; the stream is over.
                Err(_) => self.end(),
            }
        }
        let n = buf.len().min(self.ready.len());
        buf[..n].copy_from_slice(&self.ready[..n]);
        self.ready.drain(..n);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sink(Arc<Mutex<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Delivers one chunk per read, like a PTY.
    struct Chunks(std::collections::VecDeque<Vec<u8>>);
    impl Read for Chunks {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Some(mut chunk) = self.0.pop_front() else {
                return Ok(0);
            };
            let n = buf.len().min(chunk.len());
            buf[..n].copy_from_slice(&chunk[..n]);
            if n < chunk.len() {
                self.0.push_front(chunk.split_off(n));
            }
            Ok(n)
        }
    }

    /// What is passed on and what is replied, reading with a buffer of `size` bytes.
    fn run(chunks: &[&[u8]], size: usize) -> (Vec<u8>, Vec<u8>) {
        let sink = Arc::new(Mutex::new(Vec::new()));
        let writer: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(Box::new(Sink(sink.clone()))));
        // An empty chunk would read as the end.
        let chunks = chunks.iter().filter(|c| !c.is_empty());
        let inner = Chunks(chunks.map(|c| c.to_vec()).collect());
        let mut reader = DsrResponder::new(inner, writer);
        let (mut out, mut buf) = (Vec::new(), vec![0; size]);
        loop {
            let n = reader.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        let replies = sink.lock().clone();
        (out, replies)
    }

    #[test]
    fn answers_a_query_and_removes_it_from_the_output() {
        let (out, replies) = run(&[b"a\x1b[6nb\x1b[6n"], 64);
        assert_eq!(out, b"ab");
        assert_eq!(replies, [DSR_REPLY, DSR_REPLY].concat());
    }

    #[test]
    fn answers_a_query_split_anywhere_also_with_a_small_buffer() {
        let text: &[u8] = b"xx\x1b[6nyy";
        for at in 0..=text.len() {
            for size in [1, 3, 64] {
                let (out, replies) = run(&[&text[..at], &text[at..]], size);
                assert_eq!(out, b"xxyy", "split at {at}, buffer {size}");
                assert_eq!(replies, DSR_REPLY, "split at {at}, buffer {size}");
            }
        }
        let bytes: Vec<&[u8]> = text.chunks(1).collect();
        assert_eq!(run(&bytes, 2), (b"xxyy".to_vec(), DSR_REPLY.to_vec()));
    }

    #[test]
    fn a_read_of_only_a_query_is_not_the_end() {
        let (out, _) = run(&[b"\x1b[6n", b"after"], 64);
        assert_eq!(out, b"after");
    }

    #[test]
    fn other_output_passes_unchanged_and_held_bytes_leave_at_the_end() {
        let chunks: [&[u8]; 4] = [b"hello \x1b", b"[31mred\x1b", b"\x1b[0m", b"end\x1b["];
        let (out, replies) = run(&chunks, 64);
        assert_eq!(out, chunks.concat());
        assert!(replies.is_empty());
        assert_eq!(run(&[b"\x1b"], 64).0, b"\x1b");
    }
}
