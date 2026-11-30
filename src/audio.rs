use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rodio::source::SeekError;
use rodio::{ChannelCount, Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Sample, SampleRate, Source};
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

const RING_CAPACITY: usize = 2048;
const FFT_SIZE: usize = 1024;
const BATCH_SIZE: usize = 64;

/// Shared circular buffer of mono-mixed audio samples for real-time visualization.
#[derive(Debug)]
pub struct SampleRing {
    samples: [f32; RING_CAPACITY],
    write_pos: usize,
    sample_rate: u32,
}

impl SampleRing {
    pub fn new() -> Self {
        Self {
            samples: [0.0; RING_CAPACITY],
            write_pos: 0,
            sample_rate: 44_100,
        }
    }

    pub fn push_batch(&mut self, batch: &[f32], sample_rate: u32) {
        self.sample_rate = sample_rate;
        for &s in batch {
            self.samples[self.write_pos] = s;
            self.write_pos = (self.write_pos + 1) % RING_CAPACITY;
        }
    }

    pub fn clear(&mut self) {
        self.samples.fill(0.0);
        self.write_pos = 0;
    }

    /// Copies the most recent `out.len()` samples in chronological order.
    pub fn read_latest(&self, out: &mut [f32]) -> u32 {
        let len = out.len().min(RING_CAPACITY);
        let start = (self.write_pos + RING_CAPACITY - len) % RING_CAPACITY;
        if start + len <= RING_CAPACITY {
            out[..len].copy_from_slice(&self.samples[start..start + len]);
        } else {
            let first = RING_CAPACITY - start;
            out[..first].copy_from_slice(&self.samples[start..]);
            out[first..len].copy_from_slice(&self.samples[..len - first]);
        }
        self.sample_rate
    }
}

/// Wraps a `rodio::Source` and taps mono-mixed samples into `SampleRing`
/// without allocating on the audio thread.
struct TapSource<S> {
    inner: S,
    ring: Arc<Mutex<SampleRing>>,
    channels: usize,
    sample_rate: u32,
    channel_idx: usize,
    frame_acc: f32,
    batch: [f32; BATCH_SIZE],
    batch_len: usize,
}

impl<S: Source> TapSource<S> {
    fn new(inner: S, ring: Arc<Mutex<SampleRing>>) -> Self {
        let channels = inner.channels().get().max(1) as usize;
        let sample_rate = inner.sample_rate().get();
        Self {
            inner,
            ring,
            channels,
            sample_rate,
            channel_idx: 0,
            frame_acc: 0.0,
            batch: [0.0; BATCH_SIZE],
            batch_len: 0,
        }
    }

    fn flush_batch(&mut self) {
        if self.batch_len == 0 {
            return;
        }
        if let Ok(mut guard) = self.ring.try_lock() {
            guard.push_batch(&self.batch[..self.batch_len], self.sample_rate);
        }
        self.batch_len = 0;
    }
}

impl<S: Source> Iterator for TapSource<S> {
    type Item = Sample;

    fn next(&mut self) -> Option<Self::Item> {
        if self.channel_idx == 0 {
            self.channels = self.inner.channels().get().max(1) as usize;
            self.sample_rate = self.inner.sample_rate().get();
        }
        let sample = self.inner.next()?;
        self.frame_acc += sample;
        self.channel_idx += 1;

        if self.channel_idx >= self.channels {
            let mono = self.frame_acc / self.channels as f32;
            self.frame_acc = 0.0;
            self.channel_idx = 0;

            self.batch[self.batch_len] = mono;
            self.batch_len += 1;
            if self.batch_len >= BATCH_SIZE {
                self.flush_batch();
            }
        }
        Some(sample)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<S: Source> Source for TapSource<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.frame_acc = 0.0;
        self.channel_idx = 0;
        self.batch_len = 0;
        self.inner.try_seek(pos)
    }
}

/// Real-time logarithmic-band FFT spectrum analyzer with smooth attack/decay.
pub struct SpectrumAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    scratch: Vec<Complex<f32>>,
    raw_samples: Vec<f32>,
    smoothed_bands: Vec<f32>,
}

