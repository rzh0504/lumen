use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use async_channel::Receiver;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, Stream, prelude::*};

const MAX_REQUEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ACTIVE_READERS: usize = 32;
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(10);

struct ActiveReaderGuard(Arc<AtomicUsize>);

impl Drop for ActiveReaderGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub struct InstanceServer {
    receiver: Receiver<Vec<PathBuf>>,
}

impl InstanceServer {
    pub fn into_receiver(self) -> Receiver<Vec<PathBuf>> {
        self.receiver
    }
}

fn socket_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let user_hex: String = user.bytes().map(|b| format!("{b:02x}")).collect();
    format!("lumen-{user_hex}.sock")
}

#[cfg(windows)]
fn encode_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().collect()
}

#[cfg(windows)]
fn decode_path(units: &[u16]) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_wide(units))
}

#[cfg(unix)]
fn encode_path(path: &Path) -> Vec<u16> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str()
        .as_bytes()
        .iter()
        .map(|&byte| byte as u16)
        .collect()
}

#[cfg(unix)]
fn decode_path(units: &[u16]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let bytes: Vec<u8> = units.iter().map(|&unit| unit as u8).collect();
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}

#[cfg(not(any(windows, unix)))]
fn encode_path(path: &Path) -> Vec<u16> {
    path.to_string_lossy().encode_utf16().collect()
}

#[cfg(not(any(windows, unix)))]
fn decode_path(units: &[u16]) -> PathBuf {
    PathBuf::from(String::from_utf16_lossy(units))
}

/// Encodes one connection payload as a JSON array of UTF-16 code unit arrays,
/// which preserves newlines and unpaired surrogates in Windows paths.
fn encode_paths(paths: &[PathBuf]) -> serde_json::Result<Vec<u8>> {
    let encoded: Vec<Vec<u16>> = paths.iter().map(|path| encode_path(path)).collect();
    serde_json::to_vec(&encoded)
}

fn decode_paths(line: &str) -> Option<Vec<PathBuf>> {
    let encoded: Vec<Vec<u16>> = serde_json::from_str(line).ok()?;
    Some(encoded.iter().map(|units| decode_path(units)).collect())
}

pub fn forward(paths: &[PathBuf]) -> io::Result<()> {
    let name = socket_name();
    let name = name.as_str().to_ns_name::<GenericNamespaced>()?;
    let payload = encode_paths(paths).map_err(io::Error::other)?;
    let mut stream = Stream::connect(name)?;
    stream.write_all(&payload)?;
    stream.write_all(b"\n")?;
    stream.flush()
}

pub fn listen() -> io::Result<InstanceServer> {
    let name = socket_name();
    let name = name.as_str().to_ns_name::<GenericNamespaced>()?;
    let listener = ListenerOptions::new().name(name).create_sync()?;
    let (tx, rx) = async_channel::unbounded::<Vec<PathBuf>>();
    let active = Arc::new(AtomicUsize::new(0));
    thread::Builder::new()
        .name("lumen-instance".into())
        .spawn(move || {
            for connection in listener.incoming() {
                let Ok(connection) = connection else {
                    continue;
                };
                if active.fetch_add(1, Ordering::Relaxed) >= MAX_ACTIVE_READERS {
                    active.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                let tx = tx.clone();
                let active_readers = Arc::clone(&active);
                if thread::Builder::new()
                    .name("lumen-instance-conn".into())
                    .spawn(move || {
                        let _guard = ActiveReaderGuard(active_readers);
                        // Windows named pipes do not support recv timeouts; concurrency
                        // and byte caps bound stuck connections there.
                        let _ = connection.set_recv_timeout(Some(REQUEST_READ_TIMEOUT));
                        let mut reader = BufReader::new(connection).take(MAX_REQUEST_BYTES);
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_err() || !line.ends_with('\n') {
                            return;
                        }
                        if let Some(paths) = decode_paths(line.trim_end_matches(['\r', '\n'])) {
                            let _ = tx.try_send(paths);
                        }
                    })
                    .is_err()
                {
                    active.fetch_sub(1, Ordering::Relaxed);
                }
            }
        })?;
    Ok(InstanceServer { receiver: rx })
}
