//! The timer's chime: app.js `chime()`, a soft three-note sine made with Web Audio there. Here the
//! same notes are synthesised into a small in-memory WAV and played with `PlaySoundW`, so no sound
//! file ships and no audio library is linked.

use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};

const RATE: u32 = 22_050;
/// (start s, frequency Hz) of the three notes: `[0, .26, .52]` x `[880, 1175, 1568]`.
const NOTES: [(f64, f64); 3] = [(0.0, 880.0), (0.26, 1175.0), (0.52, 1568.0)];
/// Each oscillator stops 0.6 s after its start.
const NOTE_LEN: f64 = 0.6;

/// Plays the chime on a short-lived thread. The ~50 KB sound exists only while it plays: the
/// thread owns it, plays synchronously and drops it on exit (an async `PlaySound` would need the
/// buffer to outlive the call with no signal for when it may go).
pub fn chime() {
    let spawned = std::thread::Builder::new()
        .name("adacik-chime".into())
        .stack_size(64 * 1024)
        .spawn(|| {
            let wav = chime_wav();
            // SAFETY: SND_MEMORY reads a complete RIFF image from the pointer; `wav` stays alive
            // for the whole synchronous call.
            unsafe { PlaySoundW(wav.as_ptr() as _, 0, SND_MEMORY | SND_SYNC | SND_NODEFAULT) };
        });
    if let Err(e) = spawned {
        eprintln!("adacik: chime not played ({e})");
    }
}

/// Gain envelope of one note at `t` seconds after its start: 0 -> .22 linearly in 20 ms, then an
/// exponential ramp to .001 at 0.55 s, held until the oscillator stops (Web Audio
/// `linearRampToValueAtTime` / `exponentialRampToValueAtTime`).
fn gain(t: f64) -> f64 {
    if t < 0.02 {
        0.22 * t / 0.02
    } else if t < 0.55 {
        0.22 * (0.001f64 / 0.22).powf((t - 0.02) / 0.53)
    } else {
        0.001
    }
}

/// 16-bit mono PCM WAV of the whole chime (1.12 s).
fn chime_wav() -> Vec<u8> {
    let total = NOTES[2].0 + NOTE_LEN;
    let n = (total * RATE as f64) as u32;
    let data_len = n * 2;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..n {
        let t = i as f64 / RATE as f64;
        let mut s = 0.0;
        for (at, f) in NOTES {
            let lt = t - at;
            if (0.0..NOTE_LEN).contains(&lt) {
                s += gain(lt) * (std::f64::consts::TAU * f * lt).sin();
            }
        }
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        w.extend_from_slice(&v.to_le_bytes());
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_and_length() {
        let w = chime_wav();
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(&w[8..16], b"WAVEfmt ");
        let data_len = u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize;
        assert_eq!(w.len(), 44 + data_len);
        // 1.12 s at 22.05 kHz
        assert_eq!(data_len / 2, (1.12 * RATE as f64) as usize);
    }

    #[test]
    fn envelope() {
        assert_eq!(gain(0.0), 0.0);
        assert!((gain(0.02) - 0.22).abs() < 1e-9);
        assert!((gain(0.549_999) - 0.001).abs() < 1e-4);
        assert_eq!(gain(0.58), 0.001);
    }
}
