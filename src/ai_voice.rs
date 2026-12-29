//! VCClient 2.1.4 client mode. Only the worker touches HTTP or allocates PCM buffers.
use crate::dsp::{FRAME, SR};
use anyhow::{Context, Result, ensure};
use crossbeam_channel::{Receiver, Sender, bounded};
use parking_lot::Mutex;
use serde_json::Value;
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Frame = [f32; FRAME];
pub struct Voice {
    input: Sender<(Instant, Frame)>,
    output: Receiver<Frame>,
    status: Arc<Mutex<String>>,
    pub port: u16,
    _lifetime: Arc<()>,
}

impl Voice {
    pub fn start(port: u16, muted: bool) -> Arc<Self> {
        let lifetime = Arc::new(());
        let active = Arc::downgrade(&lifetime);
        let (input, rx) = bounded(25);
        let (tx, output) = bounded(60);
        let status = Arc::new(Mutex::new(
            if muted {
                "Muted"
            } else {
                "Connecting to VCClient…"
            }
            .into(),
        ));
        if !muted {
            let state = status.clone();
            if let Err(e) = std::thread::Builder::new()
                .name("local-voice".into())
                .spawn(move || {
                    if let Err(e) = run(port, rx, tx, &state, active) {
                        *state.lock() = format!("Mic silenced · {e:#}");
                    }
                })
            {
                *status.lock() = format!("Mic silenced · {e}");
            }
        }
        Arc::new(Self {
            _lifetime: lifetime,
            input,
            output,
            status,
            port,
        })
    }
    pub fn status(&self) -> String {
        self.status.lock().clone()
    }

    pub fn process(&self, audio: &mut Frame, muted: bool) {
        if muted {
            audio.fill(0.);
            return;
        }
        let _ = self.input.try_send((Instant::now(), *audio));
        *audio = self.output.try_recv().unwrap_or([0.; FRAME]);
    }
}

pub enum Selection {
    Local(crate::rvc::Model, bool, i32, bool),
    Server(u16),
}
pub enum Route {
    Native(crate::rvc::Stream),
    Server(Arc<Voice>),
}
impl Route {
    pub fn start(source: Selection, muted: bool) -> Arc<Self> {
        Arc::new(match source {
            Selection::Local(model, gpu, shift, pass) => {
                Self::Native(crate::rvc::Stream::start(model, gpu, shift, pass))
            }
            Selection::Server(port) => Self::Server(Voice::start(port, muted)),
        })
    }
    pub fn status(&self) -> String {
        match self {
            Self::Native(s) => s.status(),
            Self::Server(s) => s.status(),
        }
    }
    pub fn process(&self, audio: &mut Frame, muted: bool) {
        match self {
            Self::Native(s) => s.process(audio, muted),
            Self::Server(s) => s.process(audio, muted),
        }
    }
}

struct Client {
    base: String,
    agent: ureq::Agent,
}

impl Client {
    fn new(port: u16) -> Self {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(2)))
            .build()
            .new_agent();
        Self {
            base: format!("http://127.0.0.1:{port}/api"),
            agent,
        }
    }
    fn get(&self, path: &str) -> Result<Value> {
        let mut response = self
            .agent
            .get(format!("{}/{path}", self.base))
            .call()
            .with_context(|| format!("VCClient did not answer at {}/{path}. Start its HTTP server, check the port and click Reconnect", self.base))?;
        Ok(serde_json::from_slice(&response.body_mut().read_to_vec()?)?)
    }
    fn settings(&self) -> Result<(String, usize)> {
        let config = self.get("configuration-manager/configuration")?;
        ensure!(
            config["voice_changer_input_mode"] == "client" && config["pass_through"] == false,
            "Choose Client mode and disable pass-through in VCClient"
        );
        ensure!(
            config["input_sample_rate"] == SR && config["output_sample_rate"] == SR,
            "Use 48 kHz input and output in VCClient"
        );
        let slots = self.get("slot-manager/slots")?;
        let slot = slots
            .as_array()
            .context("Invalid VCClient slots")?
            .iter()
            .find(|s| s["slot_index"] == config["current_slot_index"])
            .context("Choose a model in VCClient")?;
        let kind = match slot["voice_changer_type"].as_str() {
            Some("Beatrice_v2") => "Beatrice V2",
            Some("RVC") => "RVC",
            _ => anyhow::bail!("Select Beatrice V2 or RVC in VCClient"),
        };
        let chunk = (slot["chunk_sec"]
            .as_f64()
            .context("Set the VCClient chunk length")?
            * SR as f64)
            .round() as usize;
        ensure!(
            (FRAME..=SR as usize / 2).contains(&chunk),
            "Choose a 10–500 ms chunk"
        );
        Ok((
            format!(
                "{kind} · {}",
                slot["name"].as_str().unwrap_or("Local voice")
            ),
            chunk,
        ))
    }
    fn convert(&self, pcm: &[f32]) -> Result<Vec<f32>> {
        let mut body=b"--OpenMicPCM\r\nContent-Disposition: form-data; name=\"waveform\"; filename=\"waveform.bin\"\r\nContent-Type: application/octet-stream\r\n\r\n".to_vec();
        for x in pcm {
            body.extend(x.to_le_bytes());
        }
        body.extend(b"\r\n--OpenMicPCM--\r\n");
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let bytes = self
            .agent
            .post(format!("{}/voice-changer/convert_chunk_bulk", self.base))
            .header("Content-Type", "multipart/form-data; boundary=OpenMicPCM")
            .header("x-timestamp", stamp.to_string())
            .send(body.as_slice())?
            .body_mut()
            .with_config()
            .limit(4 * SR as u64)
            .read_to_vec()?;
        ensure!(bytes.len().is_multiple_of(4), "Invalid audio from VCClient");
        let mut out = Vec::with_capacity(bytes.len() / 4);
        for &b in bytes.as_chunks::<4>().0 {
            let x = f32::from_le_bytes(b);
            ensure!(x.is_finite(), "Invalid sample from VCClient");
            out.push(x.clamp(-1., 1.));
        }
        Ok(out)
    }
}

