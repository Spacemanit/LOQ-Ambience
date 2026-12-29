use crate::color::Rgb;
use crate::config::{CaptureRegion, LampPos};
use anyhow::{anyhow, bail, Result};
use std::ffi::CString;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};

#[derive(Debug, Clone)]
pub struct ScreenSample {
    pub zone_colors: Vec<Rgb>,
    pub screen_strip: Vec<Rgb>,
}

struct ShmBuffer {
    _fd: OwnedFd,
    ptr: *mut u8,
    size: usize,
    width: u32,
    height: u32,
    stride: u32,
    format: wl_shm::Format,
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
}

impl ShmBuffer {
    fn create(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<WaylandState>,
        width: u32,
        height: u32,
        stride: u32,
        format: wl_shm::Format,
    ) -> Result<Self> {
        let size = (stride as usize).saturating_mul(height as usize);
        if size == 0 {
            bail!("Invalid zero-sized Wayland screencopy buffer");
        }

        let name = CString::new("loq-ambience-shm").unwrap();
        let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if raw_fd < 0 {
            bail!("memfd_create failed: {}", std::io::Error::last_os_error());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };

        let rc = unsafe { libc::ftruncate(raw_fd, size as libc::off_t) };
        if rc < 0 {
            bail!("ftruncate failed: {}", std::io::Error::last_os_error());
        }

        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                raw_fd,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            bail!("mmap failed: {}", std::io::Error::last_os_error());
        }

