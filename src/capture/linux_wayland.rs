use super::{FrameBuffer, PixelFormat, ScreenSample};
use crate::config::{CaptureRegion, LampPos};
use anyhow::{anyhow, bail, Result};
use std::ffi::CString;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};
use wayland_client::protocol::wl_callback;
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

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
        if size == 0 || size > i32::MAX as usize || width == 0 || width > i32::MAX as u32 {
            bail!("Invalid Wayland screencopy buffer");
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
    pixel: PixelFormat,
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FramePhase {
    Idle,
    Registry,
    WaitingBuffer,
    BufferReady,
    Copied,
    Failed,
}

struct WaylandState {
    shm: Option<wl_shm::WlShm>,
    outputs: Vec<(u32, wl_output::WlOutput)>,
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
        if let wl_registry::Event::GlobalRemove { name } = event {
            if let Some(i) = state.outputs.iter().position(|(id, _)| *id == name) {
                let (_, output) = state.outputs.remove(i);
                if output.version() >= 3 {
                    output.release();
                }
            }
            return;
        }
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
                    let out =
                        registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), qh, ());
                    state.outputs.push((name, out));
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

wayland_client::delegate_noop!(WaylandState: ignore wl_shm::WlShm);
wayland_client::delegate_noop!(WaylandState: ignore wl_shm_pool::WlShmPool);
wayland_client::delegate_noop!(WaylandState: ignore wl_buffer::WlBuffer);
wayland_client::delegate_noop!(WaylandState: ignore wl_output::WlOutput);
wayland_client::delegate_noop!(WaylandState: ignore ZwlrScreencopyManagerV1);

impl Dispatch<wl_callback::WlCallback, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.phase = FramePhase::Idle;
    }
}

