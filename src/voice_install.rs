//! Offline voice library provisioning. Only the pinned runtime and models need a network.
use crate::{
    dictation::{check_download_cancelled, download_agent, read_download_chunk, valid_model_file},
    meanvc::VOICES,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tempfile::NamedTempFile;

const BASE: &str = "https://huggingface.co/moonbox-dev/MeanVC2-ONNX/resolve/efb0d9bcca3c96511e7a120d2f0f10d73d479610";
const FILES: &[(&str, u64, &str)] = &[
    (
        "NOTICE",
        1524,
        "1c81b9e38ada775eac9f134ec4596843b6c7aa8d0d8b4e18d68dbe3b91b0ca03",
    ),
    (
        "LICENSE.CC-BY-SA-3.0",
        21153,
        "74295d561f60f770a4aa7525b71c0d119ec70422e9f5c601ee3c77e1b7822c91",
    ),
    (
        "LICENSE.MIT-WavLM",
        1104,
        "904dc4d8749877f1dba1cda48200d2462dccbeb7c134d5e4ef6fa75e0198c8fe",
    ),
    (
        "int8/content_160ms.onnx",
        75781949,
        "b0fbc32e871eb5fc8d2d5919ca0e53f7ee2840065e0990316bcc181e27203af4",
    ),
    (
        "int8/dit_120ms.onnx",
        18410812,
        "1d2bb292220ac718efba40cf4fdf8175d330efd6273970774038b46a35682dea",
    ),
    (
        "int8/vocoder.onnx",
        8498430,
        "8f1153cee321abc3e684744390f0f1c41848c9fa0038af34fc9be2ef0f4fc0f2",
    ),
    (
        "int8/speaker.onnx",
        352627179,
        "24764e4095c917db72078cf8490947a0d623a61e078b72dbfb8efbc8d76f2b46",
    ),
];

// Microsoft publishes the native libraries inside its Python wheels. No Python code runs.
#[cfg(windows)]
const WHEEL: (&str, u64, &str) = (
    "https://files.pythonhosted.org/packages/dd/8b/98c5c977e12c24f4150de954e0b37fa9b39ab93036946846413663c72ac2/onnxruntime_directml-1.22.0-cp311-cp311-win_amd64.whl",
    24433471,
    "4c611cb4b8588356eef4c02552e0a50117d558223dcfbdfe1b30b413e9a6feb0",
);
#[cfg(not(windows))]
const WHEEL: (&str, u64, &str) = (
    "https://files.pythonhosted.org/packages/7a/d5/aa83d084d05bc8f6cf8b74b499c77431ffd6b7075c761ec48ec0c161a47f/onnxruntime-1.22.0-cp311-cp311-manylinux_2_27_x86_64.manylinux_2_28_x86_64.whl",
    16393496,
    "b978aa63a9a22095479c38371a9b359d4c15173cbb164eaad5f2cd27d666aa65",
);
#[cfg(windows)]
const LIBS: &[(&str, &str)] = &[
    ("DirectML.dll", "DirectML.dll"),
    (
        "onnxruntime_providers_shared.dll",
        "onnxruntime_providers_shared.dll",
    ),
    ("onnxruntime.dll", "onnxruntime.dll"),
];
#[cfg(not(windows))]
const LIBS: &[(&str, &str)] = &[
    (
        "libonnxruntime_providers_shared.so",
        "libonnxruntime_providers_shared.so",
    ),
    ("libonnxruntime.so.1.22.0", "libonnxruntime.so"),
];

#[derive(Default)]
pub struct Progress {
    pub cancel: AtomicBool,
    done: AtomicU64,
    stage: parking_lot::Mutex<String>,
}
impl Progress {
    fn stage(&self, name: impl Into<String>) {
        *self.stage.lock() = name.into();
    }
    pub fn status(&self) -> (f32, String) {
        let total = WHEEL.1 + FILES.iter().map(|f| f.1).sum::<u64>();
        (
            self.done.load(Ordering::Relaxed) as f32 / total as f32,
            self.stage.lock().clone(),
        )
    }
}
pub struct Job {
    pub progress: Arc<Progress>,
    pub result: crossbeam_channel::Receiver<Result<(), String>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}
pub fn start() -> Result<Job> {
    let progress = Arc::new(Progress::default());
    let p = progress.clone();
    let (tx, result) = crossbeam_channel::bounded(1);
    std::thread::Builder::new()
        .name("voice-installer".into())
        .spawn(move || {
            let outcome = install(&crate::rvc::root(), &p).map_err(|e| format!("{e:#}"));
            let _ = tx.send(outcome);
        })?;
    Ok(Job { progress, result })
}

fn verified_copy(
    mut input: impl Read,
    mut output: impl Write,
    size: u64,
    digest: &str,
    p: &Progress,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut count = 0;
    let mut buf = vec![0; 65536];
    loop {
        let n = read_download_chunk(&mut input, &mut buf, &p.cancel)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        ensure!(count <= size, "Download exceeded expected size");
        output.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        p.done.fetch_add(n as u64, Ordering::Relaxed);
    }
    ensure!(count == size, "Incomplete download");
    ensure!(
        format!("{:x}", hash.finalize()) == digest,
        "Checksum mismatch"
    );
    output.flush()?;
    check_download_cancelled(&p.cancel)
}

fn download(
    agent: &ureq::Agent,
    dir: &Path,
    url: &str,
    size: u64,
    digest: &str,
    p: &Progress,
) -> Result<NamedTempFile> {
    check_download_cancelled(&p.cancel)?;
    let mut tmp = NamedTempFile::new_in(dir)?;
    let body = agent.get(url).call()?.into_body();
    verified_copy(body.into_reader(), &mut tmp, size, digest, p)?;
    Ok(tmp)
}

// Only named entries from the verified wheel or signed-in-app samples are read.
// Preserve existing user files, including custom reference or preview recordings.
fn unpack<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    path: &Path,
) -> Result<()> {
    if path.is_file() {
        return Ok(());
    }
    let mut entry = archive.by_name(name)?;
    let mut tmp = NamedTempFile::new_in(path.parent().unwrap())?;
    std::io::copy(&mut entry, &mut tmp)?;
    tmp.persist_noclobber(path)?;
    Ok(())
}
fn samples(dir: &Path, p: &Progress) -> Result<()> {
    fs::create_dir_all(dir.join("previews"))?;
    let mut pack = zip::ZipArchive::new(Cursor::new(
        include_bytes!("../assets/english-voices.zip").as_slice(),
    ))?;
    unpack(&mut pack, "SOURCES.txt", &dir.join("SOURCES.txt"))?;
    for (id, _) in VOICES {
        check_download_cancelled(&p.cancel)?;
        for name in [format!("previews/{id}.wav"), format!("{id}.wav")] {
            unpack(&mut pack, &name, &dir.join(&name))?;
        }
    }
    Ok(())
}

