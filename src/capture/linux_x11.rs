use super::{CaptureRegion, FrameBuffer, LampPos, PixelFormat, ScreenSample};
use anyhow::{bail, Context, Result};
use std::{ptr, rc::Rc};
use x11rb::{
    connection::Connection,
    protocol::{
        shm,
        xproto::{ConnectionExt, ImageFormat, ImageOrder, Window},
    },
    rust_connection::RustConnection,
};

struct Segment {
    conn: Rc<RustConnection>,
    id: shm::Seg,
    ptr: *mut libc::c_void,
    size: usize,
}

impl Segment {
    fn new(conn: &Rc<RustConnection>, size: usize) -> Result<Self> {
        let id = conn.generate_id()?;
        let shmid = unsafe { libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600) };
        if shmid < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let addr = unsafe { libc::shmat(shmid, ptr::null(), 0) };
        // Linux permits the server to attach after IPC_RMID while our mapping lives.
        let removed = unsafe { libc::shmctl(shmid, libc::IPC_RMID, ptr::null_mut()) };
        if addr as isize == -1 {
            bail!("X11 shmat failed");
        }
        let mut segment = Self {
            conn: conn.clone(),
            id: 0,
            ptr: addr,
            size,
        };
        if removed < 0 || addr.is_null() {
            bail!("Invalid X11 shared memory mapping");
        }
        shm::attach(conn.as_ref(), id, shmid as u32, false)?.check()?;
        segment.id = id;
        Ok(segment)
    }

    fn capture(&mut self, root: Window, w: u16, h: u16) -> Result<&[u8]> {
        let reply = shm::get_image(
            self.conn.as_ref(),
            root,
            0,
            0,
            w,
            h,
            !0,
            ImageFormat::Z_PIXMAP.into(),
            self.id,
            0,
        )?
        .reply()?;
        if reply.size as usize != self.size {
            bail!("Unexpected X11 SHM image size");
        }
        // The reply completes the server write. No new request while this slice is borrowed.
        Ok(unsafe { std::slice::from_raw_parts(self.ptr.cast(), self.size) })
    }
}

impl Drop for Segment {
    fn drop(&mut self) {
        if self.id != 0 {
            let _ = shm::detach(self.conn.as_ref(), self.id);
            let _ = self.conn.flush();
        }
        unsafe {
            libc::shmdt(self.ptr);
        }
    }
}

pub struct X11Capturer {
    conn: Rc<RustConnection>,
    root: Window,
    format: PixelFormat,
    pad: usize,
    segment: Option<Segment>,
}

impl X11Capturer {
    pub fn connect() -> Result<Self> {
        let (conn, index) = x11rb::connect(None).context("X11 connection failed")?;
        let conn = Rc::new(conn);
        let setup = conn.setup();
        let screen = &setup.roots[index];
        let visual = screen
            .allowed_depths
            .iter()
            .flat_map(|d| &d.visuals)
            .find(|v| v.visual_id == screen.root_visual)
            .context("Missing X11 root visual")?;
        let layout = setup
            .pixmap_formats
            .iter()
            .find(|f| f.depth == screen.root_depth)
            .context("Missing X11 pixmap format")?;
        if setup.image_byte_order != ImageOrder::LSB_FIRST {
            bail!("Unsupported X11 image byte order");
        }
        let format = match (layout.bits_per_pixel, visual.red_mask, visual.blue_mask) {
            (32, 0xff0000, 0xff) => PixelFormat::Bgrx8888,
            (32, 0xff, 0xff0000) => PixelFormat::Rgbx8888,
            (24, 0xff0000, 0xff) => PixelFormat::Bgr888,
            (24, 0xff, 0xff0000) => PixelFormat::Rgb888,
            (32, 0x3ff00000, 0x3ff) => PixelFormat::Xrgb2101010,
            (32, 0x3ff, 0x3ff00000) => PixelFormat::Xbgr2101010,
            _ => bail!("Unsupported X11 root visual"),
        };
        let mut this = Self {
            conn: conn.clone(),
            root: screen.root,
            format,
            pad: (layout.scanline_pad as usize / 8).max(1),
            segment: None,
        };
        if shm::query_version(conn.as_ref()).is_ok_and(|c| c.reply().is_ok()) {
            let size = this
                .stride(screen.width_in_pixels)
                .checked_mul(screen.height_in_pixels as usize)
                .filter(|&n| n <= isize::MAX as usize)
                .context("X11 frame too large")?;
            this.segment = Segment::new(&conn, size).ok();
        }
        Ok(this)
    }

    fn stride(&self, width: u16) -> usize {
        (width as usize * self.format.bytes_per_pixel()).div_ceil(self.pad) * self.pad
    }

    pub fn backend_name(&self) -> &'static str {
        if self.segment.is_some() {
            "X11 MIT-SHM"
        } else {
            "X11 GetImage"
        }
    }

    pub fn capture_zones(
        &mut self,
        lamps: &[LampPos],
        region: CaptureRegion,
    ) -> Result<ScreenSample> {
        let geom = self.conn.get_geometry(self.root)?.reply()?;
        let (w, h) = (geom.width, geom.height);
        let stride = self.stride(w);
        let size = stride
            .checked_mul(h as usize)
            .filter(|&n| n <= isize::MAX as usize)
            .context("X11 frame too large")?;
        let format = self.format;
        let sample = |data: &[u8]| {
            FrameBuffer {
                data,
                width: w as usize,
                height: h as usize,
                stride,
                format,
                y_invert: false,
            }
            .sample(lamps, region)
        };
        if self.segment.as_ref().is_some_and(|s| s.size != size) {
            self.segment = Segment::new(&self.conn, size).ok();
        }
        if let Some(segment) = &mut self.segment {
            if let Ok(data) = segment.capture(self.root, w, h) {
                return Ok(sample(data));
            }
            self.segment = None;
        }
        let image = self
            .conn
            .get_image(ImageFormat::Z_PIXMAP, self.root, 0, 0, w, h, !0)?
            .reply()?;
        Ok(sample(&image.data))
    }
}
