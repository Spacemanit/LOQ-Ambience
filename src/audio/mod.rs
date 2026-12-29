use rustfft::{num_complex::Complex, FftPlanner};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const NUM_BANDS: usize = 32;
const SAMPLE_RATE: f32 = 44100.0;
const FFT_SIZE: usize = 2048;
const CHUNK_SAMPLES: usize = 1024;

#[derive(Debug, Clone)]
pub struct AudioState {
    pub bars: Vec<f32>,
    pub peaks: Vec<f32>,
    pub active: bool,
    pub status: String,
}

impl Default for AudioState {
    fn default() -> Self {
        Self {
            bars: vec![0.0; NUM_BANDS],
            peaks: vec![0.0; NUM_BANDS],
            active: false,
            status: "Idle".to_string(),
        }
    }
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

type Bands = [f32; NUM_BANDS];
type Spectrum = (Bands, Bands, bool);

#[derive(Default)]
struct Capture {
    running: AtomicBool,
    state: Mutex<AudioState>,
    #[cfg(target_os = "linux")]
    child_pid: Arc<std::sync::atomic::AtomicI32>,
}

impl Capture {
    fn running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    fn publish(&self, (bars, peaks, active): Spectrum) {
        let mut state = self.state.lock().unwrap();
        state.bars.copy_from_slice(&bars);
        state.peaks.copy_from_slice(&peaks);
        state.active = active;
    }

    fn status(&self, status: String) {
        *self.state.lock().unwrap() = AudioState {
            status,
            ..Default::default()
        };
    }

    fn retry_delay(&self) {
        for _ in 0..10 {
            if !self.running() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

#[derive(Default)]
pub struct AudioAnalyzer {
    capture: Arc<Capture>,
    handle: Option<JoinHandle<()>>,
}

impl AudioAnalyzer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self) -> bool {
        self.capture.running()
    }

    pub fn start(&mut self) {
        if self.is_running() {
            return;
        }
        let capture = self.capture.clone();
        capture.running.store(true, Ordering::Relaxed);
        self.handle = Some(thread::spawn(move || {
            #[cfg(target_os = "linux")]
            linux::run(&capture);
            #[cfg(windows)]
            windows::run(&capture);
            capture.running.store(false, Ordering::Relaxed);
        }));
    }

    pub fn stop(&mut self) {
        self.capture.running.store(false, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            #[cfg(target_os = "linux")]
            linux::interrupt(&self.capture);
            let _ = handle.join();
            *self.capture.state.lock().unwrap() = AudioState::default();
        }
    }

    pub fn snapshot(&self) -> AudioState {
        self.capture.state.lock().unwrap().clone()
    }
}

impl Drop for AudioAnalyzer {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) struct SpectrumProcessor {
    fft: Arc<dyn rustfft::Fft<f32>>,
    window: Vec<f32>,
    spans: [(usize, usize); NUM_BANDS],
    tilt: Bands,
    ring: Vec<f32>,
    smooth: Bands,
    peaks: Bands,
    peak_gain: f32,
    fft_buf: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
}

impl SpectrumProcessor {
    fn new() -> Self {
        let fft = FftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        let window = (0..FFT_SIZE)
            .map(|i| 0.5 * (1.0 - (std::f32::consts::TAU * i as f32 / (FFT_SIZE - 1) as f32).cos()))
            .collect();
        let edge = |i: usize| {
            45.0 * (14000.0_f32 / 45.0).powf(i as f32 / NUM_BANDS as f32) * FFT_SIZE as f32
                / SAMPLE_RATE
        };
        Self {
            scratch: vec![Complex::default(); fft.get_inplace_scratch_len()],
            fft,
            window,
            spans: std::array::from_fn(|i| (edge(i).floor() as usize, edge(i + 1).ceil() as usize)),
            tilt: std::array::from_fn(|i| 1.0 + 2.4 * i as f32 / (NUM_BANDS - 1) as f32),
            ring: vec![0.0; FFT_SIZE],
            smooth: [0.0; NUM_BANDS],
            peaks: [0.0; NUM_BANDS],
            peak_gain: 0.10,
            fft_buf: vec![Complex::default(); FFT_SIZE],
        }
    }

    pub fn push_samples(&mut self, samples: &[f32]) -> Spectrum {
        let n = samples.len().min(FFT_SIZE);
        self.ring.copy_within(n.., 0);
        self.ring[FFT_SIZE - n..].copy_from_slice(&samples[samples.len() - n..]);
        for ((bin, sample), window) in self.fft_buf.iter_mut().zip(&self.ring).zip(&self.window) {
            *bin = Complex::new(sample * window, 0.0);
        }
        self.fft
            .process_with_scratch(&mut self.fft_buf, &mut self.scratch);
        let mags: Bands = std::array::from_fn(|i| {
            let (a, b) = self.spans[i];
            let max = self.fft_buf[a..b]
                .iter()
                .map(|bin| bin.norm())
                .fold(0.0, f32::max);
            (max * self.tilt[i] / FFT_SIZE as f32).sqrt()
        });
        self.peak_gain = mags
            .iter()
            .copied()
            .fold((self.peak_gain * 0.996).max(0.10), f32::max);
        for ((bar, peak), mag) in self.smooth.iter_mut().zip(&mut self.peaks).zip(mags) {
            let norm = mag / self.peak_gain;
            *bar = if norm > *bar {
                norm * 0.78 + *bar * 0.22
            } else {
                *bar * 0.84 + norm * 0.16
            };
            *peak = (*peak - 0.014).max(*bar);
        }
        self.frame()
    }

    pub fn decay_silence(&mut self) -> Spectrum {
        for (bar, peak) in self.smooth.iter_mut().zip(&mut self.peaks) {
            *bar *= 0.84;
            *peak = (*peak - 0.014).max(0.0);
        }
        self.frame()
    }

    fn frame(&self) -> Spectrum {
        (
            self.smooth,
            self.peaks,
            self.smooth.iter().sum::<f32>() > 0.02 * NUM_BANDS as f32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_inactive() {
        let zeros = [0.0; NUM_BANDS];
        assert_eq!(
            SpectrumProcessor::new().push_samples(&[0.0; CHUNK_SAMPLES]),
            (zeros, zeros, false)
        );
    }

    #[test]
    fn tone_activates_expected_band_and_decays_without_packets() {
        let mut processor = SpectrumProcessor::new();
        let tone: Vec<_> = (0..FFT_SIZE)
            .map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / SAMPLE_RATE).sin())
            .collect();
        let (bars, peaks, active) = processor.push_samples(&tone);
        assert!(active && bars[12] > 0.7);
        let (next, held, _) = processor.decay_silence();
        assert_eq!(next[12], bars[12] * 0.84);
        assert_eq!(held[12], peaks[12] - 0.014);
        for _ in 0..100 {
            processor.decay_silence();
        }
        let (_, peaks, active) = processor.decay_silence();
        assert!(!active);
        assert_eq!(peaks, [0.0; NUM_BANDS]);
    }
}