fn install(root: &Path, p: &Progress) -> Result<()> {
    ensure!(
        cfg!(target_arch = "x86_64"),
        "Automatic voice setup requires x86-64"
    );
    let runtime = root.join("runtime");
    let dir = root.join("MeanVC2");
    fs::create_dir_all(&dir)?;
    fs::create_dir_all(&runtime)?;
    let agent = download_agent(Duration::from_secs(30));
    p.stage("Checking ONNX Runtime");
    if LIBS.iter().all(|(_, name)| runtime.join(name).is_file()) {
        p.done.fetch_add(WHEEL.1, Ordering::Relaxed);
    } else {
        p.stage("Downloading ONNX Runtime");
        let wheel =
            download(&agent, &runtime, WHEEL.0, WHEEL.1, WHEEL.2, p).context("ONNX Runtime")?;
        let mut archive = zip::ZipArchive::new(wheel.reopen()?)?;
        for name in ["LICENSE", "ThirdPartyNotices.txt"] {
            unpack(
                &mut archive,
                &format!("onnxruntime/{name}"),
                &runtime.join(name),
            )?;
        }
        for (name, dest) in LIBS {
            check_download_cancelled(&p.cancel)?;
            unpack(
                &mut archive,
                &format!("onnxruntime/capi/{name}"),
                &runtime.join(dest),
            )?;
        }
    }
    for &(remote, size, digest) in FILES {
        check_download_cancelled(&p.cancel)?;
        let name = remote.trim_start_matches("int8/");
        let path = dir.join(name);
        p.stage(format!("Checking {name}"));
        if valid_model_file(&path, size, digest, &p.cancel)? {
            p.done.fetch_add(size, Ordering::Relaxed);
            continue;
        }
        ensure!(
            !path.exists(),
            "Unexpected file at {}. Move it aside and retry.",
            path.display()
        );
        p.stage(format!("Downloading {name}"));
        let file = download(&agent, &dir, &format!("{BASE}/{remote}"), size, digest, p)
            .with_context(|| format!("Download {name}"))?;
        file.persist_noclobber(path)?;
    }
    for name in ["dit_120ms", "vocoder"] {
        let dest = dir.join(format!("{name}.static.onnx"));
        if !dest.exists() {
            p.stage("Optimizing for real-time speech");
            check_download_cancelled(&p.cancel)?;
            let data = expand(&fs::read(dir.join(format!("{name}.onnx")))?)?;
            let mut tmp = NamedTempFile::new_in(&dir)?;
            tmp.write_all(&data)?;
            check_download_cancelled(&p.cancel)?;
            tmp.persist_noclobber(dest)?;
        }
    }
    p.stage("Installing voices and previews");
    samples(&dir, p)
}