fn run(
    port: u16,
    rx: Receiver<(Instant, Frame)>,
    tx: Sender<Frame>,
    status: &Mutex<String>,
    active: std::sync::Weak<()>,
) -> Result<()> {
    let client = Client::new(port);
    let (name, n) = client.settings()?;
    let mut input = Vec::with_capacity(n + FRAME);
    let mut output = Vec::with_capacity(n + FRAME);
    let mut last_check = Instant::now();
    let mut first = None;
    let mut empty = 0;
    while let Ok((stamp, frame)) = rx.recv() {
        if stamp.elapsed() > Duration::from_millis(200) {
            input.clear();
            first = None;
            continue;
        }
        first.get_or_insert(stamp);
        input.extend(frame);
        if input.len() < n {
            continue;
        }
        if last_check.elapsed() > Duration::from_secs(2) {
            ensure!(
                client.settings()? == (name.clone(), n),
                "VCClient settings changed · reconnect"
            );
            last_check = Instant::now();
        }
        if active.strong_count() == 0 {
            return Ok(());
        }
        let audio = client.convert(&input[..n])?;
        input.drain(..n);
        let elapsed = first.take().unwrap().elapsed() + Duration::from_millis(10);
        if elapsed > Duration::from_millis(800) {
            anyhow::bail!("Conversion too slow · check VCClient");
        }
        if audio.len() <= 1 {
            empty += 1;
            ensure!(empty < 20, "No converted audio · check VCClient");
            continue;
        }
        empty = 0;
        output.extend(audio);
        let frames = output.len() / FRAME;
        for &f in output.as_chunks::<FRAME>().0 {
            if tx.send(f).is_err() {
                return Ok(());
            }
        }
        output.drain(..frames * FRAME);
        *status.lock() = format!("{name} · {} ms capture + conversion", elapsed.as_millis());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[test]
    fn local_conversion_for_both_slot_types() {
        for kind in ["Beatrice_v2", "RVC"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let (respond, submitted) = bounded(1);
            let server = std::thread::spawn(move || {
                for path in [
                    "configuration-manager/configuration",
                    "slot-manager/slots",
                    "voice-changer/convert_chunk_bulk",
                ] {
                    let (mut socket, _) = listener.accept().unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut reader = BufReader::new(&socket);
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    assert!(line.contains(&format!("/api/{path} ")));
                    let mut len = 0;
                    loop {
                        line.clear();
                        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                            len = n.trim().parse::<usize>().unwrap();
                        }
                    }
                    let body = if path.starts_with("configuration") {
                        serde_json::json!({"voice_changer_input_mode":"client","pass_through":false,
                            "current_slot_index":3,"input_sample_rate":48000,"output_sample_rate":48000}).to_string().into_bytes()
                    } else if path.starts_with("slot") {
                        serde_json::json!([{"slot_index":3,"name":"Test","voice_changer_type":kind,"chunk_sec":0.02}]).to_string().into_bytes()
                    } else {
                        let mut data = vec![0; len];
                        reader.read_exact(&mut data).unwrap();
                        let i = data.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                        assert_eq!(
                            &data[i..i + FRAME * 8],
                            0.25f32.to_le_bytes().repeat(FRAME * 2)
                        );
                        // Both input callbacks must observe an empty output queue.
                        submitted.recv_timeout(Duration::from_secs(2)).unwrap();
                        (-0.75f32).to_le_bytes().repeat(FRAME * 2)
                    };
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .unwrap();
                    socket.write_all(&body).unwrap();
                }
            });
            let voice = Voice::start(port, false);
            for _ in 0..2 {
                let mut frame = [0.25; FRAME];
                voice.process(&mut frame, false);
                assert_eq!(frame, [0.; FRAME]);
            }
            respond.send(()).unwrap();
            // The worker sends two separate frames. Receiving the first doesn't
            // guarantee the second is ready for the nonblocking audio callback.
            let deadline = Instant::now() + Duration::from_secs(3);
            while voice.output.len() < 2 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(voice.output.len(), 2, "{kind}: {}", voice.status());
            let audio = voice.output.try_recv().unwrap();
            assert_eq!(audio, [-0.75; FRAME], "{}", voice.status());
            let mut frame = [0.25; FRAME];
            voice.process(&mut frame, false);
            assert_eq!(frame, [-0.75; FRAME]);
            voice.process(&mut frame, true);
            assert_eq!(frame, [0.; FRAME]);
            server.join().unwrap();
        }
    }
}
