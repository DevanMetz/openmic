use super::*;
use crate::denoise::Cleaner;
use crate::dsp::{Clip, Fade, Mixer, Model, Params};
use std::sync::Arc;

fn tone(amplitude: f32, seconds: f32) -> Vec<f32> {
    (0..(SR as f32 * seconds) as usize)
        .map(|i| amplitude * (std::f32::consts::TAU * 440.0 * i as f32 / SR as f32).sin())
        .collect()
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak, s| peak.max(s.abs()))
}

/// Deterministic noise in -1..1.
fn noise(seed: &mut u32) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed as f32 / u32::MAX as f32 * 2.0 - 1.0
}

/// Real speech from three of the bundled voices, at about the same level.
fn voices() -> [Vec<f32>; 3] {
    let dir = tempfile::tempdir().unwrap();
    crate::voice_install::samples(dir.path(), &Default::default()).unwrap();
    ["af_heart", "am_michael", "bm_daniel"].map(|name| {
        let audio = crate::decode::load_clip(&dir.path().join(format!("{name}.wav"))).unwrap();
        audio[..audio.len().min(5 * SR as usize)].to_vec()
    })
}

fn run(cleaner: &mut Cleaner, input: &[f32], p: &Params) -> Vec<f32> {
    let frames = input.as_chunks::<FRAME>().0;
    frames
        .iter()
        .flat_map(|f| cleaner.process(f, p).0)
        .collect()
}

/// Loudness of the speech in `samples`, ignoring its pauses.
fn speech_db(samples: &[f32]) -> f32 {
    let powers: Vec<f32> = samples.chunks(FRAME).map(mean_square).collect();
    let loudest = powers.iter().copied().fold(0.0, f32::max);
    let speech: Vec<f32> = powers.into_iter().filter(|p| *p > loudest * 0.01).collect();
    power_db(speech.iter().sum::<f32>() / speech.len() as f32)
}

#[test]
fn leveling_evens_out_real_voices_without_changing_them_when_off() {
    for voice in voices() {
        let base = speech_db(&voice);
        let mut leveled = Vec::new();
        for level in [-34.0, -24.0, -14.0] {
            let input: Vec<f32> = voice
                .iter()
                .map(|s| (s * db_to_gain(level - base)).clamp(-1.0, 1.0))
                .collect();
            // Twice over: the first pass finds the level.
            let input = input.repeat(2);
            let settled = input.len() / 2;
            let off = Params {
                model: Model::Rnnoise,
                ..Default::default()
            };
            let on = Params {
                level_target_db: Some(LEVEL_TARGET_DB),
                ..off
            };
            let plain = run(&mut Cleaner::new(), &input, &off);
            let even = run(&mut Cleaner::new(), &input, &on);
            let (plain, even) = (speech_db(&plain[settled..]), speech_db(&even[settled..]));
            eprintln!("speech at {level} dB: {plain:.1} dB plain, {even:.1} dB leveled");
            leveled.push(even);
        }
        let spread = leveled.iter().copied().fold(f32::MIN, f32::max)
            - leveled.iter().copied().fold(f32::MAX, f32::min);
        assert!(
            spread < 6.0,
            "20 dB apart going in, {spread:.1} dB coming out"
        );
        for level in leveled {
            assert!((level - LEVEL_TARGET_DB).abs() < 5.0, "{level:.1} dB");
        }
    }
}

#[test]
fn the_gain_holds_while_nobody_talks_and_glides_away_when_turned_off() {
    let mut leveler = Leveler::default();
    let quiet = tone(0.02, 0.01);
    for _ in 0..400 {
        leveler.process(&mut quiet.clone(), Some(-20.0), true);
    }
    let raised = leveler.gain_db;
    assert!(raised > 10.0, "quiet speech is raised: {raised:.1} dB");
    for level in [0.0001, 0.02, 0.5] {
        for _ in 0..200 {
            leveler.process(&mut tone(level, 0.01), Some(-20.0), false);
        }
        assert_eq!(leveler.gain_db, raised, "room noise never moves the gain");
    }
    // Whole cycles per frame, so any jump comes from the gain.
    let tone = |amplitude: f32| -> Vec<f32> {
        let step = std::f32::consts::TAU * 4.0 / FRAME as f32;
        (0..FRAME)
            .map(|i| amplitude * (step * i as f32).sin())
            .collect()
    };
    // A shout comes down within a third of a second.
    let mut shout;
    for _ in 0..33 {
        shout = tone(0.7);
        leveler.process(&mut shout, Some(-20.0), true);
    }
    assert!(leveler.gain_db < raised - 12.0, "{:.1} dB", leveler.gain_db);
    let mut last = 0.0;
    for _ in 0..100 {
        let mut frame = tone(0.1);
        leveler.process(&mut frame, None, true);
        for s in frame {
            assert!((s - last).abs() < 0.05, "no clicks while it lets go");
            last = s;
        }
    }
    assert!(leveler.is_neutral());
}

