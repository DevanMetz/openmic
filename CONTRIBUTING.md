# Contributing to OpenMic

OpenMic is a Rust desktop app for Windows and Linux with real-time audio processing. Focused pull requests for audio behavior, device handling, UI, tests, and documentation are welcome.

## Build and check

Follow the [Windows requirements](docs/guide.md#windows-requirements) or the [Linux](docs/guide.md#linux) build instructions. The first build fetches a pinned DeepFilterNet dependency.

```sh
cargo test
cargo run --release
```

Run the app to verify UI or device-routing changes. For audio changes, explain the microphone, output device, noise model, and behavior you tested. Add a focused test when changing signal processing or settings. Include a screenshot for visible UI changes.

To see UI changes without launching the app, `cargo test --release -- --ignored snapshot` renders the Voice page and the other pages to PNGs in `target/snapshots/` (a test-only software renderer; needs Python with Pillow).

To refresh the README screenshots on Windows, run `cargo test --release --locked gui::snapshot::snapshot_console -- --ignored --exact`. Review the images in `target/snapshots/` before copying them. Use a new `docs/screenshots/vX.Y.Z/` directory for each release and update the README image links. Copy `readme-voice-dark.png` and `readme-voice-light.png` without the `readme-` prefix. Copy the Soundboard, Record, Dictation and Settings images without the `console-` prefix.

Builds without `--release` show **dev build** in the title. They process audio at full speed but never update themselves.

Run `cargo fmt --all -- --check` and `python3 -B scripts/test_verify_release.py` alongside the Rust checks. The Python tests require `cryptography` and use temporary keys.

CI is manual. Use **Actions → CI → Run workflow** and select the branch to check. The extra Windows release-cache build is optional and off by default.

For a release, prepare `docs/releases/vX.Y.Z.md`, push the release commit to main and run `gh workflow run ci.yml --ref main`. Tag the matching version only after Windows `check` and Linux `linux` have passed on that exact commit. The release workflow checks those jobs, builds both packages and signs them with `OPENMIC_SIGNING_KEY`. The verifier reads the public key from `src/update.rs`. It checks both packages, checksums and signatures before upload and again after downloading the staged draft. A failed staging run can resume the draft. The workflow refuses to replace an already published release.

Keep pull requests focused and explain the user-facing effect and checks run. Do not commit private audio recordings, device-specific settings, credentials, or generated build output. Code is under the [MIT license](LICENSE); vendored RNNoise retains its own license.
