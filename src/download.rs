//! Shared cancellable transport. Callers decide how to publish verified files.
use anyhow::{Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};
use tempfile::NamedTempFile;
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, DefaultConnector, NextTimeout, Transport,
};

/// ureq's body timeout covers the whole download. Cap each I/O instead so
/// large models can keep downloading, but a stalled read cannot block Cancel
/// indefinitely. This uses ureq's public, unversioned transport extension API.
#[derive(Debug)]
struct DownloadConnector(Duration);

impl Connector for DownloadConnector {
    type Out = DownloadTransport;

    fn connect(
        &self,
        details: &ConnectionDetails,
        chained: Option<()>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        Ok(DefaultConnector::default()
            .connect(details, chained)?
            .map(|inner| DownloadTransport {
                inner,
                idle_timeout: self.0,
            }))
    }
}

#[derive(Debug)]
struct DownloadTransport {
    inner: Box<dyn Transport>,
    idle_timeout: Duration,
}

impl DownloadTransport {
    fn timeout(&self, mut timeout: NextTimeout) -> NextTimeout {
        let idle = ureq::unversioned::transport::time::Duration::Exact(self.idle_timeout);
        if timeout.after > idle {
            timeout.after = idle;
        }
        timeout
    }
}

impl Transport for DownloadTransport {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.inner.buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.inner.transmit_output(amount, self.timeout(timeout))
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        self.inner.await_input(self.timeout(timeout))
    }

    fn is_open(&mut self) -> bool {
        self.inner.is_open()
    }

    fn is_tls(&self) -> bool {
        self.inner.is_tls()
    }
}

pub(crate) fn download_agent(idle_timeout: Duration) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .build(),
        )
        .timeout_resolve(Some(idle_timeout))
        .timeout_connect(Some(idle_timeout))
        .timeout_send_request(Some(idle_timeout))
        .timeout_recv_response(Some(idle_timeout))
        // A pooled connection the server has just closed fails the next
        // request ("peer disconnected"). Downloads are few and large, so a
        // fresh connection per request costs nothing.
        .max_idle_connections(0)
        .max_idle_connections_per_host(0)
        .build();
    ureq::Agent::with_parts(
        config,
        DownloadConnector(idle_timeout),
        ureq::unversioned::resolver::DefaultResolver::default(),
    )
}

pub(crate) fn check_download_cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        bail!("download cancelled");
    }
    Ok(())
}

pub(crate) fn read_download_chunk(
    reader: &mut impl Read,
    buf: &mut [u8],
    cancel: &AtomicBool,
) -> Result<usize> {
    check_download_cancelled(cancel)?;
    let read = reader.read(buf);
    // Prefer the requested cancellation over the I/O timeout that woke us.
    check_download_cancelled(cancel)?;
    Ok(read?)
}

pub(crate) fn valid_model_file(
    path: &Path,
    size: u64,
    digest: &str,
    cancel: &AtomicBool,
) -> Result<bool> {
    if !fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == size) {
        return Ok(false);
    }
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut chunk = vec![0u8; 1 << 16];
    loop {
        check_download_cancelled(cancel)?;
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        hash.update(&chunk[..n]);
    }
    Ok(format!("{:x}", hash.finalize()) == digest)
}

pub(crate) fn verified_copy(
    mut input: impl Read,
    mut output: impl Write,
    size: u64,
    digest: &str,
    done: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut count = 0;
    let mut buf = vec![0; 65536];
    loop {
        let n = read_download_chunk(&mut input, &mut buf, cancel)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        ensure!(count <= size, "Download exceeded expected size");
        output.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        done.fetch_add(n as u64, Ordering::Relaxed);
    }
    ensure!(count == size, "Incomplete download");
    ensure!(
        format!("{:x}", hash.finalize()) == digest,
        "Download checksum mismatch"
    );
    output.flush()?;
    check_download_cancelled(cancel)
}

pub(crate) fn verified_download(
    agent: &ureq::Agent,
    dir: &Path,
    url: &str,
    size: u64,
    digest: &str,
    done: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<NamedTempFile> {
    check_download_cancelled(cancel)?;
    let response = agent.get(url).call();
    check_download_cancelled(cancel)?;
    let body = response?.into_body();
    ensure!(
        body.content_length().is_none_or(|n| n == size),
        "Unexpected download size"
    );
    let mut tmp = NamedTempFile::new_in(dir)?;
    verified_copy(body.into_reader(), &mut tmp, size, digest, done, cancel)?;
    Ok(tmp)
}
