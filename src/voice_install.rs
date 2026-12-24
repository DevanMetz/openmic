//! Offline voice library provisioning. Only the pinned runtime and models need a network.
use crate::{
    download::{check_download_cancelled, download_agent, valid_model_file, verified_download},
    meanvc::VOICES,
};
use anyhow::{Context, Result, ensure};
#[cfg(test)]
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read},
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
type Artifact<'a> = (&'a str, u64, &'a str);
type Library<'a> = (&'a str, &'a str, u64, &'a str);

struct Pack<'a> {
    base: &'a str,
    wheel: Artifact<'a>,
    files: &'a [Artifact<'a>],
    libs: &'a [Library<'a>],
    graphs: &'a [Artifact<'a>],
}

// Uncompressed entries from the SHA-256 pinned wheels above.
#[cfg(windows)]
const LIBS: &[Library<'_>] = &[
    (
        "DirectML.dll",
        "DirectML.dll",
        18527792,
        "6d0ea386fec867351dbd2a5d507c011f5974dbd9243161365e9685a9e1052bfe",
    ),
    (
        "onnxruntime_providers_shared.dll",
        "onnxruntime_providers_shared.dll",
        21576,
        "fc635cf6412e004d7bd3e3982480f34ce5be802cf0a60426852e29fd0338aafd",
    ),
    (
        "onnxruntime.dll",
        "onnxruntime.dll",
        20295728,
        "7381e5fd8eff15db96fbda70fbdbe639480f5c7dec6eab2a71f489a8548b65f8",
    ),
];
#[cfg(not(windows))]
const LIBS: &[Library<'_>] = &[
    (
        "libonnxruntime_providers_shared.so",
        "libonnxruntime_providers_shared.so",
        14632,
        "e4706ea02be3999167f000bb1ff7391c86e95d2d96f78eb33225c14b172a8451",
    ),
    (
        "libonnxruntime.so.1.22.0",
        "libonnxruntime.so",
        21050608,
        "7520bc1b4f649ee8fa956442a66ded303e8fd3b465b0159b7e893bdc87df4e38",
    ),
];
const PACK: Pack<'_> = Pack {
    base: BASE,
    wheel: WHEEL,
    files: FILES,
    libs: LIBS,
    graphs: &[
        (
            "dit_120ms",
            71256011,
            "7cf06462fefed034c096d7ed146faaac321e4e157bec8f5da42296402ddc7c5e",
        ),
        (
            "vocoder",
            33201085,
            "00adbe4e155acdff55b1cf7aa1c5731f059cda9db51d8d9a9ff79586d23df27f",
        ),
    ],
};

#[cfg(test)]
pub(crate) mod fixture;

