use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::thread;

use async_channel::Receiver;
use interprocess::local_socket::{prelude::*, GenericNamespaced, ListenerOptions, Stream};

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
    thread::Builder::new()
        .name("lumen-instance".into())
        .spawn(move || {
            for connection in listener.incoming() {
                let Ok(connection) = connection else {
                    continue;
                };
                let mut line = String::new();
                if BufReader::new(connection).read_line(&mut line).is_err() {
                    continue;
                }
                let Some(paths) = decode_paths(line.trim_end_matches(['\r', '\n'])) else {
                    continue;
                };
                if tx.send_blocking(paths).is_err() {
                    break;
                }
            }
        })?;
    Ok(InstanceServer { receiver: rx })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_batch_roundtrip_handles_newlines_and_unicode() {
        let paths = vec![
            PathBuf::from("C:/图片/a\nb.jpg"),
            PathBuf::from("C:/dir/新 建/photo.jpg"),
        ];
        let encoded = encode_paths(&paths).unwrap();
        let decoded =
            decode_paths(std::str::from_utf8(&encoded).unwrap()).unwrap();
        assert_eq!(decoded, paths);
        assert!(decode_paths("not json").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn path_batch_roundtrip_preserves_unpaired_surrogates() {
        use std::os::windows::ffi::OsStringExt;

        let path = PathBuf::from(std::ffi::OsString::from_wide(&[0x41, 0xD800, 0x42]));
        let encoded = encode_paths(std::slice::from_ref(&path)).unwrap();
        let decoded =
            decode_paths(std::str::from_utf8(&encoded).unwrap()).unwrap();
        assert_eq!(decoded, vec![path]);
    }
}
