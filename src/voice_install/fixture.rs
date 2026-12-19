//! Test-only loopback pack. Pause one response mid-body until the UI cancels.
use super::*;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread,
};

const GRAPH: &[u8] = &[0x3a, 0]; // ModelProto with an empty graph
const HASH: &str = "7648eb81c4e9fef7b51879c6fcd6fb4b8863eea0cb2a978c508711dc52c80041";
const LIB: &[u8] = b"test runtime";
pub(crate) const LIB_NAME: &str = "fixture-library";
const FILES: &[Artifact<'_>] = &[
    ("int8/content_160ms.onnx", 2, HASH),
    ("int8/speaker.onnx", 2, HASH),
    ("int8/dit_120ms.onnx", 2, HASH),
    ("int8/vocoder.onnx", 2, HASH),
];

thread_local! {
    static SOURCE: RefCell<Option<Source>> = const { RefCell::new(None) };
}
#[derive(Clone)]
pub(super) struct Source {
    base: String,
    url: String,
    size: u64,
    digest: String,
}
pub(super) fn current() -> Option<Source> {
    SOURCE.with_borrow(Clone::clone)
}
impl Source {
    pub(super) fn pack(&self) -> Pack<'_> {
        Pack {
            base: &self.base,
            wheel: (&self.url, self.size, &self.digest),
            files: FILES,
            libs: &[(
                LIB_NAME,
                LIB_NAME,
                12,
                "cd563f6ab70b12f7e4b7c1768fc5bd910c8e881ee83b13a11cc0f7c8e17a62e6",
            )],
            graphs: &[("dit_120ms", 2, HASH), ("vocoder", 2, HASH)],
        }
    }
}

pub(crate) struct Server {
    pub requests: Receiver<String>,
    pub resume: Sender<()>,
    pub paused: Receiver<()>,
    stop: Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Server {
    pub fn start() -> Self {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in ["LICENSE", "ThirdPartyNotices.txt", "capi/fixture-library"] {
            archive
                .start_file(
                    format!("onnxruntime/{name}"),
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
            archive.write_all(LIB).unwrap();
        }
        let wheel = archive.finish().unwrap().into_inner();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        SOURCE.replace(Some(Source {
            url: format!("{base}/wheel"),
            base,
            size: wheel.len() as u64,
            digest: format!("{:x}", Sha256::digest(&wheel)),
        }));
        let (log, requests) = unbounded();
        let (resume, wait) = bounded(1);
        let (hold, paused) = bounded(1);
        let (stop, end) = bounded(1);
        let worker = thread::spawn(move || {
            let mut first = true;
            while end.try_recv().is_err() {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut lines = BufReader::new(&stream).lines();
                let request = lines.next().unwrap().unwrap();
                let path = request.split_whitespace().nth(1).unwrap();
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                log.send(path.to_owned()).unwrap();
                let data = if path == "/wheel" {
                    wheel.as_slice()
                } else {
                    assert!(
                        FILES
                            .iter()
                            .any(|(name, _, _)| Some(*name) == path.strip_prefix('/'))
                    );
                    GRAPH
                };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                )
                .unwrap();
                if first && path.ends_with("/speaker.onnx") {
                    first = false;
                    stream.write_all(&data[..1]).unwrap();
                    hold.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(30)).unwrap();
                    let _ = stream.write_all(&data[1..]);
                } else {
                    stream.write_all(data).unwrap();
                }
            }
        });
        Self {
            requests,
            resume,
            paused,
            stop,
            worker: Some(worker),
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        SOURCE.replace(None);
        let _ = self.stop.try_send(());
        let _ = self.resume.try_send(());
        let result = self.worker.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}