        let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            format,
            qh,
            (),
        );

        Ok(Self {
            _fd: fd,
            ptr: ptr as *mut u8,
            size,
            width,
            height,
            stride,
            format,
            pool,
            buffer,
        })
    }

    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.size) }
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
        unsafe {
            libc::munmap(self.ptr as *mut libc::c_void, self.size);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PendingFormat {
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FramePhase {
    Idle,
    WaitingBuffer,
    BufferReady,
    Copied,
    Failed,
}

struct WaylandState {
    shm: Option<wl_shm::WlShm>,
    outputs: Vec<wl_output::WlOutput>,
    screencopy: Option<ZwlrScreencopyManagerV1>,
    pending_format: Option<PendingFormat>,
    y_invert: bool,
    phase: FramePhase,
}

impl WaylandState {
    fn new() -> Self {
        Self {
            shm: None,
            outputs: Vec::new(),
            screencopy: None,
            pending_format: None,
            y_invert: false,
            phase: FramePhase::Idle,
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_shm" => {
                    state.shm = Some(registry.bind::<wl_shm::WlShm, _, _>(name, 1, qh, ()));
                }
                "wl_output" => {
                    let out = registry.bind::<wl_output::WlOutput, _, _>(
                        name,
                        version.min(4),
                        qh,
                        (),
                    );
                    state.outputs.push(out);
                }
                "zwlr_screencopy_manager_v1" => {
                    state.screencopy = Some(registry.bind::<ZwlrScreencopyManagerV1, _, _>(
                        name,
                        version.min(3),
                        qh,
                        (),
                    ));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_shm::WlShm, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_output::WlOutput,
        _: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &ZwlrScreencopyManagerV1,
        _: zwlr_screencopy_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        frame: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                if let WEnum::Value(fmt) = format {
                    // Prefer standard 32-bit RGB/BGR formats
                    let acceptable = matches!(
                        fmt,
                        wl_shm::Format::Xrgb8888
                            | wl_shm::Format::Argb8888
                            | wl_shm::Format::Xbgr8888
                            | wl_shm::Format::Abgr8888
                            | wl_shm::Format::Rgb888
                            | wl_shm::Format::Bgr888
                    );
                    if acceptable || state.pending_format.is_none() {
                        state.pending_format = Some(PendingFormat {
                            format: fmt,
                            width,
                            height,
                            stride,
                        });
                    }
                    if frame.version() < 3 {
                        state.phase = FramePhase::BufferReady;
                    }
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                state.phase = FramePhase::BufferReady;
            }
            zwlr_screencopy_frame_v1::Event::Flags { flags } => {
                if let WEnum::Value(f) = flags {
                    state.y_invert = f.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
                }
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                state.phase = FramePhase::Copied;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                state.phase = FramePhase::Failed;
            }
            _ => {}
        }
    }
}

pub struct ScreenCapturer {
    _conn: Connection,
    queue: EventQueue<WaylandState>,
    state: WaylandState,
    shm_buf: Option<ShmBuffer>,
}

impl ScreenCapturer {
    pub fn connect() -> Result<Self> {
        let conn = Connection::connect_to_env()
            .map_err(|e| anyhow!("Wayland connection failed (is a Wayland compositor running?): {e}"))?;
        let mut queue = conn.new_event_queue::<WaylandState>();
        let qh = queue.handle();
        let display = conn.display();
        let _registry = display.get_registry(&qh, ());

        let mut state = WaylandState::new();
        queue
            .roundtrip(&mut state)
            .map_err(|e| anyhow!("Wayland registry roundtrip failed: {e}"))?;
        queue
            .roundtrip(&mut state)
            .map_err(|e| anyhow!("Wayland globals roundtrip failed: {e}"))?;

        if state.shm.is_none() {
            bail!("Wayland compositor does not expose wl_shm");
        }
        if state.screencopy.is_none() {
            bail!("Wayland compositor does not expose zwlr_screencopy_manager_v1");
        }
        if state.outputs.is_empty() {
            bail!("No Wayland wl_output found");
        }

        Ok(Self {
            _conn: conn,
            queue,
            state,
            shm_buf: None,
        })
    }

    pub fn capture_zones(
        &mut self,
        lamps: &[LampPos],
        region: CaptureRegion,
    ) -> Result<ScreenSample> {
        let qh = self.queue.handle();
        let sc = self
            .state
            .screencopy
            .as_ref()
            .ok_or_else(|| anyhow!("Missing screencopy manager"))?
            .clone();
        let output = self
            .state
            .outputs
            .first()
            .ok_or_else(|| anyhow!("No Wayland output"))?
            .clone();

        self.state.pending_format = None;
        self.state.y_invert = false;
        self.state.phase = FramePhase::WaitingBuffer;

        let frame = sc.capture_output(0, &output, &qh, ());

        while self.state.phase == FramePhase::WaitingBuffer {
            self.queue
                .blocking_dispatch(&mut self.state)
                .map_err(|e| anyhow!("Wayland dispatch error (buffer): {e}"))?;
        }

        if self.state.phase == FramePhase::Failed {
            frame.destroy();
            bail!("Compositor rejected screencopy frame");
        }

        let fmt = self
            .state
            .pending_format
            .ok_or_else(|| anyhow!("Compositor sent no supported SHM format"))?;

        let need_alloc = match &self.shm_buf {
            Some(b) => {
                b.width != fmt.width
                    || b.height != fmt.height
                    || b.stride != fmt.stride
                    || b.format != fmt.format
            }
            None => true,
        };

        if need_alloc {
            let shm = self
                .state
                .shm
                .as_ref()
                .ok_or_else(|| anyhow!("Missing wl_shm"))?;
            self.shm_buf = Some(ShmBuffer::create(
                shm,
                &qh,
                fmt.width,
                fmt.height,
                fmt.stride,
                fmt.format,
            )?);
        }

        let buf = self.shm_buf.as_ref().unwrap();
        frame.copy(&buf.buffer);

        while self.state.phase == FramePhase::BufferReady {
            self.queue
                .blocking_dispatch(&mut self.state)
                .map_err(|e| anyhow!("Wayland dispatch error (copy): {e}"))?;
        }

        let copied = self.state.phase == FramePhase::Copied;
        frame.destroy();

        if !copied {
            bail!("Screencopy copy failed");
        }

        let buf = self.shm_buf.as_ref().unwrap();
        let data = buf.as_slice();
        let y_invert = self.state.y_invert;

        let zone_colors = sample_zones(
            data,
            buf.width as usize,
            buf.height as usize,
            buf.stride as usize,
            buf.format,
            y_invert,
            lamps,
            region,
        );

        let screen_strip = sample_strip(
            data,
            buf.width as usize,
            buf.height as usize,
            buf.stride as usize,
            buf.format,
            y_invert,
            16,
            region,
        );

        Ok(ScreenSample {
            zone_colors,
            screen_strip,
        })
    }
}

#[inline]
fn decode_pixel(data: &[u8], off: usize, format: wl_shm::Format) -> (u8, u8, u8) {
    match format {
        // Little-endian XRGB8888 / ARGB8888 in memory: [B, G, R, X/A]
        wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888 => {
            (data[off + 2], data[off + 1], data[off])
        }
        // Little-endian XBGR8888 / ABGR8888 in memory: [R, G, B, X/A]
        wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888 => {
            (data[off], data[off + 1], data[off + 2])
        }
        wl_shm::Format::Rgb888 => (data[off], data[off + 1], data[off + 2]),
        wl_shm::Format::Bgr888 => (data[off + 2], data[off + 1], data[off]),
        _ => (data[off + 2], data[off + 1], data[off]),
    }
}

#[inline]
fn bytes_per_pixel(format: wl_shm::Format) -> usize {
    match format {
        wl_shm::Format::Rgb888 | wl_shm::Format::Bgr888 => 3,
        _ => 4,
    }
}

fn sample_rect(
    data: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    format: wl_shm::Format,
    y_invert: bool,
    x0_f: f32,
    y0_f: f32,
    x1_f: f32,
    y1_f: f32,
) -> Rgb {
    if width == 0 || height == 0 {
        return Rgb::BLACK;
    }
    let bpp = bytes_per_pixel(format);
    let x0 = (x0_f.clamp(0.0, 1.0) * width as f32) as usize;
    let x1 = ((x1_f.clamp(0.0, 1.0) * width as f32).ceil() as usize).clamp(x0 + 1, width);
    let y0 = (y0_f.clamp(0.0, 1.0) * height as f32) as usize;
    let y1 = ((y1_f.clamp(0.0, 1.0) * height as f32).ceil() as usize).clamp(y0 + 1, height);

    // Stride to sample ~24x16 grid per zone -> blazing fast (<0.5ms total for 24 zones)
    let step_x = ((x1 - x0) / 14).max(1);
    let step_y = ((y1 - y0) / 10).max(1);

    let mut r_sum = 0.0f64;
    let mut g_sum = 0.0f64;
    let mut b_sum = 0.0f64;
    let mut w_sum = 0.0f64;

    let mut y = y0;
    while y < y1 {
        let src_y = if y_invert { height - 1 - y } else { y };
        let row_off = src_y * stride;
        let mut x = x0;
        while x < x1 {
            let off = row_off + x * bpp;
            if off + bpp <= data.len() {
                let (r, g, b) = decode_pixel(data, off, format);
                // Slight chromatic weight so colorful accents aren't drowned out by dark app backgrounds
                let max_c = r.max(g).max(b) as f64;
                let min_c = r.min(g).min(b) as f64;
                let chroma = (max_c - min_c) / 255.0;
                let weight = 0.45 + 1.35 * chroma;
                r_sum += r as f64 * weight;
                g_sum += g as f64 * weight;
                b_sum += b as f64 * weight;
                w_sum += weight;
            }
            x += step_x;
        }
        y += step_y;
    }

    if w_sum <= 1e-6 {
        return Rgb::BLACK;
    }

    Rgb::new(
        (r_sum / w_sum).round().clamp(0.0, 255.0) as u8,
        (g_sum / w_sum).round().clamp(0.0, 255.0) as u8,
        (b_sum / w_sum).round().clamp(0.0, 255.0) as u8,
    )
}

fn is_single_row_layout(lamps: &[LampPos]) -> bool {
    if lamps.is_empty() {
        return false;
    }
    let min_y = lamps.iter().map(|l| l.ny).fold(f32::INFINITY, f32::min);
    let max_y = lamps.iter().map(|l| l.ny).fold(f32::NEG_INFINITY, f32::max);
    (max_y - min_y) < 0.05
}

fn map_region(
    nx: f32,
    ny: f32,
    region: CaptureRegion,
    single_row: bool,
    zone_count: usize,
) -> (f32, f32, f32, f32) {
    // Adapt horizontal & vertical sampling windows so 4-zone (1-row) keyboards sample
    // full vertical screen slices while 24-zone (6x4) keyboards keep exact grid cells.
    let half_w = if single_row && zone_count > 0 {
        (0.55 / zone_count as f32).clamp(0.095, 0.20)
    } else {
        0.095
    };
    let half_h = if single_row { 0.45 } else { 0.14 };

    match region {
        CaptureRegion::Full => (
            (nx - half_w).max(0.0),
            (ny - half_h).max(0.0),
            (nx + half_w).min(1.0),
            (ny + half_h).min(1.0),
        ),
        CaptureRegion::Bottom => {
            if single_row {
                (
                    (nx - half_w).max(0.0),
                    0.58,
                    (nx + half_w).min(1.0),
                    1.0,
                )
            } else {
                // Map keyboard Y (0..1) into bottom 42% of screen (0.58..1.0)
                let sy = 0.58 + ny * 0.42;
                (
                    (nx - half_w).max(0.0),
                    (sy - 0.09).max(0.55),
                    (nx + half_w).min(1.0),
                    (sy + 0.09).min(1.0),
                )
            }
        }
        CaptureRegion::Center => {
            if single_row {
                let sx = 0.20 + nx * 0.60;
                let hw = (half_w * 0.65).clamp(0.08, 0.14);
                (
                    (sx - hw).max(0.15),
                    0.20,
                    (sx + hw).min(0.85),
                    0.80,
                )
            } else {
                let sx = 0.20 + nx * 0.60;
                let sy = 0.20 + ny * 0.60;
                (
                    (sx - 0.08).max(0.15),
                    (sy - 0.10).max(0.15),
                    (sx + 0.08).min(0.85),
                    (sy + 0.10).min(0.85),
                )
            }
        }
        CaptureRegion::Edges => {
            if single_row {
                if nx < 0.25 {
                    (0.0, 0.10, 0.16, 0.90)
                } else if nx > 0.75 {
                    (0.84, 0.10, 1.0, 0.90)
                } else if nx < 0.5 {
                    (0.18, 0.0, 0.52, 0.16)
                } else {
                    (0.48, 0.84, 0.82, 1.0)
                }
            } else {
                // Push sampling toward outer screen edges (true Ambilight glow)
                let sx = if nx < 0.25 {
                    nx * 0.6
                } else if nx > 0.75 {
                    0.85 + (nx - 0.75) * 0.6
                } else {
                    nx
                };
                let sy: f32 = if ny < 0.5 { 0.08 } else { 0.90 };
                (
                    (sx - 0.08).max(0.0),
                    (sy - 0.08).max(0.0),
                    (sx + 0.08).min(1.0),
                    (sy + 0.08).min(1.0),
                )
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn sample_zones(
    data: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    format: wl_shm::Format,
    y_invert: bool,
    lamps: &[LampPos],
    region: CaptureRegion,
) -> Vec<Rgb> {
    let single_row = is_single_row_layout(lamps);
    let zone_count = lamps.len();
    lamps
        .iter()
        .map(|lamp| {
            let (x0, y0, x1, y1) = map_region(lamp.nx, lamp.ny, region, single_row, zone_count);
            sample_rect(data, width, height, stride, format, y_invert, x0, y0, x1, y1)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn sample_strip(
    data: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    format: wl_shm::Format,
    y_invert: bool,
    cols: usize,
    region: CaptureRegion,
) -> Vec<Rgb> {
    let (y0, y1) = match region {
        CaptureRegion::Bottom => (0.60, 1.0),
        CaptureRegion::Center => (0.25, 0.75),
        _ => (0.05, 0.95),
    };
    (0..cols)
        .map(|c| {
            let x0 = c as f32 / cols as f32;
            let x1 = (c + 1) as f32 / cols as f32;
            sample_rect(data, width, height, stride, format, y_invert, x0, y0, x1, y1)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hid::{default_24_zone_layout, default_4_zone_layout};

    #[test]
    fn single_row_detection_distinguishes_4_zone_and_24_zone() {
        let z4 = default_4_zone_layout();
        let z24 = default_24_zone_layout();
        assert!(is_single_row_layout(&z4));
        assert!(!is_single_row_layout(&z24));
    }

    #[test]
    fn full_region_covers_screen_height_for_4_zone() {
        let z4 = default_4_zone_layout();
        let (x0, y0, x1, y1) = map_region(z4[0].nx, z4[0].ny, CaptureRegion::Full, true, z4.len());
        assert!(x0 < x1);
        assert!(y0 <= 0.06 && y1 >= 0.94);
    }

    #[test]
    fn multi_row_24_zone_preserves_original_cell_windows() {
        let z24 = default_24_zone_layout();
        let (x0, y0, x1, y1) = map_region(z24[0].nx, z24[0].ny, CaptureRegion::Full, false, z24.len());
        assert!(x0 < x1);
        assert!(y0 < y1);
        assert!((y1 - y0) < 0.35);
    }
}