#[derive(Default)]
pub struct Progress {
    pub cancel: AtomicBool,
    done: AtomicU64,
    total: AtomicU64,
    stage: parking_lot::Mutex<String>,
}
impl Progress {
    fn stage(&self, name: impl Into<String>) {
        *self.stage.lock() = name.into();
    }
    pub fn status(&self) -> (f32, String) {
        let total = self.total.load(Ordering::Relaxed).max(1);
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
    #[cfg(test)]
    let fixture = fixture::current();
    std::thread::Builder::new()
        .name("voice-installer".into())
        .spawn(move || {
            let root = crate::rvc::root();
            #[cfg(test)]
            let test_pack = fixture.as_ref().map(fixture::Source::pack);
            #[cfg(test)]
            let pack = test_pack.as_ref().unwrap_or(&PACK);
            #[cfg(not(test))]
            let pack = &PACK;
            let outcome = install(&root, &p, pack).map_err(|e| format!("{e:#}"));
            let _ = tx.send(outcome);
        })?;
    Ok(Job { progress, result })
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
pub(crate) fn samples(dir: &Path, p: &Progress) -> Result<()> {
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

#[derive(PartialEq, Eq)]
enum Health {
    Missing,
    Verified,
    Damaged,
}

fn inspect(path: &Path, size: u64, digest: &str, p: &Progress) -> Result<Health> {
    check_download_cancelled(&p.cancel)?;
    if !path.try_exists()? {
        return Ok(Health::Missing);
    }
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Move {} aside before installing",
        path.display()
    );
    Ok(if valid_model_file(path, size, digest, &p.cancel)? {
        Health::Verified
    } else {
        Health::Damaged
    })
}

// Only managed binaries and graphs enter this path. Keep a recoverable copy
// of mismatched manual installations. Samples always use unpack's no-clobber policy.
fn publish(tmp: NamedTempFile, dest: &Path, health: Health, p: &Progress) -> Result<()> {
    check_download_cancelled(&p.cancel)?;
    if health == Health::Damaged {
        let mut backup = tempfile::Builder::new()
            .prefix(&format!(
                "{}.backup-",
                dest.file_name().unwrap().to_string_lossy()
            ))
            .tempfile_in(dest.parent().unwrap())?;
        std::io::copy(&mut fs::File::open(dest)?, &mut backup)?;
        check_download_cancelled(&p.cancel)?;
        backup.keep()?;
        tmp.persist(dest)
            .with_context(|| format!("Close apps using {} and retry", dest.display()))?;
    } else {
        tmp.persist_noclobber(dest)?;
    }
    Ok(())
}

fn install(root: &Path, p: &Progress, pack: &Pack<'_>) -> Result<()> {
    ensure!(
        cfg!(target_arch = "x86_64"),
        "Automatic voice setup requires x86-64"
    );
    let runtime = root.join("runtime");
    let dir = root.join("MeanVC2");
    fs::create_dir_all(&dir)?;
    fs::create_dir_all(&runtime)?;
    let agent = download_agent(Duration::from_secs(30));
    let (url, wheel_size, wheel_digest) = pack.wheel;
    p.total.store(
        wheel_size + pack.files.iter().map(|f| f.1).sum::<u64>(),
        Ordering::Relaxed,
    );
    p.stage("Checking ONNX Runtime");
    let mut repairs = Vec::new();
    for &(entry, name, size, digest) in pack.libs {
        let path = runtime.join(name);
        let health = inspect(&path, size, digest, p)?;
        if health != Health::Verified {
            repairs.push((entry, path, size, digest, health));
        }
    }
    let notices = ["LICENSE", "ThirdPartyNotices.txt"];
    if repairs.is_empty() && notices.iter().all(|name| runtime.join(name).is_file()) {
        p.done.fetch_add(wheel_size, Ordering::Relaxed);
    } else {
        p.stage("Downloading ONNX Runtime");
        let wheel = verified_download(
            &agent,
            &runtime,
            url,
            wheel_size,
            wheel_digest,
            &p.done,
            &p.cancel,
        )
        .context("ONNX Runtime")?;
        let mut archive = zip::ZipArchive::new(wheel.reopen()?)?;
        for name in notices {
            unpack(
                &mut archive,
                &format!("onnxruntime/{name}"),
                &runtime.join(name),
            )?;
        }
        for (entry, path, size, digest, health) in repairs {
            let mut tmp = NamedTempFile::new_in(&runtime)?;
            let input = archive.by_name(&format!("onnxruntime/capi/{entry}"))?;
            crate::download::verified_copy(
                input,
                &mut tmp,
                size,
                digest,
                &AtomicU64::default(),
                &p.cancel,
            )?;
            publish(tmp, &path, health, p)?;
        }
    }
    for &(remote, size, digest) in pack.files {
        let name = remote.trim_start_matches("int8/");
        let path = dir.join(name);
        p.stage(format!("Checking {name}"));
        let health = inspect(&path, size, digest, p)?;
        if health == Health::Verified {
            p.done.fetch_add(size, Ordering::Relaxed);
            continue;
        }
        p.stage(format!("Downloading {name}"));
        let file = verified_download(
            &agent,
            &dir,
            &format!("{}/{remote}", pack.base),
            size,
            digest,
            &p.done,
            &p.cancel,
        )
        .with_context(|| format!("Download {name}"))?;
        publish(file, &path, health, p)?;
    }
    for &(name, size, digest) in pack.graphs {
        let dest = dir.join(format!("{name}.static.onnx"));
        let health = inspect(&dest, size, digest, p)?;
        if health != Health::Verified {
            p.stage("Optimizing for real-time speech");
            let data = expand(&fs::read(dir.join(format!("{name}.onnx")))?)?;
            let mut tmp = NamedTempFile::new_in(&dir)?;
            crate::download::verified_copy(
                data.as_slice(),
                &mut tmp,
                size,
                digest,
                &AtomicU64::default(),
                &p.cancel,
            )
            .with_context(|| format!("Check optimized {name}"))?;
            publish(tmp, &dest, health, p)?;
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
        let check = |s: &[u8]| {
            crate::download::verified_copy(s, Vec::new(), 3, &digest, &p.done, &p.cancel)
        };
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
        install(&dir, &p, &PACK).unwrap();
        assert_eq!(p.status().0, 1.);
        assert_eq!(crate::rvc::models().len(), VOICES.len());
        let mut voice = crate::meanvc::Natural::load(&dir.join("MeanVC2/am_michael.wav")).unwrap();
        let audio = crate::decode::load_clip(&dir.join("MeanVC2/af_heart.wav")).unwrap();
        let mut peak = 0f32;
        let mut converted = Vec::new();
        let mut times = Vec::new();
        for frame in audio
            .as_chunks::<{ crate::meanvc::BLOCK * crate::dsp::FRAME }>()
            .0
            .iter()
            .take(12)
        {
            let start = std::time::Instant::now();
            let output = voice.process(frame).unwrap();
            times.push(start.elapsed().as_secs_f64() * 1000.);
            for v in output {
                assert!(v.is_finite());
                converted.push(v);
                peak = peak.max(v.abs());
            }
        }
        assert!(peak > 0.01);
        if let Some(out) = std::env::var_os("OPENMIC_EVIDENCE_DIR") {
            let out = Path::new(&out);
            crate::record::export_pad(
                &out.join("converted.wav"),
                &dir.join("MeanVC2/af_heart.wav"),
                &crate::dsp::Clip::new(0, Arc::new(converted), 1.),
            )
            .unwrap();
            crate::evidence(
                "timing.json",
                serde_json::json!({"block_ms": crate::meanvc::BLOCK*10,
                "compute_ms":times, "peak":peak, "voices": VOICES.len(), "bytes":p.done.load(Ordering::Relaxed)}),
            );
        }
    }
}
