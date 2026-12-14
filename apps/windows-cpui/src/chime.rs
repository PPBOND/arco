use crate::notices::Kind;
use std::{
    sync::{OnceLock, mpsc},
    time::Instant,
};

const RATE: u32 = 16_000;
const LENGTH: f64 = 0.305;

pub(crate) fn play(kind: Kind) {
    static PLAYER: OnceLock<Option<mpsc::SyncSender<Kind>>> = OnceLock::new();
    if let Some(sender) = PLAYER.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel::<Kind>(8);
        match std::thread::Builder::new()
            .name("arco-chimes".into())
            .spawn(move || {
                let mut active: [Option<Instant>; 3] = [None; 3];
                // Keep the WAV alive until PlaySound replaces it.
                let mut _playing = None;
                for kind in receiver {
                    let now = Instant::now();
                    active[kind.index()] = Some(now);
                    let tones: Vec<_> = [Kind::Complete, Kind::Input, Kind::Error]
                        .into_iter()
                        .filter_map(|kind| {
                            active[kind.index()]
                                .map(|at| (kind, now.duration_since(at).as_secs_f64()))
                        })
                        .filter(|(_, elapsed)| *elapsed < LENGTH)
                        .collect();
                    let wave = wave(&tones);
                    if unsafe {
                        PlaySoundW(
                            wave.as_ptr(),
                            std::ptr::null_mut(),
                            0x0001 | 0x0002 | 0x0004,
                        )
                    } != 0
                    {
                        _playing = Some(wave);
                    }
                }
            }) {
            Ok(_) => Some(sender),
            Err(error) => {
                eprintln!("Could not start notification audio: {error}");
                None
            }
        }
    }) {
        let _ = sender.try_send(kind);
    }
}

fn wave(tones: &[(Kind, f64)]) -> Vec<u8> {
    let duration = tones
        .iter()
        .map(|(_, elapsed)| (LENGTH - elapsed).max(0.))
        .fold(0., f64::max);
    let samples = (duration * f64::from(RATE)).ceil() as u32;
    let bytes = samples * 2;
    let mut output = Vec::with_capacity(44 + bytes as usize);
    output.extend_from_slice(b"RIFF");
    output.extend_from_slice(&(36 + bytes).to_le_bytes());
    output.extend_from_slice(b"WAVEfmt ");
    output.extend_from_slice(&16u32.to_le_bytes());
    output.extend_from_slice(&1u16.to_le_bytes());
    output.extend_from_slice(&1u16.to_le_bytes());
    output.extend_from_slice(&RATE.to_le_bytes());
    output.extend_from_slice(&(RATE * 2).to_le_bytes());
    output.extend_from_slice(&2u16.to_le_bytes());
    output.extend_from_slice(&16u16.to_le_bytes());
    output.extend_from_slice(b"data");
    output.extend_from_slice(&bytes.to_le_bytes());
    for sample in 0..samples {
        let t = f64::from(sample) / f64::from(RATE);
        let value = tones
            .iter()
            .map(|&(kind, elapsed)| {
                let frequencies = match kind {
                    Kind::Complete => [523.25, 659.25],
                    Kind::Input => [587.33, 783.99],
                    Kind::Error => [392., 311.13],
                };
                frequencies
                    .into_iter()
                    .enumerate()
                    .map(|(i, frequency)| {
                        let age = t + elapsed - i as f64 * 0.095;
                        if !(0.0..0.21).contains(&age) {
                            return 0.;
                        }
                        let gain = if age < 0.015 {
                            0.0001 * 750f64.powf(age / 0.015)
                        } else {
                            0.075 * (0.0001f64 / 0.075).powf(((age - 0.015) / 0.185).min(1.))
                        };
                        (age * frequency * std::f64::consts::TAU).sin() * gain
                    })
                    .sum::<f64>()
            })
            .sum::<f64>();
        output.extend_from_slice(
            &((value.clamp(-1., 1.) * f64::from(i16::MAX)).round() as i16).to_le_bytes(),
        );
    }
    output
}

#[link(name = "winmm")]
unsafe extern "system" {
    fn PlaySoundW(sound: *const u8, module: *mut std::ffi::c_void, flags: u32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chimes_are_bounded_pcm_and_can_overlap() {
        for tones in [
            vec![(Kind::Complete, 0.)],
            vec![(Kind::Input, 0.), (Kind::Error, 0.12)],
            vec![(Kind::Complete, LENGTH)],
        ] {
            let bytes = wave(&tones);
            assert_eq!(&bytes[..4], b"RIFF");
            assert_eq!(&bytes[8..16], b"WAVEfmt ");
            assert_eq!(&bytes[36..40], b"data");
            assert_eq!(
                u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize,
                bytes.len() - 44
            );
            assert!(bytes.len() <= 44 + ((LENGTH * f64::from(RATE)).ceil() as usize) * 2);
            assert!(
                bytes[44..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .all(|sample| { i16::from_le_bytes(*sample).unsigned_abs() < 10_000 })
            );
        }
    }
}
