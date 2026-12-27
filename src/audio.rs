use rustfft::{num_complex::Complex, FftPlanner};
use std::io::Read;
use std::process::{Command, Stdio};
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

pub struct AudioAnalyzer {
    running: Arc<AtomicBool>,
    state: Arc<Mutex<AudioState>>,
    handle: Option<JoinHandle<()>>,
}

impl AudioAnalyzer {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            state: Arc::new(Mutex::new(AudioState::default())),
            handle: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn start(&mut self) {
        if self.is_running() {
            return;
        }
        self.running.store(true, Ordering::Relaxed);
        let running = self.running.clone();
        let state = self.state.clone();

        self.handle = Some(thread::spawn(move || {
            run_audio_loop(running, state);
        }));
    }

    pub fn stop(&mut self) {
        if !self.is_running() {
            return;
        }
        self.running.store(false, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        if let Ok(mut s) = self.state.lock() {
            *s = AudioState::default();
        }
    }

    pub fn snapshot(&self) -> AudioState {
        self.state
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }
}

impl Drop for AudioAnalyzer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn default_monitor_source() -> String {
    if let Ok(out) = Command::new("pactl")
        .arg("get-default-sink")
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() {
            let sink = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !sink.is_empty() {
                return format!("{sink}.monitor");
            }
        }
    }
    "@DEFAULT_MONITOR@".to_string()
}

fn run_audio_loop(running: Arc<AtomicBool>, state: Arc<Mutex<AudioState>>) {
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT_SIZE);

    // Hann window
    let window: Vec<f32> = (0..FFT_SIZE)
        .map(|i| 0.5 * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / (FFT_SIZE - 1) as f32).cos()))
        .collect();

    // Logarithmic frequency bin spans (45 Hz .. 14000 Hz)
    let f_min = 45.0_f32.log10();
    let f_max = 14000.0_f32.log10();
    let bin_hz = SAMPLE_RATE / FFT_SIZE as f32;
    let mut spans = Vec::with_capacity(NUM_BANDS);
    for i in 0..NUM_BANDS {
        let f0 = 10.0_f32.powf(f_min + (f_max - f_min) * (i as f32 / NUM_BANDS as f32));
        let f1 = 10.0_f32.powf(f_min + (f_max - f_min) * ((i + 1) as f32 / NUM_BANDS as f32));
        let a = ((f0 / bin_hz).floor() as usize).clamp(1, FFT_SIZE / 2 - 1);
        let b = ((f1 / bin_hz).ceil() as usize).clamp(a + 1, FFT_SIZE / 2);
        spans.push((a, b));
    }

    let tilt: Vec<f32> = (0..NUM_BANDS)
        .map(|i| 1.0 + 2.4 * (i as f32 / (NUM_BANDS - 1) as f32))
        .collect();

    let mut ring = vec![0.0_f32; FFT_SIZE];
    let mut smooth = vec![0.0_f32; NUM_BANDS];
    let mut peaks = vec![0.0_f32; NUM_BANDS];
    let mut peak_gain = 0.08_f32;
    let mut raw_bytes = vec![0u8; CHUNK_SAMPLES * 2];
    let mut fft_buf = vec![Complex::new(0.0_f32, 0.0); FFT_SIZE];

    while running.load(Ordering::Relaxed) {
        let device = default_monitor_source();
        let child = Command::new("parec")
            .args([
                "--device",
                &device,
                "--format=s16le",
                "--rate=44100",
                "--channels=1",
                "--latency-msec=20",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();

        let mut proc = match child {
            Ok(p) => {
                if let Ok(mut s) = state.lock() {
                    s.status = format!("Live ({device})");
                }
                p
            }
            Err(e) => {
                if let Ok(mut s) = state.lock() {
                    s.status = format!("parec unavailable: {e}");
                    s.active = false;
                }
                thread::sleep(Duration::from_secs(1));
                continue;
            }
        };

        let Some(mut stdout) = proc.stdout.take() else {
            let _ = proc.kill();
            let _ = proc.wait();
            thread::sleep(Duration::from_millis(500));
            continue;
        };

        while running.load(Ordering::Relaxed) {
            if stdout.read_exact(&mut raw_bytes).is_err() {
                break;
            }

            ring.copy_within(CHUNK_SAMPLES..FFT_SIZE, 0);
            for i in 0..CHUNK_SAMPLES {
                let sample = i16::from_le_bytes([raw_bytes[i * 2], raw_bytes[i * 2 + 1]]);
                ring[FFT_SIZE - CHUNK_SAMPLES + i] = sample as f32 / 32768.0;
            }

            for i in 0..FFT_SIZE {
                fft_buf[i] = Complex::new(ring[i] * window[i], 0.0);
            }
            fft.process(&mut fft_buf);

            let mut max_band = 0.0_f32;
            let mut mags = [0.0_f32; NUM_BANDS];
            for (i, &(a, b)) in spans.iter().enumerate() {
                let mut m = 0.0_f32;
                for bin in &fft_buf[a..b] {
                    let v = bin.norm() / FFT_SIZE as f32;
                    if v > m {
                        m = v;
                    }
                }
                let val = (m * tilt[i]).sqrt();
                mags[i] = val;
                if val > max_band {
                    max_band = val;
                }
            }

            peak_gain = (peak_gain * 0.996).max(max_band).max(0.10);
            let mut energy = 0.0_f32;
            for i in 0..NUM_BANDS {
                let norm = (mags[i] / peak_gain).clamp(0.0, 1.0);
                if norm > smooth[i] {
                    smooth[i] = norm * 0.78 + smooth[i] * 0.22;
                } else {
                    smooth[i] = smooth[i] * 0.84 + norm * 0.16;
                }
                if smooth[i] > peaks[i] {
                    peaks[i] = smooth[i];
                } else {
                    peaks[i] = (peaks[i] - 0.014).max(0.0);
                }
                energy += smooth[i];
            }
            energy /= NUM_BANDS as f32;

            if let Ok(mut s) = state.lock() {
                s.bars.copy_from_slice(&smooth);
                s.peaks.copy_from_slice(&peaks);
                s.active = energy > 0.02;
            }
        }

        let _ = proc.kill();
        let _ = proc.wait();
        if running.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(300));
        }
    }
}
