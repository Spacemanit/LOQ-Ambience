use super::{CaptureRegion, FrameBuffer, LampPos, PixelFormat, ScreenSample};
use anyhow::{bail, Context, Result};
use windows::{
    core::Interface,
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::*,
        },
        UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN},
    },
};

pub(super) enum WindowsCapturer {
    Dxgi(DxgiCapturer),
    Gdi(GdiCapturer),
}

impl WindowsCapturer {
    pub fn connect() -> Result<Self> {
        match DxgiCapturer::connect() {
            Ok(dxgi) => Ok(Self::Dxgi(dxgi)),
            Err(err) => Ok(Self::Gdi(GdiCapturer::connect().with_context(|| {
                format!("DXGI unavailable ({err}), GDI initialization failed")
            })?)),
        }
    }

    pub fn backend_name(&self) -> &'static str {
        match self {
            Self::Dxgi(_) => "DXGI Desktop Duplication",
            Self::Gdi(_) => "GDI BitBlt",
        }
    }

    pub fn capture_zones(
        &mut self,
        lamps: &[LampPos],
        region: CaptureRegion,
    ) -> Result<ScreenSample> {
        match self {
            Self::Dxgi(c) => c.capture_zones(lamps, region),
            Self::Gdi(c) => c.capture_zones(lamps, region),
        }
    }
}

struct Acquired<'a>(&'a IDXGIOutputDuplication);
impl Drop for Acquired<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.ReleaseFrame();
        }
    }
}

struct Mapped<'a>(&'a ID3D11DeviceContext, &'a ID3D11Texture2D);
impl Drop for Mapped<'_> {
    fn drop(&mut self) {
        unsafe {
            self.0.Unmap(self.1, 0);
        }
    }
}

struct Staging {
    texture: ID3D11Texture2D,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    pixel: PixelFormat,
    data: Vec<u8>,
}

impl Staging {
    fn new(device: &ID3D11Device, desc: D3D11_TEXTURE2D_DESC) -> Result<Self> {
        let pixel = match desc.Format {
            DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => PixelFormat::Bgrx8888,
            DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => PixelFormat::Rgbx8888,
            DXGI_FORMAT_R10G10B10A2_UNORM => PixelFormat::Xbgr2101010,
            DXGI_FORMAT_R16G16B16A16_FLOAT => PixelFormat::Rgba16F,
            other => bail!("Unsupported DXGI format {other:?}"),
        };
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: desc.Width,
            Height: desc.Height,
            Format: desc.Format,
            MipLevels: 1,
            ArraySize: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            BindFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        unsafe {
            device.CreateTexture2D(&staging_desc, None, Some(&mut texture))?;
        }
        Ok(Self {
            texture: texture.context("Missing staging texture")?,
            width: desc.Width,
            height: desc.Height,
            format: desc.Format,
            pixel,
            data: Vec::new(),
        })
    }

    fn update(&mut self, context: &ID3D11DeviceContext, source: &ID3D11Texture2D) -> Result<()> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            context.CopyResource(&self.texture, source);
            context.Map(&self.texture, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        let _unmap = Mapped(context, &self.texture);
        let pitch = mapped.RowPitch as usize;
        let stride = self.width as usize * self.pixel.bytes_per_pixel();
        if mapped.pData.is_null() || pitch < stride || stride == 0 {
            bail!("Invalid DXGI row pitch");
        }
        let height = self.height as usize;
        if pitch
            .checked_mul(height)
            .is_none_or(|n| n > isize::MAX as usize)
        {
            bail!("DXGI frame too large");
        }
        self.data.resize(stride * height, 0);
        // Cache only real pixels, leaving any row padding in the mapped texture.
        for (y, row) in self.data.chunks_exact_mut(stride).enumerate() {
            let src = unsafe {
                std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(y * pitch), stride)
            };
            row.copy_from_slice(src);
        }
        Ok(())
    }
}

pub(super) struct DxgiCapturer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    dupl: IDXGIOutputDuplication,
    staging: Option<Staging>,
}