impl SpectrumAnalyzer {
    pub fn new(initial_bands: usize) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let window = (0..FFT_SIZE)
            .map(|i| {
                let phase = 2.0 * std::f32::consts::PI * i as f32 / (FFT_SIZE - 1) as f32;
                0.5 * (1.0 - phase.cos())
            })
            .collect();

        Self {
            fft,
            window,
            scratch: vec![Complex::new(0.0, 0.0); FFT_SIZE],
            raw_samples: vec![0.0; FFT_SIZE],
            smoothed_bands: vec![0.0; initial_bands.max(1)],
        }
    }

    /// Computes normalized `[0.0, 1.0]` band levels for `band_count` frequency bars.
    pub fn update(&mut self, ring: &Arc<Mutex<SampleRing>>, band_count: usize, is_playing: bool) -> &[f32] {
        let band_count = band_count.max(1);
        if self.smoothed_bands.len() != band_count {
            self.smoothed_bands.resize(band_count, 0.0);
        }

        if !is_playing {
            for val in &mut self.smoothed_bands {
                *val *= 0.80;
                if *val < 0.01 {
                    *val = 0.0;
                }
            }
            return &self.smoothed_bands;
        }

        let sample_rate = if let Ok(guard) = ring.lock() {
            guard.read_latest(&mut self.raw_samples)
        } else {
            44_100
        };

        for (i, (&s, &w)) in self.raw_samples.iter().zip(self.window.iter()).enumerate() {
            self.scratch[i] = Complex::new(s * w, 0.0);
        }
        self.fft.process(&mut self.scratch);

        let nyquist_bins = FFT_SIZE / 2;
        let min_freq = 45.0_f32;
        let max_freq = (sample_rate as f32 * 0.45).clamp(4_000.0, 16_000.0);
        let bin_hz = sample_rate as f32 / FFT_SIZE as f32;

        for band in 0..band_count {
            let t0 = band as f32 / band_count as f32;
            let t1 = (band + 1) as f32 / band_count as f32;
            let f0 = min_freq * (max_freq / min_freq).powf(t0);
            let f1 = min_freq * (max_freq / min_freq).powf(t1);

            let b0 = ((f0 / bin_hz).floor() as usize).clamp(1, nyquist_bins - 1);
            let b1 = ((f1 / bin_hz).ceil() as usize).clamp(b0 + 1, nyquist_bins);

            let mut peak = 0.0_f32;
            for bin in b0..b1 {
                let mag = self.scratch[bin].norm() / (FFT_SIZE as f32 * 0.25);
                if mag > peak {
                    peak = mag;
                }
            }

            // Gentle perceptual tilt toward higher frequencies + log compression
            let tilt = 1.0 + t0 * 1.1;
            let db = 20.0 * (peak * tilt + 1e-6).log10();
            let target = ((db + 48.0) / 42.0).clamp(0.0, 1.0);

            let prev = self.smoothed_bands[band];
            self.smoothed_bands[band] = if target > prev {
                prev * 0.35 + target * 0.65
            } else {
                prev * 0.82 + target * 0.18
            };
        }

        &self.smoothed_bands
    }
}

/// Manages audio output stream and track playback via `rodio`.
pub struct AudioEngine {
    _sink_handle: MixerDeviceSink,
    player: Player,
    ring: Arc<Mutex<SampleRing>>,
    current_duration: Option<Duration>,
    volume: f32,
}

impl AudioEngine {
    pub fn new() -> Result<Self, String> {
        let mut sink_handle = DeviceSinkBuilder::open_default_sink()
            .map_err(|e| format!("Failed to open audio device: {e}"))?;
        sink_handle.log_on_drop(false);
        let player = Player::connect_new(sink_handle.mixer());
        let volume = 0.80;
        player.set_volume(volume);

        Ok(Self {
            _sink_handle: sink_handle,
            player,
            ring: Arc::new(Mutex::new(SampleRing::new())),
            current_duration: None,
            volume,
        })
    }

    pub fn play_file(&mut self, path: &Path, fallback_duration: Option<Duration>) -> Result<(), String> {
        let decoder = open_decoder(path)?;

        let duration = decoder.total_duration().or(fallback_duration);
        let tap = TapSource::new(decoder, Arc::clone(&self.ring));

        self.player.clear();
        if let Ok(mut guard) = self.ring.lock() {
            guard.clear();
        }
        self.player.append(tap);
        self.player.set_volume(self.volume);
        self.player.play();
        self.current_duration = duration;
        Ok(())
    }

