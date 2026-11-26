//! Audio emulation

/// Audio channel state
pub struct AudioChannel {
    /// Frequency in Hz
    pub frequency: u16,
    /// Duration remaining in samples
    pub duration: u32,
    /// Current phase (0.0 to 1.0)
    phase: f32,
    /// Whether channel is active
    pub active: bool,
}

/// Audio system
pub struct Audio {
    /// Sample rate
    sample_rate: u32,
    /// Tone channel
    tone: AudioChannel,
    /// Output buffer
    buffer: Vec<f32>,
}

impl Audio {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            tone: AudioChannel {
                frequency: 0,
                duration: 0,
                phase: 0.0,
                active: false,
            },
            buffer: Vec::new(),
        }
    }

    /// Play a tone
    pub fn play_tone(&mut self, freq: u16, duration_ms: u16) {
        self.tone.frequency = freq;
        self.tone.duration = (self.sample_rate * duration_ms as u32) / 1000;
        self.tone.phase = 0.0;
        self.tone.active = true;
    }

    /// Stop all sound
    pub fn stop(&mut self) {
        self.tone.active = false;
        self.tone.duration = 0;
    }

    /// Whether the tone channel currently has non-silent samples to emit.
    #[inline]
    pub fn is_active(&self) -> bool {
        self.tone.active && self.tone.duration > 0
    }

    /// Generate audio samples
    pub fn mix_samples(&mut self, buf: &mut [f32]) {
        if !self.is_active() {
            buf.fill(0.0);
            return;
        }
        let step = self.tone.frequency as f32 / self.sample_rate as f32;
        for sample in buf.iter_mut() {
            if self.tone.active && self.tone.duration > 0 {
                // Generate square wave
                *sample = if self.tone.phase < 0.5 { 0.3 } else { -0.3 };

                // Advance phase
                self.tone.phase += step;
                if self.tone.phase >= 1.0 {
                    self.tone.phase -= 1.0;
                }

                // Decrease duration
                self.tone.duration -= 1;
                if self.tone.duration == 0 {
                    self.tone.active = false;
                }
            } else {
                *sample = 0.0;
            }
        }
    }

    /// Generate interleaved stereo signed 16-bit PCM directly into `out`.
    ///
    /// Returns `false` immediately without touching `out` when the channel is
    /// silent, so frontends can skip mixing, copying and locking on silent
    /// frames.
    pub fn mix_samples_i16_stereo(&mut self, out: &mut [i16]) -> bool {
        if !self.is_active() {
            return false;
        }
        // Matches 0.3 * 32767.0 (~9830) from the f32 square wave.
        const AMP: i16 = 9830;
        let step = self.tone.frequency as f32 / self.sample_rate as f32;
        for pair in out.chunks_exact_mut(2) {
            if self.tone.active && self.tone.duration > 0 {
                let v = if self.tone.phase < 0.5 { AMP } else { -AMP };
                pair[0] = v;
                pair[1] = v;

                self.tone.phase += step;
                if self.tone.phase >= 1.0 {
                    self.tone.phase -= 1.0;
                }

                self.tone.duration -= 1;
                if self.tone.duration == 0 {
                    self.tone.active = false;
                }
            } else {
                pair[0] = 0;
                pair[1] = 0;
            }
        }
        true
    }

    /// Get the output buffer
    pub fn buffer(&self) -> &[f32] {
        &self.buffer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i16_stereo_skips_silence_and_matches_f32_polarity() {
        let mut a_f32 = Audio::new(44100);
        let mut a_i16 = Audio::new(44100);
        let mut pcm = [123i16; 64];
        assert!(!a_i16.mix_samples_i16_stereo(&mut pcm));
        assert!(pcm.iter().all(|&s| s == 123), "silent path must not touch output");

        a_f32.play_tone(1000, 1);
        a_i16.play_tone(1000, 1);
        let mut mono = [0f32; 128];
        let mut stereo = [0i16; 256];
        a_f32.mix_samples(&mut mono);
        assert!(a_i16.mix_samples_i16_stereo(&mut stereo));
        for (i, &f) in mono.iter().enumerate() {
            let expected = if f > 0.0 { 9830 } else if f < 0.0 { -9830 } else { 0 };
            assert_eq!(stereo[i * 2], expected, "L mismatch at {i}");
            assert_eq!(stereo[i * 2 + 1], expected, "R mismatch at {i}");
        }
        assert!(!a_i16.is_active(), "tone duration should finish together");
    }
}
