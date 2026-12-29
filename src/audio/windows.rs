use super::{Capture, SpectrumProcessor, CHUNK_SAMPLES};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WasapiError, WaveFormat};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

pub(super) fn run(capture: &Capture) {
    // SAFETY: Initialize COM MTA for WASAPI on this dedicated capture thread.
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    while capture.running() {
        if let Err(error) = stream(capture) {
            capture.status(format!("WASAPI: {error}, retrying"));
            capture.retry_delay();
        }
    }
    if initialized {
        // SAFETY: Balance this thread's successful COM initialization after dropping clients.
        unsafe { CoUninitialize() };
    }
}

fn stream(capture: &Capture) -> Result<(), WasapiError> {
    let enumerator = DeviceEnumerator::new()?;
    let device = enumerator.get_default_device(Direction::Render)?;
    let device_id = device.get_id().unwrap_or_default();
    let name = device
        .get_friendlyname()
        .unwrap_or_else(|_| "Default Output".into());
    let mut client = device.get_iaudioclient()?;
    let desired = WaveFormat::new(32, 32, SampleType::Float, 44100, 1, None);
    let mode = StreamMode::PollingShared {
        autoconvert: true,
        buffer_duration_hns: 200_000,
    };
    client.initialize_client(&desired, Direction::Capture, mode, None)?;
    let reader = client.get_audiocaptureclient()?;
    let mut processor = SpectrumProcessor::new();
    let mut queue = VecDeque::new();
    let mut last_check = Instant::now();
    client.start_stream()?;
    capture.status(format!("Live (WASAPI: {name})"));
    let result = (|| {
        while capture.running() {
            let mut received = false;
            while capture.running() && reader.get_next_packet_size()?.unwrap_or(0) > 0 {
                reader.read_from_device_to_deque(&mut queue)?;
                received = true;
                while queue.len() >= CHUNK_SAMPLES * 4 {
                    let mut bytes = queue.drain(..CHUNK_SAMPLES * 4);
                    let samples: [f32; CHUNK_SAMPLES] = std::array::from_fn(|_| {
                        f32::from_le_bytes(std::array::from_fn(|_| bytes.next().unwrap()))
                    });
                    capture.publish(processor.push_samples(&samples));
                }
            }
            if !received {
                std::thread::sleep(Duration::from_millis(15));
                capture.publish(processor.decay_silence());
            }
            if last_check.elapsed() >= Duration::from_secs(2) {
                if enumerator.get_default_device(Direction::Render)?.get_id()? != device_id {
                    break;
                }
                last_check = Instant::now();
            }
        }
        Ok(())
    })();
    result.and(client.stop_stream())
}
