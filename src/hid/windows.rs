use super::{DeviceProtocol, DiscoveredDevice, ITE_4ZONE_REPORT_ID, ITE_4ZONE_REPORT_LEN, LOQ_VID};
use ::windows::core::PCWSTR;
use ::windows::Win32::{
    Devices::{
        DeviceAndDriverInstallation::{
            SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
            SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO,
            SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
        },
        HumanInterfaceDevice::{
            HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetHidGuid,
            HidD_GetPreparsedData, HidD_GetProductString, HidD_SetFeature, HidP_Feature,
            HidP_GetButtonCaps, HidP_GetCaps, HidP_GetValueCaps, HIDD_ATTRIBUTES, HIDP_BUTTON_CAPS,
            HIDP_CAPS, HIDP_VALUE_CAPS, PHIDP_PREPARSED_DATA,
        },
    },
    Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, HANDLE},
    Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    },
};
use anyhow::{bail, Context, Result};
use std::ffi::OsString;
use std::io;
use std::mem::{offset_of, size_of, size_of_val};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

struct DeviceList(HDEVINFO);

impl Drop for DeviceList {
    fn drop(&mut self) {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

impl DeviceList {
    fn path(&self, interface: &SP_DEVICE_INTERFACE_DATA) -> Option<PathBuf> {
        let mut required = 0;
        unsafe {
            // The size probe normally returns ERROR_INSUFFICIENT_BUFFER.
            let _ = SetupDiGetDeviceInterfaceDetailW(
                self.0,
                interface,
                None,
                0,
                Some(&mut required),
                None,
            );
        }
        let bytes = required as usize;
        if bytes < size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() {
            return None;
        }
        // DWORD storage aligns both cbSize and the trailing UTF-16 array.
        let mut storage = vec![0u32; bytes.div_ceil(size_of::<u32>())];
        let detail = storage
            .as_mut_ptr()
            .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        let offset = offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
        let path = unsafe {
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            SetupDiGetDeviceInterfaceDetailW(self.0, interface, Some(detail), required, None, None)
                .ok()?;
            std::slice::from_raw_parts(
                storage.as_ptr().byte_add(offset).cast::<u16>(),
                (bytes - offset) / 2,
            )
        };
        let end = path.iter().position(|&unit| unit == 0)?;
        Some(OsString::from_wide(&path[..end]).into())
    }
}

struct DeviceHandle(HANDLE);

impl Drop for DeviceHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

impl DeviceHandle {
    fn open(path: &Path, access: u32) -> Result<Self> {
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let result = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        };
        match result {
            Ok(handle) => Ok(Self(handle)),
            Err(err)
                if err.code() == ERROR_ACCESS_DENIED.to_hresult()
                    || err.code() == ERROR_SHARING_VIOLATION.to_hresult() =>
            {
                bail!("Cannot open {} ({err}). Disable Windows 11 Dynamic Lighting in Settings -> Personalization -> Dynamic Lighting or close Lenovo Vantage / Legion Toolkit if they have exclusive control.", path.display())
            }
            Err(err) => Err(err).with_context(|| format!("Cannot open {}", path.display())),
        }
    }

    fn capabilities(&self) -> Result<(Preparsed, HIDP_CAPS)> {
        let mut data = PHIDP_PREPARSED_DATA::default();
        if unsafe { HidD_GetPreparsedData(self.0, &mut data) } == 0 {
            return Err(io::Error::last_os_error()).context("HidD_GetPreparsedData failed");
        }
        let data = Preparsed(data);
        let mut caps = HIDP_CAPS::default();
        let status = unsafe { HidP_GetCaps(data.0, &mut caps) };
        if status.0 < 0 {
            bail!("HidP_GetCaps failed ({:#x})", status.0);
        }
        Ok((data, caps))
    }

    fn product_name(&self) -> String {
        let mut name = [0u16; 256];
        let len = size_of_val(&name) as u32;
        if unsafe { HidD_GetProductString(self.0, name.as_mut_ptr().cast(), len) } != 0 {
            let end = name
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(name.len());
            if end > 0 {
                return String::from_utf16_lossy(&name[..end]);
            }
        }
        "HID RGB Keyboard".into()
    }
}

struct Preparsed(PHIDP_PREPARSED_DATA);

impl Drop for Preparsed {
    fn drop(&mut self) {
        unsafe {
            HidD_FreePreparsedData(self.0);
        }
    }
}

impl Preparsed {
    fn has_rgb_feature(&self, caps: &HIDP_CAPS) -> bool {
        let mut n = caps.NumberFeatureValueCaps;
        if n > 0 {
            let mut values = vec![HIDP_VALUE_CAPS::default(); n as usize];
            let status =
                unsafe { HidP_GetValueCaps(HidP_Feature, values.as_mut_ptr(), &mut n, self.0) };
            if status.0 >= 0
                && values
                    .iter()
                    .take(n as usize)
                    .any(|v| v.ReportID == ITE_4ZONE_REPORT_ID)
            {
                return true;
            }
        }
        let mut n = caps.NumberFeatureButtonCaps;
        if n > 0 {
            let mut buttons = vec![HIDP_BUTTON_CAPS::default(); n as usize];
            let status =
                unsafe { HidP_GetButtonCaps(HidP_Feature, buttons.as_mut_ptr(), &mut n, self.0) };
            if status.0 >= 0
                && buttons
                    .iter()
                    .take(n as usize)
                    .any(|b| b.ReportID == ITE_4ZONE_REPORT_ID)
            {
                return true;
            }
        }
        caps.Usage == u16::from(ITE_4ZONE_REPORT_ID)
            && usize::from(caps.FeatureReportByteLength) >= ITE_4ZONE_REPORT_LEN
    }
}

fn inspect(path: PathBuf) -> Option<DiscoveredDevice> {
    let handle = DeviceHandle::open(&path, 0).ok()?;
    let mut attrs = HIDD_ATTRIBUTES {
        Size: size_of::<HIDD_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    if unsafe { HidD_GetAttributes(handle.0, &mut attrs) } == 0 {
        return None;
    }
    let (data, caps) = handle.capabilities().ok()?;
    let protocol = match caps.UsagePage {
        0x59 => DeviceProtocol::LampArray,
        0xff89 if attrs.VendorID == LOQ_VID && data.has_rgb_feature(&caps) => {
            DeviceProtocol::Ite4Zone
        }
        _ => return None,
    };
    Some(DiscoveredDevice {
        hidraw_path: path,
        name: handle.product_name(),
        vid: attrs.VendorID,
        pid: attrs.ProductID,
        protocol,
    })
}

pub(super) fn enumerate() -> Vec<DiscoveredDevice> {
    let guid = unsafe { HidD_GetHidGuid() };
    let Ok(list) = (unsafe {
        SetupDiGetClassDevsW(
            Some(&guid),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }) else {
        return Vec::new();
    };
    let list = DeviceList(list);
    let mut found = Vec::new();
    for index in 0.. {
        let mut interface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        if unsafe { SetupDiEnumDeviceInterfaces(list.0, None, &guid, index, &mut interface) }
            .is_err()
        {
            break;
        }
        if let Some(device) = list.path(&interface).and_then(inspect) {
            found.push(device);
        }
    }
    found
}

pub(super) struct HidBackend {
    handle: DeviceHandle,
    feature_report_len: usize,
}

impl HidBackend {
    pub(super) fn open(path: &Path) -> Result<Self> {
        let handle = DeviceHandle::open(path, FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0)?;
        let (_, caps) = handle.capabilities()?;
        Ok(Self {
            handle,
            feature_report_len: caps.FeatureReportByteLength as usize,
        })
    }

    pub(super) fn get_feature(&self, buf: &mut [u8]) -> Result<()> {
        if buf.len() < self.feature_report_len {
            let mut padded = vec![0; self.feature_report_len];
            padded[..buf.len()].copy_from_slice(buf);
            self.get_feature(&mut padded)?;
            buf.copy_from_slice(&padded[..buf.len()]);
            return Ok(());
        }
        if unsafe { HidD_GetFeature(self.handle.0, buf.as_mut_ptr().cast(), buf.len() as u32) } == 0
        {
            return Err(io::Error::last_os_error())
                .with_context(|| format!("HidD_GetFeature (report {:#04x}) failed", buf[0]));
        }
        Ok(())
    }

    pub(super) fn set_feature(&self, buf: &[u8]) -> Result<()> {
        if buf.len() < self.feature_report_len {
            let mut padded = vec![0; self.feature_report_len];
            padded[..buf.len()].copy_from_slice(buf);
            return self.set_feature(&padded);
        }
        if unsafe { HidD_SetFeature(self.handle.0, buf.as_ptr().cast(), buf.len() as u32) } == 0 {
            return Err(io::Error::last_os_error())
                .with_context(|| format!("HidD_SetFeature (report {:#04x}) failed", buf[0]));
        }
        Ok(())
    }
}