// Rust equivalent of scripts/optimize_meanvc.py for the two pinned int8 graphs.
// Fold constant per-channel weights once instead of on every speech block.
fn expand(bytes: &[u8]) -> Result<Vec<u8>> {
    use prost::Message;
    use std::collections::{HashMap, HashSet};
    use tract_onnx::pb::{ModelProto, TensorProto};
    let mut model = ModelProto::decode(bytes)?;
    let graph = model.graph.as_mut().context("Missing voice graph")?;
    let weights: HashMap<_, _> = graph
        .initializer
        .iter()
        .map(|w| (w.name.as_str(), w))
        .collect();
    let mut expanded = Vec::new();
    let mut keep = Vec::new();
    for node in std::mem::take(&mut graph.node) {
        if node.op_type != "DequantizeLinear"
            || !node.input.iter().all(|s| weights.contains_key(s.as_str()))
        {
            keep.push(node);
            continue;
        }
        let [x, scale, zero] = node.input.as_slice() else {
            anyhow::bail!("Invalid weight inputs")
        };
        let (x, scale, zero) = (
            weights[x.as_str()],
            weights[scale.as_str()],
            weights[zero.as_str()],
        );
        let axis = node
            .attribute
            .iter()
            .find(|a| a.name == "axis")
            .map_or(1, |a| a.i as usize);
        ensure!(
            axis < x.dims.len() && x.data_type == 3 && scale.data_type == 1 && zero.data_type == 3,
            "Unexpected voice weight type"
        );
        let channels = x.dims[axis] as usize;
        let stride = x.dims[axis + 1..].iter().product::<i64>() as usize;
        ensure!(
            channels > 0
                && stride > 0
                && scale.raw_data.len() == channels * 4
                && zero.raw_data.len() == channels,
            "Invalid scale dimensions"
        );
        let scales: Vec<_> = scale
            .raw_data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|v| f32::from_le_bytes(*v))
            .collect();
        let mut raw_data = Vec::with_capacity(x.raw_data.len() * 4);
        for (i, &v) in x.raw_data.iter().enumerate() {
            let c = (i / stride) % channels;
            let value = (v as i8 as f32 - zero.raw_data[c] as i8 as f32) * scales[c];
            raw_data.extend_from_slice(&value.to_le_bytes());
        }
        expanded.push(TensorProto {
            name: node.output[0].clone(),
            dims: x.dims.clone(),
            data_type: 1,
            raw_data,
            ..Default::default()
        });
    }
    let used: HashSet<_> = keep.iter().flat_map(|n| &n.input).collect();
    graph.initializer.retain(|w| used.contains(&w.name));
    graph.initializer.extend(expanded);
    graph.node = keep;
    Ok(model.encode_to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verifies_size_hash_and_cancellation() {
        let p = Progress::default();
        let digest = format!("{:x}", Sha256::digest(b"abc"));
        let check = |s: &[u8]| verified_copy(s, Vec::new(), 3, &digest, &p);
        check(b"abc").unwrap();
        for bad in [b"ab".as_slice(), b"abcd", b"def"] {
            assert!(check(bad).is_err());
        }
        p.cancel.store(true, Ordering::Relaxed);
        assert!(check(b"abc").is_err());
    }
    #[test]
    fn bundled_samples_decode_and_preserve_custom_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        samples(dir, &Progress::default()).unwrap();
        for (id, _) in VOICES {
            for path in [
                dir.join(format!("{id}.wav")),
                dir.join(format!("previews/{id}.wav")),
            ] {
                let data = crate::decode::load_clip(&path).unwrap();
                assert!(data.len() > 48000 && data.iter().any(|v| v.abs() > 0.01));
            }
        }
        let path = dir.join("am_echo.wav");
        fs::write(&path, b"custom").unwrap();
        samples(dir, &Progress::default()).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"custom");
    }
    #[test]
    #[ignore = "downloads the real pack to a separate OPENMIC_TEST_VOICE_ROOT"]
    fn online_voice_install() {
        let dir = std::path::PathBuf::from(std::env::var_os("OPENMIC_TEST_VOICE_ROOT").unwrap());
        assert_eq!(dir, crate::rvc::root());
        let p = Progress::default();
        install(&dir, &p).unwrap();
        assert_eq!(p.status().0, 1.);
        assert_eq!(crate::rvc::models().len(), VOICES.len());
        let mut voice = crate::meanvc::Natural::load(&dir.join("MeanVC2/am_michael.wav")).unwrap();
        let audio = crate::decode::load_clip(&dir.join("MeanVC2/af_heart.wav")).unwrap();
        let mut peak = 0f32;
        for frame in audio
            .as_chunks::<{ crate::meanvc::BLOCK * crate::dsp::FRAME }>()
            .0
            .iter()
            .take(12)
        {
            for v in voice.process(frame).unwrap() {
                peak = peak.max(v.abs());
            }
        }
        assert!(peak > 0.01);
    }
}