#[test]
fn background_noise_keeps_its_level_between_sentences() {
    let voice = &voices()[0];
    let base = speech_db(voice);
    let mut seed = 7;
    let input: Vec<f32> = voice
        .iter()
        .map(|s| s * db_to_gain(-32.0 - base))
        .chain(std::iter::repeat_n(0.0, 4 * SR as usize))
        .map(|s| s + 0.002 * noise(&mut seed))
        .collect();
    // The hardest case: neither noise removal nor a gate hides the room.
    let p = Params {
        model: Model::Rnnoise,
        strength: 0.0,
        voice_gate: false,
        level_target_db: Some(LEVEL_TARGET_DB),
        ..Default::default()
    };
    let out = run(&mut Cleaner::new(), &input, &p);
    let second = |n: usize| {
        power_db(mean_square(
            &out[voice.len() + n * SR as usize..][..SR as usize],
        ))
    };
    let (first, last) = (second(0), second(3));
    eprintln!("room noise {first:.1} dB just after speech, {last:.1} dB later");
    assert!(
        last - first < 1.0,
        "noise swelled from {first:.1} to {last:.1} dB"
    );
}

#[test]
fn limiting_leaves_normal_audio_exact_and_never_clips_loud_peaks() {
    let input = tone(0.99, 0.5);
    let mut out = input.clone();
    Limiter::default().process(&mut out);
    assert_eq!(out[Limiter::DELAY..], input[..input.len() - Limiter::DELAY]);

    // 12 dB too loud: the wave keeps its shape instead of flattening.
    let mut loud = tone(4.0, 0.5);
    let hard: Vec<f32> = loud.iter().map(|s| s.clamp(-1.0, 1.0)).collect();
    Limiter::process_recording(&mut loud);
    assert!(peak(&loud) <= 1.0);
    let flat = |x: &[f32]| x.iter().filter(|s| s.abs() > 0.999).count() as f32 / x.len() as f32;
    assert!(flat(&hard) > 0.8 && flat(&loud) < 0.05, "{}", flat(&loud));

    // Lone spikes are caught in advance, and full volume comes back exactly.
    let mut spikes = vec![0.5; SR as usize * 3];
    for at in [0, 5_000, 5_001, 30_000] {
        spikes[at] = -7.5;
    }
    let len = spikes.len();
    Limiter::process_recording(&mut spikes);
    assert_eq!(spikes.len(), len);
    assert!(peak(&spikes) <= 1.0);
    assert!(spikes[5_000] < -0.99 && spikes[5_001] < -0.99);
    let steps = spikes[5_002..]
        .windows(2)
        .filter(|w| w[0] > 0.0 && w[1] > 0.0);
    assert!(steps.map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max) < 0.01);
    assert_eq!(*spikes.last().unwrap(), 0.5);
}

#[test]
fn matched_clips_play_at_one_loudness_and_pad_volume_still_applies() {
    let measure = |samples: &[f32]| Loudness::measure(samples, || false).unwrap();
    let played = |samples: Vec<f32>, matching: bool, pad: f32| {
        let mut clip = Clip::new(1, Arc::new(samples.clone()), pad);
        clip.match_gain = measure(&samples).match_gain(0.0, None);
        let mut mixer = Mixer::default();
        mixer.play(clip, false);
        let mut out = vec![0.0; samples.len()];
        mixer.mix_with_monitor(&mut out, None, 1.0, 1.0, Fade::NONE, matching);
        power_db(mean_square(&out))
    };
    let (quiet, loud) = (tone(0.05, 1.0), tone(0.9, 1.0));
    assert!(played(loud.clone(), false, 1.0) - played(quiet.clone(), false, 1.0) > 20.0);
    let level = played(loud.clone(), true, 1.0);
    assert!((played(quiet.clone(), true, 1.0) - level).abs() < 0.5);
    assert!((played(quiet, true, 2.0) - level - 6.0).abs() < 0.5);

    // Only the selected part counts, silence stays silent, and a boost never
    // pushes peaks far past full scale.
    let mut joined = tone(0.05, 1.0);
    joined.extend(&loud);
    let joined = measure(&joined);
    assert!(joined.match_gain(0.0, Some(1.0)) > 4.0 * joined.match_gain(1.0, None));
    assert_eq!(measure(&vec![0.0; 9_600]).match_gain(0.0, None), 1.0);
    assert_eq!(measure(&[]).match_gain(0.0, None), 1.0);
    assert_eq!(joined.match_gain(9.0, Some(12.0)), 1.0);
    let mut clicky = tone(0.01, 1.0);
    clicky[500] = 0.9;
    assert!(measure(&clicky).match_gain(0.0, None) * 0.9 < 2.01);
    assert!(
        Loudness::measure(&loud, || true).is_none(),
        "can be cancelled"
    );
}