impl DxgiCapturer {
    fn connect() -> Result<Self> {
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>()? };
        for i in 0.. {
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else {
                break;
            };
            if let Ok(c) = Self::try_adapter(&adapter) {
                return Ok(c);
            }
        }
        bail!("No DXGI output available for desktop duplication")
    }

    fn try_adapter(adapter: &IDXGIAdapter1) -> Result<Self> {
        let mut device = None;
        let mut context = None;
        let levels = [
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];
        unsafe {
            D3D11CreateDevice(
                &adapter.cast::<IDXGIAdapter>()?,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let device = device.context("Missing D3D11 device")?;
        let context = context.context("Missing D3D11 context")?;
        for j in 0.. {
            let Ok(output) = (unsafe { adapter.EnumOutputs(j) }) else {
                break;
            };
            // DuplicateOutput forces BGRA8. Request native HDR formats on newer systems.
            let formats = [
                DXGI_FORMAT_R16G16B16A16_FLOAT,
                DXGI_FORMAT_R10G10B10A2_UNORM,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_FORMAT_R8G8B8A8_UNORM,
            ];
            let duplication = unsafe {
                output
                    .cast::<IDXGIOutput5>()
                    .and_then(|o| o.DuplicateOutput1(&device, 0, &formats))
                    .or_else(|_| output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device))
            };
            if let Ok(dupl) = duplication {
                return Ok(Self {
                    device,
                    context,
                    dupl,
                    staging: None,
                });
            }
        }
        bail!("Adapter has no usable output")
    }

    fn refresh(&mut self) -> Result<()> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        if let Err(err) = unsafe { self.dupl.AcquireNextFrame(50, &mut info, &mut resource) } {
            if err.code() == DXGI_ERROR_WAIT_TIMEOUT {
                return Ok(());
            }
            // Access loss and invalid calls must reach the daemon for reconnection.
            return Err(err.into());
        }
        let _release = Acquired(&self.dupl);
        let tex = resource
            .context("Missing desktop resource")?
            .cast::<ID3D11Texture2D>()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            tex.GetDesc(&mut desc);
        }
        if self
            .staging
            .as_ref()
            .is_none_or(|s| (s.width, s.height, s.format) != (desc.Width, desc.Height, desc.Format))
        {
            self.staging = Some(Staging::new(&self.device, desc)?);
        }
        self.staging.as_mut().unwrap().update(&self.context, &tex)
    }

    fn capture_zones(&mut self, lamps: &[LampPos], region: CaptureRegion) -> Result<ScreenSample> {
        self.refresh()?;
        let Some(s) = &self.staging else {
            return Ok(ScreenSample {
                zone_colors: vec![super::Rgb::BLACK; lamps.len()],
                screen_strip: vec![super::Rgb::BLACK; 16],
            });
        };
        Ok(FrameBuffer {
            data: &s.data,
            width: s.width as usize,
            height: s.height as usize,
            stride: s.width as usize * s.pixel.bytes_per_pixel(),
            format: s.pixel,
            y_invert: false,
        }
        .sample(lamps, region))
    }
}

#[derive(Default)]
pub(super) struct GdiCapturer {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut std::ffi::c_void,
    width: i32,
    height: i32,
    size: usize,
}

impl GdiCapturer {
    fn dimensions() -> (i32, i32) {
        unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
    }

    fn connect() -> Result<Self> {
        let (width, height) = Self::dimensions();
        if width <= 0 || height <= 0 {
            bail!("Invalid GDI screen dimensions");
        }
        let size = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .filter(|&n| n <= isize::MAX as usize)
            .context("GDI frame too large")?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut c = Self {
            width,
            height,
            size,
            screen: unsafe { GetDC(None) },
            ..Default::default()
        };
        unsafe {
            if c.screen.is_invalid() {
                bail!("GetDC failed");
            }
            c.memory = CreateCompatibleDC(Some(c.screen));
            if c.memory.is_invalid() {
                bail!("CreateCompatibleDC failed");
            }
            c.bitmap =
                CreateDIBSection(Some(c.screen), &info, DIB_RGB_COLORS, &mut c.bits, None, 0)?;
            if c.bits.is_null() {
                bail!("Missing DIB pixels");
            }
            c.previous = SelectObject(c.memory, c.bitmap.into());
            if c.previous.is_invalid() {
                bail!("SelectObject failed");
            }
        }
        Ok(c)
    }

    fn capture_zones(&mut self, lamps: &[LampPos], region: CaptureRegion) -> Result<ScreenSample> {
        if Self::dimensions() != (self.width, self.height) {
            *self = Self::connect()?;
        }
        let data = unsafe {
            BitBlt(
                self.memory,
                0,
                0,
                self.width,
                self.height,
                Some(self.screen),
                0,
                0,
                SRCCOPY,
            )?;
            GdiFlush().ok()?;
            std::slice::from_raw_parts(self.bits.cast(), self.size)
        };
        Ok(FrameBuffer {
            data,
            width: self.width as usize,
            height: self.height as usize,
            stride: self.width as usize * 4,
            format: PixelFormat::Bgrx8888,
            y_invert: false,
        }
        .sample(lamps, region))
    }
}

impl Drop for GdiCapturer {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_invalid() {
                let _ = SelectObject(self.memory, self.previous);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.memory.is_invalid() {
                let _ = DeleteDC(self.memory);
            }
            if !self.screen.is_invalid() {
                let _ = ReleaseDC(None, self.screen);
            }
        }
    }
}
