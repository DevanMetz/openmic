# OpenMic user guide

[Overview](../README.md) · [Download](#download) · [Windows setup](#discord-setup) · [Linux](#linux) · [Build on Windows](#windows-requirements)

[Voice effects](#voice-effects-and-filters) · [Mic controls](#adjusting) · [AI Voice](#ai-voice-experimental) · [Soundboard](#soundboard) · [Record](#record) · [Dictation](#speech-to-text) · [Hotkeys](#hotkeys-and-the-notification-area) · [Updates](#updates) · [Logs](#logs)

## Download

Prebuilt Windows x64 executables are attached to each [GitHub release](https://github.com/DevanMetz/openmic/releases). OpenMic itself needs no installer. It requires the [Microsoft Visual C++ v14 Redistributable (x64)](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist); install it if Windows reports a missing `VCRUNTIME140.dll`. To build OpenMic yourself, read on.

## Linux

Download `openmic-<tag>-linux-x86_64.tar.gz` from the [releases page](https://github.com/DevanMetz/openmic/releases), extract it, and run `./openmic`. A running x86_64 copy can update itself: click the version number, then **Update** and **Restart to update**. OpenMic downloads that archive, checks its SHA-256 checksum and signature, and replaces the binary that is running. PulseAudio, or PipeWire with `pipewire-pulse`, and the `pactl` command are required (`pulseaudio-utils` on Debian/Ubuntu, `pipewire-pulse` on PipeWire-only systems). Without them OpenMic still runs, but has no virtual microphone. Links and folders open with `xdg-open` (`xdg-utils`). The window opens on Wayland and on X11.

While OpenMic runs it creates a 48 kHz stereo null sink, **OpenMic Virtual Cable**, for its processed voice and soundboard, plus a remap source, **OpenMic Microphone**, for Discord, OBS and browsers. Both are removed on exit. A leftover from a crash, or a cable that is not 48 kHz stereo, is replaced on the next launch. On PulseAudio the cable's buffer is capped at 50 ms instead of the null sink's 2 s default. OpenMic opens its streams at 10 ms. **Start on login** writes an XDG autostart entry and opens OpenMic the way you left it. Turning that entry off in the desktop’s startup settings leaves it off. Launching OpenMic again brings the running window back. Computer audio requires a matching monitor source for the selected output. OpenMic matches PulseAudio identifiers first. If identifiers are missing, it accepts a unique name match. If it cannot tell which source belongs to the output, recording stops. On X11, a window or strip saved on a monitor that is no longer connected opens on a connected one, and the window is fitted to the work area. Audio threads ask RealtimeKit (`rtkit`) for real-time priority; without it they keep normal priority and OpenMic logs the refusal. On X11 the level strip stays above other windows and is raised again when another window is focused, without taking focus. Wayland has no client request for that stacking.

Closing the window hides OpenMic in the notification area when the desktop shows StatusNotifier icons, and quits otherwise.

To build on Linux you need Rust plus `clang`, `pkg-config`, `libasound2-dev`, `libdbus-1-dev`, `libxdo-dev`, `libx11-dev`, `libxkbcommon-dev`, `libwayland-dev`, `libgl1-mesa-dev` and `libssl-dev`. Then run `cargo build --release`; the binary is `target/release/openmic`.

Global hotkeys work on X11. On Wayland, the desktop global-shortcuts portal asks for approval. **Settings** shows pending and unavailable shortcuts and lets you retry. Without the portal, only X11 windows receive shortcuts. Other CPU architectures have no published archive, so they have no in-app updater. Dictation checks the destination window on X11. Wayland defaults to manual copy. If you enable Wayland typing, the desktop must grant keyboard access and OpenMic cannot verify the focused window. Denying the request leaves the transcript available to copy.

## Windows requirements

The Rust and compiler requirements below apply only when building from source.

- Windows 10 or 11
- [Rust](https://rustup.rs) (stable) and MSVC build tools
- Network access on the first build: DeepFilterNet is fetched from its GitHub repository at a pinned commit
- A C compiler for the vendored RNNoise: MSVC `cl.exe` cannot compile the VLA usage in `pitch.c`, so the build uses `clang` (e.g. the one shipped with AMD ROCm, or LLVM/Clang for Windows). It must target the MSVC ABI.
- [VB-Audio Virtual Cable](https://vb-audio.com/Cable/) (recommended output)

## Windows build & run

```bat
git clone https://github.com/DevanMetz/openmic.git
cd openmic
cargo run --release
```

The binary is `target\release\openmic.exe`. No administrator access needed; VB-Cable's driver install may require it.

## Discord setup

The **Get set up** checklist at the top of the **Voice** page walks through these steps and ticks each one off; hide it once you're done.

1. Run OpenMic. If VB-Cable isn't installed, click **Get VB-Cable**, run its setup as administrator, and OpenMic switches to it on its own once it appears.
2. Select your physical microphone.
3. OpenMic sends your voice to **CABLE Input (VB-Audio Virtual Cable)** automatically on every launch. It never defaults to your speakers, which would play your mic back out loud. Automatic microphone selection skips **CABLE Output** to avoid feeding the processed audio back into itself.
4. While it runs, OpenMic also makes **CABLE Output** your Windows default microphone, so Discord's **Input Device** can stay on **Default**. Your previous default comes back when processing stops or OpenMic closes; after a crash, OpenMic restores it when processing next stops. Untick **Make CABLE Output my Windows default mic while running** to set Discord's input to **CABLE Output** by hand instead.
5. In Discord (**User Settings → Voice & Video**), disable Discord/Krisp noise suppression to avoid double processing.
6. Click **Test my mic** beside **Bypass** and speak for 5 seconds. Compare **Raw** and **Cleaned** locally. The cleaned preview ignores mic mute and excludes soundboard clips. The test plays on your headphone monitor output (or the Windows default output). It refuses VB-Cable and your configured processed output, including when either is the Windows default; choose headphones as the monitor output to listen. **Cleaned** uses your current settings, so change a preset or slider and play it again. Click the selected preview again to stop, including while cleanup is still running.

When the five seconds are up, **Finishing mic test…** shows while the WAV finishes and loads in the background. Microphone controls stay responsive, and the previous preview is kept if the new take fails. **Cancel test** discards the new test while recording or finishing so you can record again or listen to the previous preview.

Use **Tab** or **Shift+Tab** to reach **Bypass**, the mic-test buttons and the previews. Controls wrap and scroll into view at larger text sizes. Cancelling returns focus to **Test my mic** or **Record again**, ready for another test.

The defaults (DeepFilterNet 3, voice gate, rumble filter) aim to send only your voice.

## Devices that connect late

OpenMic keeps saved microphone and monitor choices when they are missing at launch. With **Start processing automatically** enabled, or after you click **Start**, it waits for the microphone and processed output. A missing headphone monitor does not block the call. The processed output returns to VB-Cable at launch whenever it is available. **Stop** cancels the wait; connecting a device afterwards does not restart processing. Use **Refresh** under **Routing** on the **Voice** page to replace a missing device with an available one.

Holding **Enter** or **Space** on **Start**, **Stop**, **Mute** or **Unmute** changes the state once. Release and press again for another change. The same button keeps keyboard focus when its name changes, including while waiting for a device; focus stays visible when you resize, zoom or switch pages.

Switch pages across the top of the window. Use **Tab** or **Shift+Tab** to move between controls, then **Space** or **Enter** to select a page. At smaller sizes, the page scrolls beneath the navigation and meters.

**MIC** shows the processed microphone level before soundboard clips are added. **MIX** shows the combined output. If you mute your voice while a clip plays, only the mix meter moves. The bars show peaks from −60 to 0 dBFS. A short marker helps you see sudden peaks. Hover over the status for the full output name and any warnings.

Routing selectors scroll into view with **Tab** and **Shift+Tab**, and stay within the window when you zoom. Long device names are shortened in the selectors and menus; hover to see the full name. Press **Enter** to open a focused selector, **Tab** to move between devices, and **Enter** to choose. **Escape** closes the menu without changing the route.

If the microphone or processed output is unplugged while processing, OpenMic shows **reconnecting…** and starts again as soon as it is back; VB-Cable stays your default microphone meanwhile. **Stop** cancels the wait. Use **Refresh** if you want to select a different device or its name has changed. OpenMic opens the headphone monitor when **Hear yourself** or **Hear soundboard** is on. If the monitor disappears, OpenMic keeps sending audio to the processed output and retries local listening separately.

## Voice effects and filters

Open **Voice** and choose any combination in **Voice FX**. For a subtle change, try **Natural**, **Warm** and **Room** with **Mix** at 35%. For a distinct character voice, try **Deep** with **Radio** at 100%.

| Control | Choices |
|---|---|
| **Voice** | **Natural** keeps your pitch. **Deep** lowers it, **Helium** raises it, and **Robot** adds a metallic buzz. |
| **Filter** | **Flat** keeps the original tone. **Warm** adds body and **Bright** emphasizes detail. **Radio** adds saturation, **Telephone** narrows the frequency range and **Muffled** softens high frequencies. |
| **Space** | **Dry** adds no reflections. **Room** adds short reflections. **Echo** repeats your voice at quarter-second intervals with fading volume. |
| **Mix** | Blend the processed microphone with the effects. Set 0% to hear just the cleaned mic or 100% for the full effect. |

Use **Test my mic** and compare **Raw** with **Cleaned** to try different combinations locally. **Hear yourself** lets you monitor effects live on headphones. Effects run after the speech gates and before soundboard mixing. They leave soundboard clips and raw microphone recordings unchanged.

**Reset FX** clears the effects and leaves noise removal, gates and gain alone. Save a combination with **+** under **Presets**. Built-in presets and older saved presets load with neutral effects. **Mute** and **Bypass** clear buffered echoes immediately.

## Adjusting

On a wide window, **Voice** puts devices and presets beside **Voice processing**. Narrower windows stack them in that order. When space allows, a three-second graph compares the input and processed mic levels on the same scale. The traces show root mean square (RMS) levels, so brief peaks can appear higher on the meters.

The **Voice** page lists each setting as a row, in the order your voice passes through them. Each row has its name, a short line saying what it does, a horizontal slider, and its value. On narrow windows or at larger text sizes, the control and value move below the name and switch. Hover over the name, description, or slider for tips on when to raise or lower it. Click or drag a slider to change the setting. Scroll over it for fine steps or double-click it to reset. **Tab** and **Shift+Tab** focus controls and scroll them into view; resizing keeps the focused control visible. With a control focused, **Up** or **Right** increases the value and **Down** or **Left** decreases it by the same fine step as scrolling; **Home** and **End** select its minimum and maximum. A switch turns a setting on or off; rows that are off are dimmed.

| Row | What it does | Drag | Wheel step |
|---|---|---|---|
| **Your mic** | Adjusts mic level before noise removal and gates | Right for louder | 0.5 dB |
| **Remove rumble** | Cuts low thumps and hum below a pitch | Right to cut more bass | 1 Hz |
| **Remove noise** | Reduces background noise | Right for more suppression | 1% |
| **Speech gate** | The gate opens for speech, including other speakers and TV dialogue. The live marker shows speech probability and turns green when the gate opens | Left if quiet words get cut off, right for stricter detection | 1% |
| **Quiet cut-off** | Mutes audio below the threshold. The input marker turns green when the gate opens | Right for a higher threshold | 1 dB |
| **Keep my voice even** | Raises quiet speech and lowers loud speech toward a target level. Off by default | Right for a louder target | 1 dB |
| **Mic output** | Adjusts your processed voice without changing soundboard clip volume | Right for louder | 0.5 dB |
| **Hear yourself** | The headphone monitor, on the monitor output chosen under **Routing**; use headphones to prevent feedback | Volume, left or right | 1% |

**Keep my voice even** adjusts by up to 18 dB, and only while you talk. It holds its level through pauses so background noise doesn't swell between sentences. It takes a few seconds to settle when you first speak. Presets you save include it, and the built-in presets turn it off.

When your voice and clips add up to more than full scale, OpenMic turns the mix down for a moment instead of cutting off the peaks. Quieter audio passes unchanged. This adds 2 ms of delay.

Pick a starting point from the preset chips (**Balanced**, **Mechanical keyboard**, **Quiet room**, **Noisy room**, **Low CPU**). **+** saves your current settings as a preset. Right-click a saved one to delete it. Click the model name under **Remove noise** to switch between DeepFilterNet and RNNoise. **Bypass** skips noise reduction, both gates, voice leveling and voice effects. Input gain, the rumble filter, output gain and microphone mute still apply. Changing mute, bypass or the noise model clears buffered microphone audio. The speech gate can take a moment to reopen. DeepFilterNet starts when needed, with RNNoise available while it loads. OpenMic reopens at the size and place you left it.

Preset chips scroll into view with **Tab** and **Shift+Tab** and keep focus when the window resizes. Long saved names shorten to one line; hover to read the full name. Focus **+** and press **Enter** or **Space** to name and save your current settings. **Enter** saves the name; **Escape** closes the menu and keeps your draft. Focus a saved preset and press **Shift+F10** to reach **Delete preset**; **Escape** returns to that preset.

Keyboard saves and deletes keep **+** visible after the preset list changes. Holding **Enter** or **Space** opens, saves, or deletes once; release and press again for the next action. Saving or deleting with the mouse preserves where you scrolled.

Settings are saved automatically using atomic file replacement, so an interrupted write leaves the previous settings intact. If saving fails, the status panel shows **Settings not saved · retrying…**; hover over it for details. OpenMic retries while it runs.

If OpenMic cannot read its settings file at startup, it shows a recovery screen and keeps audio stopped. The file is protected from autosave and shutdown writes. Use **Open settings folder** to repair or restore it, or move it to a backup location to start fresh, then click **Retry loading**. A failed load does not silently replace your preferences with defaults or an older copy.

Holding **Enter** or **Space** on **Retry loading** retries once. Release and press again after repairing the file. A failed keyboard retry keeps **Retry loading** visible; a successful one moves focus to **Start** or **Stop**. Moving focus, pressing **Escape**, or retrying with the mouse preserves your choice, and you can scroll to read long errors.

## AI Voice (experimental)

OpenMic converts speech locally with MeanVC2 or RVC through ONNX Runtime. The built-in mode needs no server, browser, transcript or cloud API key. Model files and runtime libraries are separate from the executable.

1. Select headphones under **Monitor output**. Scroll to **Voice → AI Voice**, select a **Voice model**, enable **Use AI voice** and start processing.
2. Check **Listen on headphones** to hear the mic sent to your calling app. This is the same control as **Hear yourself**. **Pass-through** immediately sends your regular processed voice to both destinations and keeps the selected model loaded. Uncheck it to resume conversion.
3. Change models directly in the list. The mic stays silent during loading and on conversion errors, unless pass-through is selected. For RVC, **Pitch** shifts the converted voice by up to one octave. OpenMic remembers the chosen model and pitch. AI Voice starts off each time you launch OpenMic.
4. Choose an installed English voice. Male options include Michael, Echo, Fenrir and Puck (US) and Daniel, George and Lewis (UK). Female options include Heart, Bella, Kore, Nova, Sarah and Sky (US) and Alice, Emma and Isabella (UK). **Preview voice** plays a converted phrase locally without sending it to the virtual mic. This mode runs MeanVC2 on CPU and buffers additional context for clarity. Allow about half a second. RVC uses 80 ms blocks with 40 ms of future context and offers **GPU acceleration** on Windows. The displayed time is compute time per block. Buffering, device and chat software delays are additional.

Mute silences both voice modes and invalidates queued conversions. **Bypass** skips regular cleanup and effects while leaving AI Voice active. Soundboard clips are mixed after conversion. Raw recordings, dictation and **Test my mic** use their own audio paths.

### Local voice files

In builds with **Download AI Voices**, open **Voice → AI Voice**, turn off **Use AI voice** and click **Download AI Voices**. The installer fetches up to 480 MB from PyPI and Hugging Face on x64 Windows or Linux. It checks the downloads, optimizes the models and installs 16 English voices with local previews. No Python installation is needed. Cancel at any time and click the button again to reuse completed files.

When setup finishes, choose **Voice model** and try **Preview voice**. To shorten the list, turn off **Use AI voice** and uncheck individual voices under **Voice library and external engine → Show in voice list**. This keeps the files on disk. The installer leaves existing references and previews in place. Run **Download AI Voices** again to check runtime libraries, models and optimized graphs. Setup keeps a sibling `.backup-*` copy before replacing a mismatched managed file. If a library is in use, restart OpenMic and run setup before enabling AI Voice. RVC packs remain optional and separate.

#### Manual setup (including v0.21.0)

The Windows library is in `%LOCALAPPDATA%\OpenMic\Voice`. Use trusted runtime files and voices you have permission to use. Model packs retain their own terms of use.

- `runtime\` contains ONNX Runtime 1.22 with DirectML, including `onnxruntime.dll`, `DirectML.dll` and `onnxruntime_providers_shared.dll`. On Linux the equivalent location is `$XDG_DATA_HOME/OpenMic/Voice/runtime/libonnxruntime.so` (usually under `~/.local/share`).
- For the English voices, place the four files `content_160ms.onnx`, `dit_120ms.onnx`, `speaker.onnx` and `vocoder.onnx` from [Moonbox’s MeanVC2 export](https://huggingface.co/moonbox-dev/MeanVC2-ONNX/tree/efb0d9bcca3c96511e7a120d2f0f10d73d479610/int8) in the `MeanVC2` subfolder. Keep the model repository’s NOTICE and license files. The engine is ASLP-lab MeanVC2 with a WavLM speaker encoder. Save [Kokoro's synthetic Heart reference](https://huggingface.co/hexgrad/Kokoro-82M/blob/f3ff3571791e39611d31c381e3a41a3af07b4987/samples/af_heart_1.wav) there as `af_heart.wav`. Additional synthetic Kokoro references go beside it as af_bella.wav, af_kore.wav, af_nova.wav, af_sarah.wav, af_sky.wav, bf_alice.wav, bf_emma.wav, bf_isabella.wav, am_michael.wav, am_echo.wav, am_fenrir.wav, am_puck.wav, bm_daniel.wav, bm_george.wav and bm_lewis.wav. Place the corresponding converted sample WAV files with matching names in the previews subfolder. Each installed reference works independently. Use `python scripts/optimize_meanvc.py <MeanVC2-folder>` with numpy and onnx installed to expand the constant weights for faster processing. This creates two local `.static.onnx` files. No Python process is needed while using OpenMic.
- For RVC the library root contains `contentvec-f.onnx` (layer 12) and CREPE `tiny.onnx`.
- Each folder in `models\` holds one 40 kHz, pitch-conditioned RVC ONNX file and its `params.json` metadata (`voice_changer_type` RVC, `embedder` hubert_base_l12, `is_f0` true, `sample_rate` 40000 and `model_file` set to the filename). OpenMic uses speaker 0. Turn off AI Voice and use **Voice library and external engine → Rescan models** after adding packs.

### Optional external engine

For Beatrice V2 or an existing [VCClient](https://huggingface.co/wok000/vcclient000/tree/main) setup, turn off AI Voice and choose **Use external VCClient for Beatrice or RVC**. Start a trusted server on 127.0.0.1, match its HTTP port in OpenMic, and select a voice in VCClient. Use Client mode, 48 kHz input and output, pass-through off and capture stopped. Enable AI Voice and click **Reconnect** after external model changes. This mode sends mic audio to the local server and uses its response.

## Soundboard

Drop one or more audio files onto the main window from any page to add them to the soundboard. OpenMic shows the new pads, skips files already on the board, and reports any files it could not read.

Clips load in the background so microphone controls stay responsive. The Soundboard page shows import progress and **Cancel import**; cancellation keeps the pads already added. Drop more files or use **Add clips** while an import runs to add them to the queue. If search has focus, completed imports keep your query so you can continue typing.

The pad grid uses fewer columns in narrow windows or at larger text sizes. Import, search and playback controls wrap and scroll into view with keyboard focus. Resizing keeps focus on the same clip or control and keeps the whole focused pad visible, including while you rename it. Tall clip menus scroll to reveal the focused control.

Soundboard clips can be up to 10 minutes at 48 or 96 kHz. The decoded source is also limited to 57.6 million samples per channel, so a 192 kHz clip can be up to 5 minutes. The limit applies before trimming. You can still save longer recordings as WAV files.

Open **Soundboard** and drop audio files onto the page or choose **Add clips**. Click the play symbol on a pad to play, pause or resume. The progress bar stays put while paused. Pads on the floating strip work the same way. A pad hotkey restarts a one-shot clip from the beginning.

- **Find a clip.** Press **Ctrl+F** to search by name or hotkey. Press **↓** to focus the first match, then **Enter** or **Space** to play it. **On strip** shows starred pads. **Active** shows playing, paused and loading clips. Choose **All** to see the whole board with the current search.
- **Organize the board.** Click a name to rename it or drag one pad onto another to reorder. Turn on **Large pads** for bigger targets. Use **☆ Add to strip** to pin a pad and **★ On strip** to unpin it. The × on a pad removes it from the board and leaves the file on disk.
- **Undo a removal.** Choose **Undo removal** or press **Ctrl+Z** on the Soundboard. OpenMic remembers the last 20 removals until you quit. Each pad comes back in its old position with its name, trim, volume, loop, color, page and strip pin. Restoring a pad leaves it stopped. If you reassigned its shortcut, the new owner keeps it. Re-importing the same file creates a fresh pad and clears that file’s undo entry. While you edit text or a number, Ctrl+Z belongs to that field.
- **Edit a pad.** Choose **Edit** to pick a color, assign a hotkey, adjust the pad volume from 0% to 500% or trim the clip. Drag the waveform markers or type the start and end times. **Preview locally** plays the selection without sending it to the processed output. Trimming leaves the original file intact.
- **Loop a sound.** Check **Loop** in the pad’s **Edit** popup or right-click menu. Press the pad, its strip button or its hotkey to repeat the selected trim. Press again to stop. Unchecking **Loop** during playback lets the current pass finish. Each pad remembers its setting. Local preview and WAV export still use one pass.
- **Export a sound.** Choose **Edit → Export Sound…** or right-click the pad and choose **Export Sound…**. Save the selected trim as a 48 kHz mono 16-bit WAV at its original level, independent of pad, board and monitor volume. Choose a different filename from the source.
- **Layer clips.** Turn on **Let clips overlap** to play up to 16 clips together. Use **Stop** on an individual pad to end just that clip. **Stop clips** ends all playback, clears paused clips and cancels pending playback.
- **Talk over clips.** Check **Lower clips while I talk** to drop clips to a quarter of their volume when your microphone picks up speech. They return about half a second after you stop, or about a second with AI Voice on. The change applies to the processed output and **Hear soundboard**. With **Speech gate** on, clips dip when speech passes its threshold. Muting the microphone keeps clips at full volume. Use headphones, since speech in clips played through speakers can reach the microphone and lower them.
- **Even out clips.** Check **Match clip volumes** to play quiet and loud clips at about the same loudness. OpenMic measures the part of each clip you kept in **Edit**. Pad volumes and **Clip volume** still apply on top. Very quiet clips are raised by at most 18 dB, and clips with sharp peaks may be raised less.
- **Use pages.** Choose **New page** to group pads, even before adding your first clip. Drag a pad onto a page name to move it, or choose its page in **Edit**. **All pads** shows every page. **Unassigned** shows pads without a page and accepts drops to clear a pad’s page. Search, **On strip** and **Active** work within the selected tab. Hotkeys and strip pads work on every page.
- **Keep imports organized.** New files and recordings go to the page selected when you start adding them, even if you switch pages before they finish. Adding from **All pads** or **Unassigned** leaves the new pad unassigned. Right-click a page name or press **Shift+F10** on it to rename or delete it. Deleting a page leaves its pads, pending files and restored pads unassigned. If you delete the last page, the board shows all pads together.
- **Listen to the mix.** **Clip volume** controls the whole board. Clips go to the processed output, and changing routes preserves progress and paused clips. **Mute** silences only the microphone. **Hear soundboard** sends clips to the monitor output selected on the Voice page independently of **Hear yourself**. Use the slider beside **Hear soundboard** to lower clips in your headphones without changing the transmitted level or your monitored voice. At 100% it preserves the original mix. Monitor volume still applies to both. Use the **Record** page to make new clips.

**Tab** and **Shift+Tab** move between controls and scroll the focused pad into view. Right-click a pad or press **Shift+F10** for its menu. Keyboard focus starts at the volume slider. **Escape** returns to the pad.

Removing a clip with the keyboard moves focus to the next visible pad, or the previous pad when the last visible one is removed. If no clips match the search, focus returns to search; removing the last clip focuses **Add your first clips**.

Click a volume's percentage, or focus it with **Tab**, to type a value from 0 to 100. For example, `50` and `50%` both set half volume. Changes apply to playing clips immediately. **Tab** and **Shift+Tab** scroll focused playback controls into view on short screens.

Click a pad's name to rename it, or focus the name with **Tab** and press **Enter** or **Space**. Holding the opening key opens the editor once; release before pressing again to edit or save. Press **Enter** or click elsewhere to save, or **Escape** to cancel. Saving or cancelling with the keyboard returns focus to the name; if saving hides the clip from the current search, focus returns to search. The display name is saved for the board, search and strip; the audio file keeps its original name. Leaving the name blank restores the filename label.

If you edit a clip's audio file outside OpenMic, the next time you start the pad or open its trim controls, OpenMic reloads the audio and updates its duration and waveform.

Editing a pad's trim or source file leaves its current playback intact. Playing and paused pads show the duration of their loaded selection. Restarting the pad applies the latest trim and reloads any changed audio.

The strip microphone responds to the processed voice before clips are added. The **MIX** meter in the main window includes clips. The strip highlights playing pads in green and paused pads in amber. Long names shorten to fit; hover a pad for its full name and current action. When more pads are starred than fit, scroll over the pads with the mouse wheel or a horizontal touchpad gesture. **Tab** and **Shift+Tab** move from the microphone through the pads, preset and expand button; **Enter** or **Space** activates the focused control. Focused controls show an outline. Focusing a pad or resizing its area scrolls it into view. The microphone and expand button stay in place. Right-click a strip pad, or focus it and press **Shift+F10**, to open the Soundboard and scroll to that pad for its controls and full error details. A paused clip can resume its loaded audio even if the source file has become unavailable.

Hover details appear above or below the strip and stay within the screen without taking keyboard focus. Screen readers can read the full name, action and error without hovering.

Trim waveforms load in the background, including while OpenMic is stopped. The menu shows **Loading waveform…** until the controls are ready, or **Retry waveform** if the file could not be read. Click **Preview locally** to hear the selection on your monitor headphones or speakers, even while OpenMic is stopped or **Hear soundboard** is off. Preview uses the clip, soundboard, and monitor volumes. Click **Stop preview**, change a trim point, or close the editor to stop listening. If an edited file is shorter than the saved points, the menu shows those points and offers **Reset** to use the full current clip. Closing it cancels an unfinished preview unless the pad is also waiting to play.

The first playback after launch, or after editing a clip, loads its audio in the background. The pad shows **Loading**; click it again or use **Stop clips** to cancel. Cached clips start immediately. With overlap off, choosing another pad cancels older pending playback; with overlap on, requested clips load one at a time and start as each is ready. A failed load stays marked **Failed** on its pad, even when another clip plays. Hover for the full error and click to retry. Starred pads also show failures in red with a **!** on the strip.

## Record

To make a clip, choose **Microphone** (the selected raw mic) or **Computer audio** (the Windows default output or another playback device), then click **Record** and **Stop recording**. While it records, a live waveform, level meter and running file size show what's being captured; afterwards the whole take is drawn so you can check it before keeping it. Name the take and choose **Save WAV** or **Add to soundboard**. Takes are written to disk as they record, so there's no time limit beyond the WAV format's 4 GB (about six hours of 48 kHz stereo); a take you discard is deleted. Check the full device name before you start. If capture is interrupted, **Partial take** identifies the audio you can still save. Computer audio records the full mix playing through the chosen output, and recording works even when OpenMic processing is stopped.

The **Device** line shows the device opened for the current recording and keeps that name with the finished take. Changing microphone routing or the Windows default device applies to the next recording.

**Tab** and **Shift+Tab** move between recording controls and scroll them into view. Controls wrap when you zoom the interface, and long output-device names are shortened with the full name on hover. In the output-device selector, **Enter** opens the menu, **Tab** moves between devices, **Enter** chooses one, and **Escape** closes it without changing the device.

**Stop recording** stops capture and finishes the WAV in the background. The Record page shows **Finishing** while the disk writer drains the remaining audio; microphone controls stay responsive. Wait for **Take ready** before saving or adding it to the soundboard.

Stopping with the keyboard keeps focus on the finishing status, then moves to **Name** when your take is ready or **Record** if it is empty. Holding **Enter** or **Space** leaves the ready name and controls unchanged; release before the next action. Moving focus or changing pages while the take finishes preserves your new focus.

If writing a recording fails, OpenMic stops and reports the error. When possible, it recovers the complete audio frames already on disk so you can save the partial take; a recovered take carries a warning. Capture failures are reported even if the take is empty.

Saving a take replaces an existing WAV only after the new file is complete, including when saving to another drive. If saving fails, your previous WAV stays intact and the take remains available to retry. Hover over the recording status to read the full error or partial-take warning, including details that do not fit on the page.

**Save WAV** and **Add to soundboard** save in the background, so microphone controls stay responsive even when copying a long take to another drive. The Record page shows **Saving** until the file is ready. A take added to the soundboard keeps an active search query so you can continue typing. If you quit during a save, OpenMic waits for it to finish; a failed save keeps the window and take open for retry.

Keyboard saves move focus to the saving status, then return to **Record** when the save succeeds or to the save control when it fails. Discarding a take with the keyboard also returns to **Record**. Holding **Enter** or **Space** performs the action once; release before starting another recording. Moving focus or changing pages during a save preserves your new focus.

If you quit with a recording running or a take still unsaved, OpenMic asks whether to return to it or discard it and quit. Discarding stops capture and removes the temporary WAV without waiting for its writer to drain. Closing to the notification area keeps the recording available without asking.

## Hotkeys and the notification area

Set shortcuts for **Mute mic**, **Push to talk**, **Push to mute**, **Bypass processing**, **Stop all clips** and **Speech to text** on the **Settings** page, and for each pad from its right-click menu. Click **Set…**, then press the combination; Esc cancels. Shortcuts need Ctrl or Alt so they can't swallow ordinary typing, except the spare keys F13–F24 that macro pads and stream decks send. A shortcut given to a new action is taken from its old one. If registration fails, check the affected shortcut on **Settings**. Choose **Retry unavailable shortcuts** after resolving the conflict or adjusting portal permissions.

To use **Push to talk**, set its key and mute the mic. Hold the key to speak and release it to go silent again. While the mic is unmuted, the key does nothing. **Push to mute** silences the mic while you hold it, and wins if you hold both. These two shortcuts also accept F1–F12 and Insert on their own, but other apps won't receive that key while OpenMic runs. With a push-to-talk key set, OpenMic keeps processing the muted mic so it can open right away. That uses the same CPU as an open mic.

Shortcut controls wrap within narrow windows and scroll into view with **Tab** and **Shift+Tab**. Long combinations shorten to one line; hover to read the full shortcut. Focus **Set…** and press **Enter** or **Space** to capture a combination; **Escape** cancels and returns to that control. **Clear** removes the chosen shortcut and keeps keyboard navigation usable even when global shortcuts are unavailable. Holding **Enter** or **Space** while clearing changes only that binding; release and press again to activate the next control. In a clip menu, **Clear** moves keyboard focus to **Show on the strip**.

Holding **Enter** or **Space** on **Set…** opens capture once. Release that key before using it in the new combination; you can enter the combination immediately after activating **Set…**. If a key is rejected, you can immediately try another combination or press **Escape** to cancel. After saving or cancelling, release a captured key before using it to activate another control. Choosing **Set…** from a clip's keyboard menu returns focus to the pad. Capture preserves text, selected words, volume and keyboard focus, including when you use arrow keys, clipboard shortcuts or an input method. **Enter** or **Space** activates **Cancel** when that button is focused. **Escape** cancels and keeps the pad focused.

Focused settings stay visible when you resize the window. Clicking **Cancel** or **Clear** in a shortcut row keeps the page where you scrolled.

Closing the window hides OpenMic to the notification area when one is available, where processing and hotkeys keep running. Click the tray icon to bring the window back; right-click it for **Mute mic**, **Bypass processing**, **Start/Stop OpenMic**, **Collapse to strip** and **Quit OpenMic**. The icon turns red while the mic is muted and amber while speech to text is listening. Untick **Keep running in the notification area when the window closes** on the **Settings** page to make closing quit instead. With **Start with Windows** on, OpenMic starts hidden in the notification area, even if you'd collapsed it to the strip.

## Updates

OpenMic checks GitHub Releases once a day. To check right away, click the version number in the upper-right corner. When there's a newer version, the top of the window shows **vX.Y.Z available**: click **What's new** to read the release notes, then **Update** and **Restart to update**. OpenMic checks the download against the release's SHA-256 checksum and its Ed25519 signature (made by the release workflow's private key; the public key is built into OpenMic, so a tampered release is refused), replaces its executable in place (so shortcuts and **Start with Windows** keep working), and opens again as the new version. Linux x86_64 installs the signed `openmic-<tag>-linux-x86_64.tar.gz` the same way, replacing the running binary so a login entry that points at it keeps working. Nothing installs until you click, so an update never interrupts a call. Untick **Check for updates daily** on the **Settings** page to stop the daily check. If OpenMic's folder isn't writable (for example under Program Files), download the new version from the releases page instead.

Keyboard update actions run once while **Enter** or **Space** is held; release before the next action. **Update** and **Retry update** move focus to **Cancel**, then to the next update action when downloading finishes. Cancelling or blocking a restart returns focus to the version number. Installation errors focus **Dismiss**, then return to **Restart to update**. Moving focus or changing pages during a download preserves your choice.

Opening **What's new** with the keyboard moves focus into the notes window. Use **Page Up**, **Page Down**, **Home** or **End** to scroll while a control in that window has focus. **Close** or **Escape** returns focus to **What's new**, or to the version number if the update has moved on.

Links and folder buttons also open once while **Enter** or **Space** is held, including **Releases page**, **Get VB-Cable**, **Open log folder** and **Open settings folder**. Release and press again to open another window.

## Speech to text

On the **Dictation** page, pick a model and click **Download**. Tiny, Base and Small have English versions. Base and Small also support multiple languages. OpenMic checks each file against the size and SHA-256 digest for the selected revision. If a file is missing or damaged, choose **Repair** to download the affected files again.

Set a **Shortcut**, put the cursor in the destination app, hold the shortcut while speaking, and release it to transcribe locally. Choose **Press to start, again to stop** for longer dictation. Recording ends automatically after 5 minutes. Turn on **Copy only** before finishing a take to keep text in OpenMic until you choose **Copy**. A queued take keeps its delivery setting.

On Windows and X11, OpenMic remembers the focused window when you stop recording and checks it again before typing. If the check fails, use **Copy** on the Dictation page. These checks cannot distinguish every field within one app. For sensitive text, use **Copy only**. Elevated Windows apps may reject typing. Wayland uses manual copy by default and offers an explicit opt-in for portal typing.

Starting **Download** with the keyboard moves focus to **Cancel**. Cancelling, finishing a download or using **Remove** returns focus to the model selector. Holding **Enter** or **Space** performs the action once; release before taking the next action. Moving focus, changing pages or choosing the next model during a download preserves your choice. If dictation makes a focused **Remove** button unavailable, focus returns to the model selector.

When dictation stops, **Finishing recording…** shows while the WAV writer drains its remaining audio in the background. The next take can start once this finishes, or immediately after you discard it.

While listening or finishing a take, **Discard recording** on the Dictation page stops the current take without transcribing or typing it. This also works if its shortcut has been cleared or reassigned; the previous transcript stays available to copy.

After recording, **Cancel transcription** discards the current transcription and any queued takes before they type. OpenMic shows **Cancelling transcription…** until the worker finishes its current model step. The previous transcript stays available to copy, and new recordings can be transcribed normally.

Keyboard cancellation keeps focus on the progress status until transcription stops, then moves to **Copy**, or the model selector if there is no previous transcript. Activating **Discard recording** from the keyboard returns focus to the same controls. Release **Enter** or **Space** before taking the next action. Moving focus or changing pages while cancellation finishes preserves your choice.

**Tab** and **Shift+Tab** scroll focused Dictation controls into view on short screens. In the model selector, **Enter** opens the menu, **Tab** moves between models, **Enter** chooses one, and **Escape** closes it without changing the model. Choosing a model returns focus to the selector. Shortcut warnings and new recordings preserve keyboard focus, and background status changes preserve your transcript selection.

The transcription queue holds open audio files marked for deletion. Quitting cancels pending transcription and model downloads, and closing the file handles releases the queued audio. Closing to the notification area keeps them running.

Changes to the speech model or hold/toggle behavior apply to the next recording. A take keeps the model it started with, and models needed by active dictation cannot be removed from the page.

## Logs

OpenMic writes `openmic.log` in its settings folder (`%APPDATA%\OpenMic\OpenMic\config`): startup, processing starts and stops, lost and reconnected devices, audio warnings, default-mic changes, update activity and crashes. Past 1 MB it is renamed to `openmic.old.log` at the next launch. Open the folder from **Settings → Open log folder** and attach the log to a bug report.

## Checks

```bat
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The suite covers the voice gate, rumble filter, DeepFilterNet stage settings, model alignment and quiet-voice preservation, the level gate/bypass/mute DSP, scope wheel and touchpad steps, late-device waiting, cancellation and reconnecting, safe routing defaults, output priming and clock-drift correction, catching up after a processing stall, soundboard mixing, overlap and mute isolation, clip decode/resample, streaming resampler continuity and treble, settings defaults and migration, presets, hotkey parsing and reassignment, tray commands, the app icon, update version checks, checksum verification and executable replacement, and RNNoise noise suppression and voice detection. Run Clippy and tests manually from **Actions → CI → Run workflow**. Branch pushes and pull requests do not start CI. A release tag requires successful Windows and Linux checks on that commit. Both signed packages and their checksums are verified together and checked again on the draft before publication.

To compare the models on a real speech recording mixed with fan noise, typing and rumble:

```bat
set OPENMIC_SPEECH_WAV=C:\path\to\speech.wav
cargo test --release evaluate -- --ignored --nocapture
```