#[test]
fn push_to_talk_opens_at_once_and_only_for_audio_said_while_held() {
    let voice = &voices()[0];
    let held = Params {
        model: Model::Rnnoise,
        mute: true,
        push_to_talk: true,
        talk_held: true,
        ..Default::default()
    };
    let released = Params {
        talk_held: false,
        ..held
    };
    // Talking throughout: silent, then heard, then silent again.
    let third = voice.len() / 3 / FRAME * FRAME;
    let mut cleaner = Cleaner::new();
    let before = run(&mut cleaner, &voice[..third], &released);
    let during = run(&mut cleaner, &voice[third..2 * third], &held);
    let after = run(&mut cleaner, &voice[2 * third..], &released);
    assert_eq!(peak(&before), 0.0);
    let open = run(
        &mut Cleaner::new(),
        voice,
        &Params {
            mute: false,
            ..held
        },
    );
    // The chain stayed warm, so this is exactly what an open mic sends.
    assert_eq!(during[5 * FRAME..], open[third + 5 * FRAME..2 * third]);
    assert!(peak(&during[..5 * FRAME]) > 0.0 || peak(&open[third..third + 5 * FRAME]) < 0.01);
    assert_eq!(peak(&after[4 * FRAME..]), 0.0);

    // Something loud just before the press, or after the release, stays private.
    for model in [Model::Rnnoise, Model::DeepFilter] {
        let raw = |p: Params| Params {
            model,
            strength: 0.0,
            voice_gate: false,
            highpass: false,
            effects: crate::dsp::effects::VoiceEffects {
                space: crate::dsp::effects::Space::Echo,
                ..Default::default()
            },
            ..p
        };
        let mut cleaner = Cleaner::new();
        if model == Model::DeepFilter {
            cleaner.wait_for_deep_filter();
        }
        let shout = tone(0.5, 1.0);
        let silence = vec![0.0; SR as usize / 2];
        assert_eq!(peak(&run(&mut cleaner, &shout, &raw(released))), 0.0);
        let leaked = peak(&run(&mut cleaner, &silence, &raw(held)));
        assert!(
            leaked < 0.02,
            "{model:?} sent {leaked} from before the press"
        );
        let leaked = peak(&run(&mut cleaner, &shout, &raw(released)));
        assert!(leaked < 0.02, "{model:?} sent {leaked} after the release");
    }
}

#[test]
fn push_to_mute_wins_and_the_mute_button_still_cuts_everything() {
    let open = Params {
        model: Model::Rnnoise,
        strength: 0.0,
        voice_gate: false,
        push_to_talk: true,
        effects: crate::dsp::effects::VoiceEffects {
            space: crate::dsp::effects::Space::Echo,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(!open.silenced());
    let with = |mute, talk_held, mute_held| Params {
        mute,
        talk_held,
        mute_held,
        ..open
    };
    assert!(with(true, false, false).silenced());
    assert!(!with(true, true, false).silenced());
    assert!(with(true, true, true).silenced() && with(false, false, true).silenced());
    let unbound = Params {
        push_to_talk: false,
        ..with(true, true, false)
    };
    assert!(unbound.silenced() && unbound.resting());

    let mut cleaner = Cleaner::new();
    let speech = tone(0.5, 0.3);
    assert!(peak(&run(&mut cleaner, &speech, &open)) > 0.4);
    // The echo of words already said rings out after push-to-mute...
    let tail = run(&mut cleaner, &vec![0.0; 12_000], &with(false, false, true));
    assert!(peak(&tail[4 * FRAME..]) > 0.1);
    // ...but Mute cuts it immediately, even with a push-to-talk key set.
    run(&mut cleaner, &speech, &open);
    let muted = run(&mut cleaner, &vec![0.5; 12_000], &with(true, false, false));
    assert_eq!(peak(&muted), 0.0);
}
