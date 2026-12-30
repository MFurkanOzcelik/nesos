//! Bass level of what is playing, for the pulse around the closed media pill.
//!
//! Pure signal maths (no I/O, no allocation per sample): the capture thread in `adacik-win` feeds
//! the default output's loopback samples in, the UI reads one 0..1 value per frame. Nothing here
//! keeps audio: each sample updates a handful of floats and is gone.
//!
//! Chain: mono -> two cascaded 2nd-order low-pass filters (4th order, 24 dB/octave above
//! `CUTOFF_HZ`) -> rectified peak envelope (fast attack, slow release) -> automatic gain (a slowly
//! decaying peak, so quiet and loud songs pulse alike) -> level. The level mixes how loud the bass
//! is (relative to the recent peak) with how far it stands above its own recent average, so a kick
//! drum reads as a beat while a held bass note settles to a soft, steady glow instead of a
//! permanently full one.

/// Low-pass corner: kick drums and bass lines sit below it, voices and hi-hats far above.
pub const CUTOFF_HZ: f32 = 120.0;
/// Envelope attack: a kick reaches its level within a few milliseconds.
const ATTACK_S: f32 = 0.006;
/// Envelope release: a beat fades out over a few frames instead of blinking.
const RELEASE_S: f32 = 0.18;
/// Recent average the onset is measured against.
const AVERAGE_S: f32 = 0.8;
/// Automatic gain: the reference peak falls by 1/e over this long.
const PEAK_S: f32 = 4.0;
/// Below this envelope (about -40 dBFS) the bass counts as silence. Also hides the small
/// low-frequency kick the filter gives when a high note starts.
const GATE: f32 = 0.01;
/// The reference peak never drops below this (about -28 dBFS), so faint hiss or a fading tail is
/// not blown up to a full pulse.
const FLOOR: f32 = 0.04;
/// The level is worked out once per this many samples (a frame of 48 kHz audio is 1600 samples;
/// 32 keeps the attack sharp at a fraction of the cost of every sample).
const STRIDE: usize = 32;

