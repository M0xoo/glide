//! What the line shows while the user talks: their voice as ribbons of light, not their words.
//! `wave.wgsl` draws them on every frame. The mic reports its level only 20 times a second, so
//! the level it draws eases from one to the next here: quick to rise, slow to fall.

use crate::theme;
use rune::{el, El, ElementShader, Live, ShaderSpec, ShaderUniforms};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(8);

/// The voice as the ribbons follow it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Voice {
    /// The level, eased: one ribbon keeps close to it, the others trail further behind.
    echo: [f32; 3],
    /// How far the voice has pushed the ribbons along: they run faster the louder it is.
    pushed: f32,
}

impl Voice {
    /// `dt` seconds on, with the mic at `level` (0 to 1).
    fn step(&mut self, level: f32, dt: f32) {
        // Speech at the desk is quiet: the root lifts it off the floor.
        let mut to = level.clamp(0.0, 1.0).sqrt();
        for (e, (rise, fall)) in self.echo.iter_mut().zip([(0.05, 0.2), (0.07, 0.24), (0.09, 0.3)]) {
            let tau = if to > *e { rise } else { fall };
            *e += (to - *e) * (1.0 - (-dt / tau).exp());
            to = *e; // Each follows the one before.
        }
        self.pushed += 5.0 * self.echo[1] * dt;
    }

    fn is_still(&self) -> bool {
        self.echo.iter().all(|e| *e < 0.004)
    }

    fn uniform(&self) -> [f32; 4] {
        [self.echo[0], self.echo[1], self.echo[2], self.pushed]
    }
}

pub struct Wave {
    /// The mic's last level (its bits), and whether the user is being heard at all.
    level: Arc<AtomicU32>,
    on: Arc<AtomicBool>,
    /// The easing is running.
    moving: Arc<AtomicBool>,
    drawn: Live<[f32; 4]>,
}

impl Default for Wave {
    fn default() -> Self {
        Self { level: Arc::default(), on: Arc::default(), moving: Arc::default(), drawn: Live::new([0.0; 4]) }
    }
}

impl Drop for Wave {
    fn drop(&mut self) {
        self.on.store(false, Relaxed);
    }
}

impl Wave {
    /// The input level now (0 to 1). `on`: the user is being heard; else the wave dies down.
    pub fn hear(&self, level: f32, on: bool) {
        self.level.store(if on { level } else { 0.0 }.to_bits(), Relaxed);
        self.on.store(on, Relaxed);
        if on && !self.moving.swap(true, Relaxed) {
            self.ease();
        }
    }

    /// Eases the level between the mic's reports until the voice is gone. Only the picture
    /// changes: the panel isn't laid out again.
    fn ease(&self) {
        let (level, on, moving, drawn) = (self.level.clone(), self.on.clone(), self.moving.clone(), self.drawn.clone());
        let run = move || {
            let (mut voice, mut last) = (Voice::default(), Instant::now());
            loop {
                std::thread::sleep(TICK);
                let now = Instant::now();
                voice.step(f32::from_bits(level.load(Relaxed)), (now - last).as_secs_f32().min(0.1));
                last = now;
                drawn.set(voice.uniform());
                if !on.load(Relaxed) && voice.is_still() {
                    moving.store(false, Relaxed);
                    // Heard again just now, before that was known: this goes on.
                    if !on.load(Relaxed) || moving.swap(true, Relaxed) {
                        return;
                    }
                }
            }
        };
        if std::thread::Builder::new().name("glide-wave".into()).spawn(run).is_err() {
            self.moving.store(false, Relaxed);
        }
    }

    /// Previews: a voice at these levels, one every 50 ms, as it stands after the last, drawn
    /// without the clock.
    pub fn pose(&self, levels: impl IntoIterator<Item = f32>) {
        let mut voice = Voice::default();
        for l in levels {
            (0..6).for_each(|_| voice.step(l, 0.05 / 6.0));
        }
        self.drawn.set(voice.uniform());
    }

    /// Previews: as it stands `t` seconds into a voice whose level is `heard`.
    pub fn pose_at(&self, t: f64, heard: impl Fn(f64) -> f32) {
        const DT: f64 = 1.0 / 120.0;
        let mut voice = Voice::default();
        (0..(t / DT) as u32).for_each(|i| voice.step(heard(f64::from(i) * DT), DT as f32));
        self.drawn.set(voice.uniform());
    }
}

/// The drawing itself, to compile before it's first needed.
pub fn shader() -> ShaderSpec {
    ShaderSpec::new(include_str!("wave.wgsl"))
}

/// The wave, as wide as the input.
pub fn view(wave: &Wave) -> El {
    let ribbons = [theme::wave_front(), theme::accent(), theme::wave_cool(), theme::wave_deep()];
    let uniforms = ribbons.into_iter().fold(ShaderUniforms::new().live_vec4(&wave.drawn), |u, c| u.color(c));
    // Without a GPU to run it: a plain line, so being heard still shows.
    let plain = el().w_full().h(2.0).radius(1.0).fill(theme::accent());
    rune::row()
        .key("wave")
        .label("Hearing you")
        .w_full()
        .h(30.0)
        .items_center()
        .child(plain)
        .shader(ElementShader::new(shader()).uniforms(uniforms).with_clock().pending(rune::ShaderPending::Hidden))
        .transition(rune::Transition::opacity())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_rises_fast_falls_slowly_and_never_jumps() {
        let mut v = Voice::default();
        let mut before = v;
        for _ in 0..25 {
            v.step(1.0, 0.008);
            assert!(v.echo[0] - before.echo[0] < 0.16, "a jump: {before:?} {v:?}");
            assert!(v.echo[0] > v.echo[1] && v.echo[1] > v.echo[2], "one after the other: {v:?}");
            before = v;
        }
        assert!(v.echo[0] > 0.95, "up within 200 ms: {v:?}");
        (0..25).for_each(|_| v.step(0.0, 0.008));
        assert!(v.echo[0] > 0.3 && !v.is_still(), "still dying down after 200 ms: {v:?}");
        (0..500).for_each(|_| v.step(0.0, 0.008));
        assert!(v.is_still());
    }

    #[test]
    fn it_stops_working_once_the_voice_is_gone_and_starts_again() {
        let w = Wave::default();
        for _ in 0..2 {
            w.hear(0.01, true);
            std::thread::sleep(Duration::from_millis(60));
            assert!(w.moving.load(Relaxed) && w.drawn.get()[0] > 0.0);
            w.hear(0.0, false);
            let end = Instant::now() + Duration::from_secs(8);
            while w.moving.load(Relaxed) {
                assert!(Instant::now() < end, "still running");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}
