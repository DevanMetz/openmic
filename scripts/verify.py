"""Run OpenMic checks and collect fresh evidence for the selected workspace."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import wave

ROOT = Path(__file__).resolve().parents[1]
VOICE = [
    "meanvc::tests::discover_installed_references_without_requiring_heart",
    "gui::mic_tab::tests::voice_installer_offers_download_and_cancel_on_first_launch",
    "voice_install::tests::verifies_size_hash_and_cancellation",
    "voice_install::tests::bundled_samples_decode_and_preserve_custom_files",
    "rvc::tests::pass_through_and_mute_never_replay_queued_voice",
    "rvc::tests::generated_voice_transitions",
    "rvc::tests::concurrent_voice_transitions",
]
BOARD = [
    "dsp::tests::ducking_fades_clips_under_speech_holds_through_pauses_and_recovers",
    "engine::tests::only_audible_speech_counts_as_talking",
    "engine::tests::talking_lowers_clips_in_the_live_mix_only_when_enabled",
    "dsp::tests::looping_trim_wraps_without_gaps_and_stops_at_the_next_end_when_disabled",
    "dsp::loudness::tests::matched_clips_play_at_one_loudness_and_pad_volume_still_applies",
    "dsp::loudness::tests::limiting_leaves_normal_audio_exact_and_never_clips_loud_peaks",
    "gui::sound_tab::tests::pages_group_pads_without_touching_the_rest_of_the_board",
    "gui::sound_tab::tests::dropping_a_pad_on_a_page_name_moves_it_there",
    "gui::sound_tab::tests::imported_files_land_on_the_page_they_were_dropped_on",
    "gui::sound_tab::tests::empty_boards_accept_pages_and_preserve_legacy_page_names",
    "gui::sound_tab::tests::unassigned_pads_combine_with_search_strip_and_saved_pages",
    "gui::sound_tab::tests::deleted_pages_cannot_adopt_queued_clips_recordings_or_undo",
    "gui::sound_tab::tests::requeuing_the_same_file_after_cancel_uses_its_new_page",
    "gui::sound_tab::tests::recording_pads_are_added_only_after_the_background_save_succeeds",
    "gui::sound_tab::tests::undo_history_is_bounded_and_only_restored_pads_are_saved",
    "gui::sound_tab::tests::undo_restores_pad_edits_and_focus_without_restarting_audio",
    "gui::sound_tab::tests::keyboard_undo_respects_text_edits_repeats_and_new_shortcut_owners",
    "gui::sound_tab::tests::undo_last_pad_is_keyboard_accessible_on_small_boards",
    "gui::clips::tests::edit_loop_toggles_the_pad_and_hotkey_without_stopping_other_sounds",
    "gui::clips::tests::trim_menu_tab_navigation_reaches_only_named_usable_controls",
    "gui::clips::tests::first_number_entry_preserves_typing_caret_movement_and_selection",
    "gui::clips::tests::keyboard_navigation_reveals_playback_controls_below_a_long_board",
    "gui::sound_tab::tests::soundboard_controls_fit_and_keep_focus_when_text_size_changes",
    "gui::sound_tab::tests::playback_controls_keep_focus_and_numeric_edits_during_status_changes",
]
FLOW = "gui::mic_tab::tests::installer::voice_install_flow"
ONLINE = "voice_install::tests::online_voice_install"
FOCUS = "gui::clips::tests::snapshot_soundboard_playback_focus"


def require_tests(output, expected):
    passed = re.findall(r"^test (\S+) \.\.\. ok$", output, re.M)
    missing = set(expected) - set(passed)
    if missing or not passed:
        raise ValueError(f"Required tests did not run successfully: {sorted(missing)}")
    return passed


def artifact(path):
    data = path.read_bytes()
    if not data or path.is_symlink():
        raise ValueError(f"Missing or empty evidence: {path}")
    if path.suffix == ".png":
        if not data.startswith(b"\x89PNG\r\n\x1a\n") or not data.endswith(b"IEND\xaeB\x60\x82"):
            raise ValueError(f"Invalid PNG: {path}")
    elif path.suffix == ".json":
        if not json.loads(data):
            raise ValueError(f"Empty trace: {path}")
    elif path.suffix == ".wav":
        with wave.open(str(path)) as audio:
            if audio.getframerate() != 48000 or not audio.getnframes():
                raise ValueError(f"Invalid conversion: {path}")
    return {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def verify(feature, online):
    parent = ROOT / "target" / "evidence" / feature
    parent.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(dir=parent))
    print(f"Evidence: {out}", flush=True)
    report = {"feature": feature, "online": online, "steps": [], "files": {}, "ok": False}
    env = dict(os.environ, OPENMIC_EVIDENCE_DIR=str(out))
    start = time.monotonic()

    def run(*command, expected=None):
        step = {"command": list(command), "log": f"step-{len(report['steps'])+1}.log"}
        report["steps"].append(step)
        print(" ".join(command), flush=True)
        with (out / step["log"]).open("wb") as log:
            result = subprocess.run(command, cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT)
        output = (out / step["log"]).read_text(encoding="utf8", errors="replace")
        step["exit"] = result.returncode
        if result.returncode:
            print(output[-5000:], file=sys.stderr)
            result.check_returncode()
        if expected is not None:
            step["passed"] = require_tests(output, expected)
            print(f"{len(step['passed'])} tests passed", flush=True)

    def check_files(names):
        for name in names:
            report["files"][name] = artifact(out / name)

    cargo = ["cargo", "test", "--locked", "--"]
    voice = feature in ("all", "voice-install")
    board = feature in ("all", "soundboard")
    try:
        with tempfile.TemporaryDirectory(dir=out) as work:
            env["OPENMIC_TEST_VOICE_ROOT"] = str(Path(work) / "offline")
            tests = (VOICE if voice else []) + (BOARD if board else [])
            if feature == "all":
                run("cargo", "fmt", "--all", "--", "--check")
                run("cargo", "clippy", "--locked", "--all-targets", "--", "-D", "warnings")
                for name in ("test_verify_release.py", "test_verify.py"):
                    run(sys.executable, "-B", "scripts/" + name)
                run(*cargo, expected=tests)
            else:
                run(*cargo, "--exact", *tests, expected=tests)
            if voice:
                run(*cargo, "--ignored", "--exact", FLOW, expected=[FLOW])
                check_files(["01-empty.png", "02-downloading.png", "03-cancelled.png",
                             "04-ready.png", "05-repaired.png", "accessibility.json",
                             "installation.json", "voice-isolation.json"])
            if board:
                run(*cargo, "--ignored", "--exact", FOCUS, expected=[FOCUS])
                check_files([f"board-playback-{control}-{theme}.png"
                             for control in ("stop", "slider", "number", "hear", "monitor-slider", "monitor-number", "overlap", "duck", "match")
                             for theme in ("dark", "light")] + ["soundboard-focus.json", "soundboard-loop.png"])
            if online:
                env["OPENMIC_TEST_VOICE_ROOT"] = str(Path(work) / "online")
                run(*cargo, "--ignored", "--exact", ONLINE, expected=[ONLINE])
                check_files(["converted.wav", "timing.json"])
        report["ok"] = True
    except Exception as error:
        report["error"] = str(error)
        raise
    finally:
        report["seconds"] = round(time.monotonic() - start, 2)
        (out / "report.json").write_text(json.dumps(report, indent=2), encoding="utf8")
    print(f"Passed: {out / 'report.json'}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("feature", choices=["voice-install", "soundboard", "all"])
    parser.add_argument("--online", action="store_true", help="download and convert with the real voice pack")
    args = parser.parse_args()
    if args.online and args.feature == "soundboard":
        parser.error("--online requires voice-install or all")
    verify(args.feature, args.online)