/// One 2nd-order low-pass section (RBJ cookbook, Butterworth Q), transposed direct form II. The
/// state is f64: at 120 Hz against 48 kHz the poles sit very close to the unit circle, where f32
/// state drifts audibly (here: visibly).
#[derive(Debug, Clone)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn low_pass(rate: f32, cutoff: f32) -> Biquad {
        let w0 = 2.0 * std::f64::consts::PI * (cutoff as f64 / rate as f64);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        Biquad {
            b0: (1.0 - cos) / 2.0 / a0,
            b1: (1.0 - cos) / a0,
            b2: (1.0 - cos) / 2.0 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// One-pole smoothing coefficient for a time constant of `secs` at `rate` samples per second.
fn coeff(rate: f32, secs: f32) -> f32 {
    1.0 - (-1.0 / (rate * secs)).exp()
}

/// Bass meter for one stream. Feed it with `push` (one mono sample) or `feed` (interleaved
/// frames); read `level`.
#[derive(Debug, Clone)]
pub struct BassMeter {
    lp: [Biquad; 2],
    env: f32,
    avg: f32,
    peak: f32,
    att: f32,
    rel: f32,
    avg_k: f32,
    peak_k: f32,
}

impl BassMeter {
    /// A meter for a stream of `rate` samples per second (any rate above about 1 kHz).
    pub fn new(rate: u32) -> BassMeter {
        let r = rate.max(1000) as f32;
        BassMeter {
            lp: [Biquad::low_pass(r, CUTOFF_HZ), Biquad::low_pass(r, CUTOFF_HZ)],
            env: 0.0,
            avg: 0.0,
            peak: 0.0,
            att: coeff(r, ATTACK_S),
            rel: coeff(r, RELEASE_S),
            avg_k: coeff(r, AVERAGE_S),
            peak_k: coeff(r, PEAK_S),
        }
    }

    /// One mono sample (full scale is +-1).
    pub fn push(&mut self, x: f32) {
        let a = self.lp[0].run(x as f64);
        let y = self.lp[1].run(a) as f32;
        let r = y.abs();
        let k = if r > self.env { self.att } else { self.rel };
        self.env += (r - self.env) * k;
        self.avg += (self.env - self.avg) * self.avg_k;
        self.peak = (self.peak - self.peak * self.peak_k).max(self.env);
    }

    /// Interleaved frames of `channels` samples (mixed down to mono). Returns the highest level
    /// seen while they went through, so a beat inside a long packet is not missed.
    pub fn feed(&mut self, frames: &[f32], channels: usize) -> f32 {
        let ch = channels.max(1);
        let scale = 1.0 / ch as f32;
        let mut best = 0.0f32;
        for (i, f) in frames.chunks_exact(ch).enumerate() {
            self.push(f.iter().sum::<f32>() * scale);
            if i % STRIDE == STRIDE - 1 {
                best = best.max(self.level());
            }
        }
        best.max(self.level())
    }

    /// `n` frames of digital silence (a packet the audio engine flags as silent).
    pub fn silence(&mut self, n: usize) -> f32 {
        // the filters settle and the envelope releases just as with real zeros
        let mut best = 0.0f32;
        for i in 0..n {
            self.push(0.0);
            if i % STRIDE == STRIDE - 1 {
                best = best.max(self.level());
            }
        }
        best.max(self.level())
    }

    /// The pulse, 0 (no bass) ..= 1 (a beat at the recent peak).
    pub fn level(&self) -> f32 {
        if self.env < GATE {
            return 0.0;
        }
        let p = self.peak.max(FLOOR);
        let loud = (self.env / p).min(1.0);
        // how far above its recent average, against half the peak: a kick out of a quiet bar
        // reaches 1, the ripple of a held note stays near 0
        let onset = ((self.env - self.avg) / (0.5 * p)).clamp(0.0, 1.0);
        (0.35 * loud + 0.65 * onset).clamp(0.0, 1.0)
    }
}

/// What the UI shows from what the meter last reported: rises at once, falls by `fall` per frame,
/// so the pulse still fades smoothly when the capture delivers nothing (paused output sends no
/// packets at all).
pub fn smooth(shown: f32, reported: f32, fall: f32) -> f32 {
    reported.clamp(0.0, 1.0).max(shown * fall.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn sine(hz: f32, amp: f32, secs: f32) -> impl Iterator<Item = f32> {
        let n = (RATE as f32 * secs) as usize;
        (0..n).map(move |i| amp * (2.0 * std::f32::consts::PI * hz * i as f32 / RATE as f32).sin())
    }

    /// Peak output amplitude of the two filter sections for a steady sine (after settling).
    fn gain(hz: f32) -> f32 {
        let mut lp = [Biquad::low_pass(RATE as f32, CUTOFF_HZ), Biquad::low_pass(RATE as f32, CUTOFF_HZ)];
        let mut best = 0.0f32;
        for (i, x) in sine(hz, 1.0, 1.0).enumerate() {
            let a = lp[0].run(x as f64);
            let y = lp[1].run(a) as f32;
            if i > RATE as usize / 2 {
                best = best.max(y.abs());
            }
        }
        best
    }

    #[test]
    fn low_pass_keeps_bass_and_drops_the_rest() {
        assert!(gain(50.0) > 0.9, "{}", gain(50.0));
        // 4th order: -6 dB at the corner (two Butterworth sections)
        assert!((gain(CUTOFF_HZ) - 0.5).abs() < 0.05, "{}", gain(CUTOFF_HZ));
        assert!(gain(1000.0) < 0.003, "{}", gain(1000.0));
        assert!(gain(5000.0) < 1e-3, "{}", gain(5000.0));
    }

    #[test]
    fn silence_is_zero() {
        let mut m = BassMeter::new(RATE);
        assert_eq!(m.silence(RATE as usize), 0.0);
        assert_eq!(m.feed(&vec![0.0; 9600], 2), 0.0);
    }

    #[test]
    fn high_notes_do_not_pulse() {
        let mut m = BassMeter::new(RATE);
        let tone: Vec<f32> = sine(2000.0, 0.8, 1.0).collect();
        assert_eq!(m.feed(&tone, 1), 0.0);
    }

    #[test]
    fn a_kick_attacks_fast_and_releases_slowly() {
        let mut m = BassMeter::new(RATE);
        // quiet bed first so the meter has a recent average to stand out from
        m.silence(RATE as usize / 2);
        let kick: Vec<f32> = sine(55.0, 0.7, 0.03).collect();
        let hit = m.feed(&kick, 1);
        assert!(hit > 0.8, "hit {hit}");
        // 60 ms after the kick: still clearly lit (no blink)...
        let after = m.silence(RATE as usize * 60 / 1000);
        assert!(after > 0.4, "after 60 ms {after}");
        // ...and gone well before the next beat of a 120 bpm song
        m.silence(RATE as usize * 400 / 1000);
        assert!(m.level() < 0.1, "after 460 ms {}", m.level());
    }

    #[test]
    fn steady_bass_settles_below_beats() {
        let mut m = BassMeter::new(RATE);
        let held: Vec<f32> = sine(60.0, 0.6, 3.0).collect();
        m.feed(&held, 1);
        let steady = m.level();
        assert!(steady > 0.2 && steady < 0.5, "steady {steady}");
    }

    #[test]
    fn quiet_songs_pulse_like_loud_ones() {
        let run = |amp: f32| {
            let mut m = BassMeter::new(RATE);
            let mut best = 0.0f32;
            for _ in 0..4 {
                let kick: Vec<f32> = sine(55.0, amp, 0.03).collect();
                best = m.feed(&kick, 1);
                m.silence(RATE as usize * 470 / 1000);
            }
            best
        };
        let (loud, quiet) = (run(0.8), run(0.1));
        assert!((loud - quiet).abs() < 0.15, "loud {loud} quiet {quiet}");
    }

    #[test]
    fn stereo_frames_are_mixed_down() {
        let mut a = BassMeter::new(RATE);
        let mut b = BassMeter::new(RATE);
        let mono: Vec<f32> = sine(55.0, 0.5, 0.05).collect();
        let stereo: Vec<f32> = mono.iter().flat_map(|x| [*x, *x]).collect();
        assert!((a.feed(&mono, 1) - b.feed(&stereo, 2)).abs() < 1e-4);
    }

    #[test]
    fn the_shown_value_fades_without_reports() {
        let mut v = smooth(0.0, 0.9, 0.8);
        assert_eq!(v, 0.9);
        for _ in 0..10 {
            v = smooth(v, 0.0, 0.8);
        }
        assert!(v < 0.1 && v > 0.0, "{v}");
        assert_eq!(smooth(0.2, 0.7, 0.8), 0.7);
        assert_eq!(smooth(0.0, 3.0, 0.8), 1.0);
    }
}