fn pixel_format(fmt: wl_shm::Format) -> Option<PixelFormat> {
    use wl_shm::Format::*;
    Some(match fmt {
        Xrgb8888 | Argb8888 => PixelFormat::Bgrx8888,
        Xbgr8888 | Abgr8888 => PixelFormat::Rgbx8888,
        Rgb888 => PixelFormat::Rgb888,
        Bgr888 => PixelFormat::Bgr888,
        Xrgb2101010 | Argb2101010 => PixelFormat::Xrgb2101010,
        Xbgr2101010 | Abgr2101010 => PixelFormat::Xbgr2101010,
        _ => return None,
    })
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
                if frame.version() < 3 {
                    state.phase = FramePhase::BufferReady;
                }
                if let WEnum::Value(fmt) = format {
                    if let Some(pixel) = pixel_format(fmt) {
                        let ten_bit =
                            matches!(pixel, PixelFormat::Xrgb2101010 | PixelFormat::Xbgr2101010);
                        if !ten_bit || state.pending_format.is_none() {
                            state.pending_format = Some(PendingFormat {
                                pixel,
                                format: fmt,
                                width,
                                height,
                                stride,
                            });
                        }
                    }
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                state.phase = FramePhase::BufferReady;
            }
            zwlr_screencopy_frame_v1::Event::Flags {
                flags: WEnum::Value(f),
            } => {
                state.y_invert = f.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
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

pub struct WaylandCapturer {
    conn: Connection,
    queue: EventQueue<WaylandState>,
    state: WaylandState,
    shm_buf: Option<ShmBuffer>,
}

impl WaylandCapturer {
    pub fn connect() -> Result<Self> {
        let conn = Connection::connect_to_env().map_err(|e| {
            anyhow!("Wayland connection failed (is a Wayland compositor running?): {e}")
        })?;
        let queue = conn.new_event_queue::<WaylandState>();
        let qh = queue.handle();
        let display = conn.display();
        let _registry = display.get_registry(&qh, ());

        let mut this = Self {
            conn,
            queue,
            state: WaylandState::new(),
            shm_buf: None,
        };
        this.state.phase = FramePhase::Registry;
        let _sync = display.sync(&qh, ());
        this.dispatch_with_timeout(
            FramePhase::Registry,
            Instant::now() + Duration::from_millis(250),
        )?;
        let state = &this.state;
        if state.shm.is_none() {
            bail!("Wayland compositor does not expose wl_shm");
        }
        if state.screencopy.is_none() {
            bail!("Screen Aura requires a wlroots Wayland compositor (Hyprland, Sway, Niri) or an X11 session (missing zwlr_screencopy_manager_v1)");
        }
        if state.outputs.is_empty() {
            bail!("No Wayland wl_output found");
        }

        Ok(this)
    }

    fn dispatch_with_timeout(&mut self, phase: FramePhase, deadline: Instant) -> Result<()> {
        while self.state.phase == phase {
            self.conn.flush()?;
            self.queue.dispatch_pending(&mut self.state)?;
            if self.state.phase != phase {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                bail!("Wayland screencopy timed out (display off or locked)");
            }
            let Some(guard) = self.queue.prepare_read() else {
                continue;
            };
            let mut fd = libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ms = remaining.as_micros().div_ceil(1000).max(1) as i32;
            match unsafe { libc::poll(&mut fd, 1, ms) } {
                0 => bail!("Wayland screencopy timed out (display off or locked)"),
                -1 => {
                    let err = std::io::Error::last_os_error();
                    if err.kind() != std::io::ErrorKind::Interrupted {
                        return Err(err.into());
                    }
                }
                _ => {
                    guard.read()?;
                }
            }
        }
        Ok(())
    }

    pub fn capture_zones(
        &mut self,
        lamps: &[LampPos],
        region: CaptureRegion,
    ) -> Result<ScreenSample> {
        self.queue.dispatch_pending(&mut self.state)?;
        let qh = self.queue.handle();
        let sc = self
            .state
            .screencopy
            .as_ref()
            .ok_or_else(|| anyhow!("Missing screencopy manager"))?;
        let (_, output) = self
            .state
            .outputs
            .first()
            .ok_or_else(|| anyhow!("No Wayland output"))?;
        self.state.pending_format = None;
        self.state.y_invert = false;
        self.state.phase = FramePhase::WaitingBuffer;
        let frame = Frame(sc.capture_output(0, output, &qh, ()));
        let deadline = Instant::now() + Duration::from_millis(250);
        self.dispatch_with_timeout(FramePhase::WaitingBuffer, deadline)?;
        if self.state.phase == FramePhase::Failed {
            bail!("Compositor rejected screencopy frame");
        }
        let fmt = self
            .state
            .pending_format
            .ok_or_else(|| anyhow!("Compositor sent no supported SHM format"))?;
        if self.shm_buf.as_ref().is_none_or(|b| {
            (b.width, b.height, b.stride, b.format)
                != (fmt.width, fmt.height, fmt.stride, fmt.format)
        }) {
            let shm = self
                .state
                .shm
                .as_ref()
                .ok_or_else(|| anyhow!("Missing wl_shm"))?;
            self.shm_buf = Some(ShmBuffer::create(
                shm, &qh, fmt.width, fmt.height, fmt.stride, fmt.format,
            )?);
        }
        frame.0.copy(&self.shm_buf.as_ref().unwrap().buffer);
        self.dispatch_with_timeout(FramePhase::BufferReady, deadline)?;
        if self.state.phase != FramePhase::Copied {
            bail!("Screencopy copy failed");
        }
        let buf = self.shm_buf.as_ref().unwrap();
        Ok(FrameBuffer {
            data: buf.as_slice(),
            width: buf.width as usize,
            height: buf.height as usize,
            stride: buf.stride as usize,
            format: fmt.pixel,
            y_invert: self.state.y_invert,
        }
        .sample(lamps, region))
    }
}

struct Frame(ZwlrScreencopyFrameV1);
impl Drop for Frame {
    fn drop(&mut self) {
        self.0.destroy();
    }
}
