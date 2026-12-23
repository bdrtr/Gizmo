//! Which ear hears a sound that is to one side: the sound itself, off the offline mix.
//!
//! The listener's ears were checked by geometry alone (the right ear is the nearer to a sound on
//! the right), and the stage they are handed to turned that into the opposite sound: on the right
//! meant louder on the left, by 4.4 to 6 dB (Kazma, 2026-12-23).

use gizmo_audio::{AudioManager, PlayOptions};

const RATE: u32 = 44_100;
const LEFT_EAR: [f32; 3] = [-0.1, 0.0, 0.0];
const RIGHT_EAR: [f32; 3] = [0.1, 0.0, 0.0];

fn rms(samples: impl Iterator<Item = f32>) -> f32 {
    let (sum, n) = samples.fold((0.0f32, 0usize), |(s, n), x| (s + x * x, n + 1));
    (sum / n.max(1) as f32).sqrt()
}

/// A manager with a second of a steady tone loaded, and its mix.
fn tone() -> (AudioManager, gizmo_audio::OfflineMix) {
    let (mut audio, mix) = AudioManager::offline(2, RATE);
    let tone: Vec<f32> = (0..RATE)
        .map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / RATE as f32).sin() * 0.5)
        .collect();
    audio.load_samples("tone", &tone, RATE);
    (audio, mix)
}

/// The level in each ear, `(left, right)`, over the next `seconds` of the mix.
fn levels(mix: &mut gizmo_audio::OfflineMix, seconds: f32) -> (f32, f32) {
    let out = mix.pull((RATE as f32 * seconds) as usize);
    (
        rms(out.iter().step_by(2).copied()),
        rms(out.iter().skip(1).step_by(2).copied()),
    )
}

/// How much louder `a` is than `b`, in decibels.
fn louder(a: f32, b: f32) -> f32 {
    20.0 * (a / b).log10()
}

/// The tone played at `emitter`, the listener at the origin facing −Z (its right is +X).
fn heard(emitter: [f32; 3]) -> (f32, f32) {
    let (mut audio, mut mix) = tone();
    audio
        .play_3d_with(
            "tone",
            emitter,
            LEFT_EAR,
            RIGHT_EAR,
            &PlayOptions::default(),
        )
        .expect("the tone plays");
    levels(&mut mix, 0.5)
}

/// **A sound on the right is louder in the right ear, at any distance, and the same on the
/// left.** Discriminating: with the ears handed to rodio's stage as they are, every one of these
/// is the other way round by the same amount.
#[test]
fn a_sound_to_one_side_is_louder_in_that_ear() {
    for x in [0.3f32, 1.0, 4.0, 15.0, 60.0] {
        let (left, right) = heard([x, 0.0, 0.0]);
        assert!(
            louder(right, left) > 4.0,
            "{x} m to the right: the right ear is {:+.1} dB against the left",
            louder(right, left)
        );
        let (left, right) = heard([-x, 0.0, 0.0]);
        assert!(
            louder(left, right) > 4.0,
            "{x} m to the left: the left ear is {:+.1} dB against the right",
            louder(left, right)
        );
    }
    // Ahead, behind, above: both ears alike.
    for emitter in [[0.0, 0.0, -4.0], [0.0, 0.0, 4.0], [0.0, 3.0, 0.0]] {
        let (left, right) = heard(emitter);
        assert!(
            louder(left, right).abs() < 0.1,
            "at {emitter:?}: left {left}, right {right}"
        );
    }
}

/// A sound that crosses from one side to the other is heard to cross: the ears a playing sound
/// is updated with go the same way as the ones it started with.
#[test]
fn a_sound_that_crosses_over_is_heard_to_cross() {
    let (mut audio, mut mix) = tone();
    let id = audio
        .play_3d_with(
            "tone",
            [5.0, 0.0, 0.0],
            LEFT_EAR,
            RIGHT_EAR,
            &PlayOptions::default(),
        )
        .expect("the tone plays");
    let (left, right) = levels(&mut mix, 0.2);
    assert!(louder(right, left) > 4.0, "started on the right");
    audio.update_spatial_sink(id, [-5.0, 0.0, 0.0], LEFT_EAR, RIGHT_EAR, 100.0, 1.0);
    // The stage reads its positions every 10 ms.
    levels(&mut mix, 0.05);
    let (left, right) = levels(&mut mix, 0.2);
    assert!(
        louder(left, right) > 4.0,
        "moved to the left: the left ear is {:+.1} dB against the right",
        louder(left, right)
    );
}

/// **A sound keeps its side at any pitch.** The bus converts a sound whose rate is not its own —
/// one played at a pitch — span by span, and a stereo sound's first span used to end between a
/// left sample and its right (`Primed` held back one sample of it, not one frame): from the
/// second span on every frame was read one sample late. A sound panned hard right at pitch 0.97
/// came out left 0.337, right 0.106, and a 3D sound started at such a pitch was in the wrong ear —
/// at 1, 0.5, 1.5 and 2 nothing showed. Discriminating: with one sample held, every pitch here
/// but those four fails.
#[test]
fn a_sound_keeps_its_side_at_any_pitch() {
    for pitch in [
        0.5f32, 0.75, 0.9, 0.97, 0.999, 1.0, 1.001, 1.03, 1.1, 1.25, 1.5, 2.0,
    ] {
        // Panned hard to each side: nothing in the other speaker.
        for pan in [-1.0f32, 1.0] {
            let (mut audio, mut mix) = tone();
            audio
                .play_with("tone", &PlayOptions::default().pitch(pitch).pan(pan))
                .expect("the tone plays");
            let (left, right) = levels(&mut mix, 0.3);
            let (near, far) = if pan > 0.0 {
                (right, left)
            } else {
                (left, right)
            };
            assert!(
                near > 0.3 && far < 0.003,
                "pan {pan} at pitch {pitch}: left {left:.3}, right {right:.3}"
            );
        }
        // In space, to the right: the right ear.
        let (mut audio, mut mix) = tone();
        audio
            .play_3d_with(
                "tone",
                [6.0, 0.0, 0.0],
                LEFT_EAR,
                RIGHT_EAR,
                &PlayOptions::default().pitch(pitch),
            )
            .expect("the tone plays");
        let (left, right) = levels(&mut mix, 0.3);
        assert!(
            louder(right, left) > 4.0,
            "6 m to the right at pitch {pitch}: the right ear is {:+.1} dB against the left",
            louder(right, left)
        );
    }
}

/// And when the pitch changes while it plays — a Doppler shift. (This held before the frame was
/// primed whole, too: it is here to keep holding.)
#[test]
fn a_sound_keeps_its_side_when_its_pitch_changes() {
    let (mut audio, mut mix) = tone();
    let id = audio
        .play_with("tone", &PlayOptions::default().pan(1.0).looped(true))
        .expect("the tone plays");
    for pitch in [0.97f32, 1.04, 0.8, 1.0, 1.3] {
        audio.set_pitch(id, pitch);
        levels(&mut mix, 0.05);
        let (left, right) = levels(&mut mix, 0.2);
        assert!(
            right > 0.3 && left < 0.003,
            "pitch moved to {pitch}: left {left:.3}, right {right:.3}"
        );
    }
}
