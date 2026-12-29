# Contributing to OpenMic

OpenMic is a Rust desktop app for Windows and Linux with real-time audio processing. Focused pull requests for audio behavior, device handling, UI, tests, and documentation are welcome.

## Build and check

Follow the [Windows requirements](docs/guide.md#windows-requirements) or the [Linux](docs/guide.md#linux) build instructions. The first build fetches a pinned DeepFilterNet dependency.

```sh
python -m pip install cryptography
python scripts/verify.py all
cargo run --locked --release
```

Use Python 3 (`python3` on Linux). Each verifier run prints a new `target/evidence/<feature>/<run>/` folder with a JSON report, command logs and checked artifacts. The same `all` command runs in both manual CI jobs and includes formatting, Clippy, Python checks, the default Rust suite and both headless flows.

| Command | Entry point and evidence |
| --- | --- |
| `python scripts/verify.py voice-install` | Voice → AI Voice. A loopback fixture pauses a download for cancellation, retry, selection and repair. Includes PNGs, AccessKit states, request history and queue isolation checks. |
| `python scripts/verify.py voice-install --online` | Also downloads the pinned pack into a fresh temporary directory (up to 480 MB on x64), converts bundled synthetic speech and saves a WAV and block timings. |
| `python scripts/verify.py soundboard` | Soundboard → playback controls and pads. Checks tab order, keyboard focus, undo, page assignment during imports and saves, and light/dark screenshots. |

Voice isolation follows this state diagram. The isolated stream tests exercise delayed output with full queues. Timings measure conversion computation only.

```mermaid
stateDiagram-v2
    [*] --> Loading : Enable
    Loading --> Converting : Ready
    Loading --> Failed : Load error
    Converting --> PassThrough : Pass through
    PassThrough --> Converting : Resume
    Converting --> Muted : Mute
    PassThrough --> Muted : Mute
    Muted --> Converting : Unmute in conversion mode
    Muted --> PassThrough : Unmute in pass-through mode
    Failed --> Loading : Reload
```

Run the app to verify UI or device-routing changes. For audio changes, explain the microphone, output device, noise model, and behavior you tested. Add a focused test when changing signal processing or settings. Include a screenshot for visible UI changes.

To see UI changes without launching the app, `cargo test --release --locked -- --ignored snapshot` renders the Voice page and the other pages to PNGs in `target/snapshots/` using a test-only software renderer.

To refresh the README screenshots on Windows, run `cargo test --release --locked gui::snapshot::snapshot_console -- --ignored --exact`. Review the images in `target/snapshots/` before copying them. Use a new `docs/screenshots/vX.Y.Z/` directory for each release and update the README image links. Copy `readme-voice-dark.png` and `readme-voice-light.png` without the `readme-` prefix. Copy the Soundboard, Record, Dictation and Settings images without the `console-` prefix.

Builds without `--release` show **dev build** in the title. They process audio at full speed but never update themselves.

CI is manual. Use **Actions → CI → Run workflow** and select the branch to check. The extra Windows release-cache build is optional and off by default.

For a release, prepare `docs/releases/vX.Y.Z.md`, push the release commit to main and run `gh workflow run ci.yml --ref main`. Tag the matching version only after Windows `check` and Linux `linux` have passed on that exact commit. The release workflow checks those jobs, builds both packages and signs them with `OPENMIC_SIGNING_KEY`. The verifier reads the public key from `src/update.rs`. It checks both packages, checksums and signatures before upload and again after downloading the staged draft. A failed staging run can resume the draft. The workflow refuses to replace an already published release.

Keep pull requests focused and explain the user-facing effect and checks run. Do not commit private audio recordings, device-specific settings, credentials, or generated build output. Code is under the [MIT license](LICENSE); vendored RNNoise retains its own license.
