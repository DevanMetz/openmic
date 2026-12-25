# OpenMic

OpenMic cleans your microphone, applies voice effects and mixes soundboard clips into a virtual mic for Discord, OBS and other apps. Audio processing runs locally on Windows and Linux.

**[Download v0.25.0](https://github.com/DevanMetz/openmic/releases/tag/v0.25.0)** · [User guide](docs/guide.md) · [Build from source](CONTRIBUTING.md) · [MIT license](LICENSE)

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/v0.20.0/voice-light.png">
  <img src="docs/screenshots/v0.20.0/voice-dark.png" alt="OpenMic v0.20.0 Voice page with live levels, noise removal, voice effects and the optional AI Voice controls">
</picture>

<details>
<summary>More screenshots</summary>

| Soundboard | Record |
| --- | --- |
| ![Sound pads and headphone volume](docs/screenshots/v0.20.0/soundboard.png) | ![Recorded waveform and WAV controls](docs/screenshots/v0.20.0/record.png) |
| **Dictation** | **Settings** |
| ![Local transcript and shortcut](docs/screenshots/v0.20.0/dictation.png) | ![Hotkeys and startup options](docs/screenshots/v0.20.0/settings.png) |

</details>

## Quick start

1. On **Windows**, install [VB-CABLE](https://vb-audio.com/Cable/) and run the [x64 executable](https://github.com/DevanMetz/openmic/releases/download/v0.25.0/openmic-v0.25.0-windows-x64.exe). On **Linux**, extract the [x86-64 archive](https://github.com/DevanMetz/openmic/releases/download/v0.25.0/openmic-v0.25.0-linux-x86_64.tar.gz) and run `./openmic` with [PulseAudio or PipeWire and pactl](docs/guide.md#linux).
2. In **Voice**, select your microphone and click **Start**.
3. In your chat app, select **CABLE Output** on Windows or **OpenMic Microphone** on Linux.

## New in v0.25.0

- **Keep my voice even** raises quiet speech and lowers loud speech. Turn it on in **Voice**.
- **Match clip volumes** evens out quiet and loud soundboard clips.
- **Push to talk** and **Push to mute** hotkeys are in **Settings**.
- **Pages** split the soundboard into groups such as games, music and memes.
- Loud moments are turned down briefly instead of distorting.

Choose **Voice → AI Voice → [Download AI Voices](docs/guide.md#local-voice-files)** to install 16 English voices and previews. Setup downloads up to 480 MB. Voice conversion runs locally.