    pub fn stop(&mut self) {
        self.player.clear();
        if let Ok(mut guard) = self.ring.lock() {
            guard.clear();
        }
        self.current_duration = None;
    }

    pub fn toggle_pause(&self) {
        if self.player.is_paused() {
            self.player.play();
        } else {
            self.player.pause();
        }
    }

    pub fn is_paused(&self) -> bool {
        self.player.is_paused()
    }

    pub fn is_playing(&self) -> bool {
        !self.player.empty() && !self.player.is_paused()
    }

    pub fn is_finished(&self) -> bool {
        self.player.empty()
    }

    pub fn position(&self) -> Duration {
        self.player.get_pos()
    }

    pub fn duration(&self) -> Option<Duration> {
        self.current_duration
    }

    pub fn seek_relative(&self, delta_secs: i64) -> Result<(), String> {
        if self.player.empty() {
            return Ok(());
        }
        let current = self.player.get_pos();
        let target = if delta_secs >= 0 {
            current.saturating_add(Duration::from_secs(delta_secs as u64))
        } else {
            current.saturating_sub(Duration::from_secs((-delta_secs) as u64))
        };

        self.seek_to(target)
    }

    pub fn seek_to(&self, target: Duration) -> Result<(), String> {
        if self.player.empty() {
            return Ok(());
        }
        let clamped = match self.current_duration {
            Some(dur) if dur > Duration::from_secs(1) => {
                target.min(dur.saturating_sub(Duration::from_millis(250)))
            }
            _ => target,
        };

        self.player
            .try_seek(clamped)
            .map_err(|e| format!("Seek not supported for this file: {e}"))
    }

    pub fn set_volume(&mut self, vol: f32) {
        self.volume = vol.clamp(0.0, 1.5);
        self.player.set_volume(self.volume);
    }

    pub fn adjust_volume(&mut self, delta: f32) {
        self.set_volume(self.volume + delta);
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn sample_ring(&self) -> Arc<Mutex<SampleRing>> {
        Arc::clone(&self.ring)
    }
}

pub fn open_decoder(path: &Path) -> Result<Decoder<BufReader<File>>, String> {
    let file = File::open(path)
        .map_err(|e| format!("Failed to open file {}: {e}", path.display()))?;
    let byte_len = file.metadata().ok().map(|m| m.len());
    let mut builder = Decoder::builder()
        .with_data(BufReader::new(file))
        .with_seekable(true)
        .with_gapless(true);
    if let Some(len) = byte_len {
        builder = builder.with_byte_len(len);
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        builder = builder.with_hint(&ext.to_ascii_lowercase());
    }
    builder
        .build()
        .map_err(|e| format!("Failed to decode {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_ring_reads_latest_in_order() {
        let mut ring = SampleRing::new();
        let data: Vec<f32> = (0..3000).map(|i| i as f32).collect();
        ring.push_batch(&data, 48_000);

        let mut out = vec![0.0; 10];
        let sr = ring.read_latest(&mut out);
        assert_eq!(sr, 48_000);
        assert_eq!(
            out,
            vec![2990.0, 2991.0, 2992.0, 2993.0, 2994.0, 2995.0, 2996.0, 2997.0, 2998.0, 2999.0]
        );
    }

    #[test]
    fn spectrum_analyzer_detects_tone_and_decays_when_paused() {
        let ring = Arc::new(Mutex::new(SampleRing::new()));
        let sine: Vec<f32> = (0..1024)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 44_100.0).sin() * 0.8)
            .collect();
        ring.lock().unwrap().push_batch(&sine, 44_100);

        let mut analyzer = SpectrumAnalyzer::new(16);
        let bars = analyzer.update(&ring, 16, true);
        assert_eq!(bars.len(), 16);
        assert!(bars.iter().any(|&v| v > 0.2), "expected active energy in spectrum");

        let peak_active = bars.iter().copied().fold(0.0_f32, f32::max);
        let paused_bars = analyzer.update(&ring, 16, false);
        let peak_paused = paused_bars.iter().copied().fold(0.0_f32, f32::max);
        assert!(peak_paused < peak_active);
    }
}
