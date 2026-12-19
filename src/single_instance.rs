use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;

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

pub fn forward(paths: &[PathBuf]) -> io::Result<()> {
    let name = socket_name();
    let name = name.as_str().to_ns_name::<GenericNamespaced>()?;
    let mut stream = Stream::connect(name)?;
    for path in paths {
        stream.write_all(path.to_string_lossy().as_bytes())?;
        stream.write_all(b"\n")?;
    }
    stream.flush()
}

pub fn listen() -> io::Result<InstanceServer> {
    let name = socket_name();
    let name = name.as_str().to_ns_name::<GenericNamespaced>()?;
    let listener = ListenerOptions::new().name(name).create_sync()?;
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("lumen-instance".into())
        .spawn(move || {
            for connection in listener.incoming() {
                let Ok(connection) = connection else {
                    continue;
                };
                let paths = BufReader::new(connection)
                    .lines()
                    .map_while(Result::ok)
                    .filter(|line| !line.is_empty())
                    .map(PathBuf::from)
                    .collect::<Vec<_>>();
                if tx.send(paths).is_err() {
                    break;
                }
            }
        })?;
    Ok(InstanceServer { receiver: rx })
}
