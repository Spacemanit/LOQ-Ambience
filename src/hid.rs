use crate::color::Rgb;
use crate::config::LampPos;
use anyhow::{anyhow, bail, Context, Result};
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

/// Lenovo LOQ 15AHP10 ITE 8258 USB VID/PID
pub const LOQ_VID: u16 = 0x048d;
pub const LOQ_PID: u16 = 0xc693;

const REPORT_ID_ATTRIBUTES: u8 = 0x01;
const REPORT_ID_LAMP_ATTR_REQ: u8 = 0x02;
const REPORT_ID_LAMP_ATTR_RESP: u8 = 0x03;
const REPORT_ID_MULTI_UPDATE: u8 = 0x04;
const REPORT_ID_RANGE_UPDATE: u8 = 0x05;
const REPORT_ID_CONTROL: u8 = 0x06;

const LAMP_UPDATE_COMPLETE: u8 = 0x01;

const fn hid_ioc_rw(nr: u8, size: usize) -> libc::Ioctl {
    (((3u64) << 30) | (((size as u64) & 0x3fff) << 16) | ((b'H' as u64) << 8) | (nr as u64))
        as libc::Ioctl
}

const fn hidiocsfeature(len: usize) -> libc::Ioctl {
    hid_ioc_rw(0x06, len)
}

const fn hidiocgfeature(len: usize) -> libc::Ioctl {
    hid_ioc_rw(0x07, len)
}

#[derive(Debug, Clone)]
pub struct DiscoveredDevice {
    pub hidraw_path: PathBuf,
    pub name: String,
    pub vid: u16,
    pub pid: u16,
}

#[derive(Debug, Clone)]
pub struct LampInfo {
    pub id: u16,
    pub pos_x_um: u32,
    pub pos_y_um: u32,
    pub pos_z_um: u32,
    pub update_latency_us: u32,
    pub purposes: u32,
    pub red_levels: u8,
    pub green_levels: u8,
    pub blue_levels: u8,
    pub intensity_levels: u8,
    pub is_programmable: u8,
}

#[derive(Debug, Clone)]
pub struct ArrayAttributes {
    pub lamp_count: u16,
    pub width_um: u32,
    pub height_um: u32,
    pub depth_um: u32,
    pub kind: u32,
    pub min_update_interval_us: u32,
}

pub struct LampArrayDevice {
    file: File,
    pub info: DiscoveredDevice,
    pub attrs: ArrayAttributes,
    pub raw_lamps: Vec<LampInfo>,
    pub normalized_lamps: Vec<LampPos>,
    autonomous: bool,
}

/// Default fallback 24-zone keyboard layout (6 columns x 4 rows) used in Virtual Preview
/// or if a controller reports zeroed physical coordinates.
pub fn default_24_zone_layout() -> Vec<LampPos> {
    let cols = 6usize;
    let rows = 4usize;
    let mut out = Vec::with_capacity(cols * rows);
    for r in 0..rows {
        for c in 0..cols {
            let id = (r * cols + c) as u16;
            out.push(LampPos {
                id,
                nx: (c as f32 + 0.5) / cols as f32,
                ny: (r as f32 + 0.5) / rows as f32,
            });
        }
    }
    out
}

/// Discover all Linux hidraw devices whose HID report descriptor advertises
/// Usage Page 0x59 (Lighting and Illumination) + Usage 0x01 (LampArray).
pub fn discover_lamparray_devices() -> Vec<DiscoveredDevice> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/hidraw") else {
        return found;
    };

    for entry in entries.flatten() {
        let hidraw_name = entry.file_name();
        let sys_dev = entry.path().join("device");
        let desc_path = sys_dev.join("report_descriptor");
        let Ok(desc) = fs::read(&desc_path) else {
            continue;
        };

        // Check for Usage Page (0x59 = Lighting and Illumination)
        let has_lamp_page = desc.windows(2).any(|w| w == [0x05, 0x59]);
        if !has_lamp_page {
            continue;
        }

        let uevent = fs::read_to_string(sys_dev.join("uevent")).unwrap_or_default();
        let mut name = String::from("HID LampArray Device");
        let mut vid = 0u16;
        let mut pid = 0u16;

        for line in uevent.lines() {
            if let Some(val) = line.strip_prefix("HID_NAME=") {
                name = val.trim().to_string();
            } else if let Some(val) = line.strip_prefix("HID_ID=") {
                // Format: 0003:0000048D:0000C693
                let parts: Vec<&str> = val.split(':').collect();
                if parts.len() == 3 {
                    vid = u16::from_str_radix(parts[1].trim_start_matches('0'), 16).unwrap_or(0);
                    pid = u16::from_str_radix(parts[2].trim_start_matches('0'), 16).unwrap_or(0);
                }
            }
        }

        let hidraw_path = PathBuf::from("/dev").join(hidraw_name);
        found.push(DiscoveredDevice {
            hidraw_path,
            name,
            vid,
            pid,
        });
    }

    // Prioritize the Lenovo LOQ ITE 8258 controller if multiple exist
    found.sort_by_key(|d| {
        if d.vid == LOQ_VID && d.pid == LOQ_PID {
            0
        } else {
            1
        }
    });
    found
}

impl LampArrayDevice {
    pub fn open_auto() -> Result<Self> {
        let devices = discover_lamparray_devices();
        if devices.is_empty() {
            bail!("No HID LampArray device (Usage Page 0x59) found under /sys/class/hidraw");
        }
        let mut last_err = None;
        for dev in devices {
            match Self::open_device(dev) {
                Ok(opened) => return Ok(opened),
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("Failed to open any LampArray device")))
    }

    pub fn open_device(info: DiscoveredDevice) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&info.hidraw_path)
            .with_context(|| {
                format!(
                    "Cannot open {} ({:04x}:{:04x}). Run `loq-ambience install-udev` to grant hidraw permissions",
                    info.hidraw_path.display(),
                    info.vid,
                    info.pid
                )
            })?;

        let mut dev = Self {
            file,
            info,
            attrs: ArrayAttributes {
                lamp_count: 24,
                width_um: 0,
                height_um: 0,
                depth_um: 0,
                kind: 1,
                min_update_interval_us: 16_000,
            },
            raw_lamps: Vec::new(),
            normalized_lamps: Vec::new(),
            autonomous: true,
        };

        dev.attrs = dev.read_array_attributes()?;
        dev.raw_lamps = dev.read_all_lamp_infos()?;
        dev.normalized_lamps = normalize_lamp_positions(&dev.attrs, &dev.raw_lamps);
        Ok(dev)
    }

    fn get_feature(&self, buf: &mut [u8]) -> Result<usize> {
        let fd = self.file.as_raw_fd();
        let ret = unsafe { libc::ioctl(fd, hidiocgfeature(buf.len()), buf.as_mut_ptr()) };
        if ret < 0 {
            let err = std::io::Error::last_os_error();
            bail!("HIDIOCGFEATURE (report 0x{:02x}) failed: {}", buf[0], err);
        }
        Ok(ret as usize)
    }

    fn set_feature(&self, buf: &[u8]) -> Result<usize> {
        let fd = self.file.as_raw_fd();
        let ret = unsafe { libc::ioctl(fd, hidiocsfeature(buf.len()), buf.as_ptr()) };
        if ret < 0 {
            let err = std::io::Error::last_os_error();
            bail!("HIDIOCSFEATURE (report 0x{:02x}) failed: {}", buf[0], err);
        }
        Ok(ret as usize)
    }

    fn read_array_attributes(&self) -> Result<ArrayAttributes> {
        let mut buf = [0u8; 23];
        buf[0] = REPORT_ID_ATTRIBUTES;
        self.get_feature(&mut buf)?;

        let lamp_count = u16::from_le_bytes([buf[1], buf[2]]);
        let width_um = u32::from_le_bytes([buf[3], buf[4], buf[5], buf[6]]);
        let height_um = u32::from_le_bytes([buf[7], buf[8], buf[9], buf[10]]);
        let depth_um = u32::from_le_bytes([buf[11], buf[12], buf[13], buf[14]]);
        let kind = u32::from_le_bytes([buf[15], buf[16], buf[17], buf[18]]);
        let min_update_interval_us = u32::from_le_bytes([buf[19], buf[20], buf[21], buf[22]]);

        Ok(ArrayAttributes {
            lamp_count: lamp_count.max(1),
            width_um,
            height_um,
            depth_um,
            kind,
            min_update_interval_us,
        })
    }

    fn read_all_lamp_infos(&self) -> Result<Vec<LampInfo>> {
        let count = self.attrs.lamp_count;
        let mut out = Vec::with_capacity(count as usize);

        for lamp_id in 0..count {
            let mut req = [0u8; 3];
            req[0] = REPORT_ID_LAMP_ATTR_REQ;
            req[1..3].copy_from_slice(&lamp_id.to_le_bytes());
            if self.set_feature(&req).is_err() {
                break;
            }

            let mut resp = [0u8; 29];
            resp[0] = REPORT_ID_LAMP_ATTR_RESP;
            if self.get_feature(&mut resp).is_err() {
                break;
            }

            let resp_id = u16::from_le_bytes([resp[1], resp[2]]);
            let pos_x_um = u32::from_le_bytes([resp[3], resp[4], resp[5], resp[6]]);
            let pos_y_um = u32::from_le_bytes([resp[7], resp[8], resp[9], resp[10]]);
            let pos_z_um = u32::from_le_bytes([resp[11], resp[12], resp[13], resp[14]]);
            let update_latency_us = u32::from_le_bytes([resp[15], resp[16], resp[17], resp[18]]);
            let purposes = u32::from_le_bytes([resp[19], resp[20], resp[21], resp[22]]);

            out.push(LampInfo {
                id: resp_id,
                pos_x_um,
                pos_y_um,
                pos_z_um,
                update_latency_us,
                purposes,
                red_levels: resp[23],
                green_levels: resp[24],
                blue_levels: resp[25],
                intensity_levels: resp[26],
                is_programmable: resp[27],
            });
        }

        Ok(out)
    }

    /// Switch between host-controlled RGB (`autonomous = false`) and
    /// built-in Lenovo firmware effects (`autonomous = true`).
    pub fn set_autonomous(&mut self, autonomous: bool) -> Result<()> {
        let buf = [REPORT_ID_CONTROL, if autonomous { 1 } else { 0 }];
        self.set_feature(&buf)?;
        self.autonomous = autonomous;
        Ok(())
    }

    /// Atomically update all zones in batches of 8 using `LampMultiUpdateReport` (Report 0x04).
    pub fn set_zone_colors(&mut self, colors: &[Rgb]) -> Result<()> {
        if self.autonomous {
            self.set_autonomous(false)?;
        }

        let count = colors.len().min(self.attrs.lamp_count as usize);
        if count == 0 {
            return Ok(());
        }

        let chunks = count.div_ceil(8);
        for chunk_idx in 0..chunks {
            let start = chunk_idx * 8;
            let end = (start + 8).min(count);
            let batch_len = (end - start) as u8;
            let is_last = chunk_idx + 1 == chunks;

            let mut buf = [0u8; 51];
            buf[0] = REPORT_ID_MULTI_UPDATE;
            buf[1] = batch_len;
            buf[2] = if is_last { LAMP_UPDATE_COMPLETE } else { 0 };

            for i in 0..(batch_len as usize) {
                let lamp_id = (start + i) as u16;
                let id_off = 3 + i * 2;
                buf[id_off..id_off + 2].copy_from_slice(&lamp_id.to_le_bytes());

                let c = colors[start + i];
                let col_off = 19 + i * 4;
                buf[col_off] = c.r;
                buf[col_off + 1] = c.g;
                buf[col_off + 2] = c.b;
                buf[col_off + 3] = 0xFF;
            }

            self.set_feature(&buf)?;
        }
        Ok(())
    }

    /// Fast single-packet solid fill using `LampRangeUpdateReport` (Report 0x05).
    pub fn set_all_solid(&mut self, color: Rgb) -> Result<()> {
        if self.autonomous {
            self.set_autonomous(false)?;
        }
        if self.attrs.lamp_count == 0 {
            return Ok(());
        }
        let end_id = self.attrs.lamp_count - 1;
        let mut buf = [0u8; 10];
        buf[0] = REPORT_ID_RANGE_UPDATE;
        buf[1] = LAMP_UPDATE_COMPLETE;
        buf[2..4].copy_from_slice(&0u16.to_le_bytes());
        buf[4..6].copy_from_slice(&end_id.to_le_bytes());
        buf[6] = color.r;
        buf[7] = color.g;
        buf[8] = color.b;
        buf[9] = 0xFF;
        self.set_feature(&buf)?;
        Ok(())
    }

    pub fn lamp_count(&self) -> usize {
        self.attrs.lamp_count as usize
    }
}

impl Drop for LampArrayDevice {
    fn drop(&mut self) {
        // Restore autonomous firmware control if we exit cleanly while holding host control
        if !self.autonomous {
            let _ = self.set_autonomous(true);
        }
    }
}

fn normalize_lamp_positions(attrs: &ArrayAttributes, raw: &[LampInfo]) -> Vec<LampPos> {
    let count = attrs.lamp_count as usize;
    if raw.len() != count || count == 0 {
        return fallback_grid(count.max(24));
    }

    let min_x = raw.iter().map(|l| l.pos_x_um).min().unwrap_or(0);
    let max_x = raw.iter().map(|l| l.pos_x_um).max().unwrap_or(0);
    let min_y = raw.iter().map(|l| l.pos_y_um).min().unwrap_or(0);
    let max_y = raw.iter().map(|l| l.pos_y_um).max().unwrap_or(0);
    let min_z = raw.iter().map(|l| l.pos_z_um).min().unwrap_or(0);
    let max_z = raw.iter().map(|l| l.pos_z_um).max().unwrap_or(0);

    let span_x = max_x.saturating_sub(min_x);
    let span_y = max_y.saturating_sub(min_y);
    let span_z = max_z.saturating_sub(min_z);

    if span_x == 0 && span_y == 0 && span_z == 0 {
        return fallback_grid(count);
    }

    // Some keyboards use (X, Y) in the plane; others use (X, Z) with Y=0 (HID spec: +Z is front/toward user)
    let use_z_for_y = span_z > span_y;

    raw.iter()
        .enumerate()
        .map(|(i, l)| {
            let nx = if span_x > 0 {
                (l.pos_x_um - min_x) as f32 / span_x as f32
            } else {
                (i as f32 + 0.5) / count as f32
            };
            let ny = if use_z_for_y && span_z > 0 {
                (l.pos_z_um - min_z) as f32 / span_z as f32
            } else if span_y > 0 {
                (l.pos_y_um - min_y) as f32 / span_y as f32
            } else {
                0.5
            };
            LampPos {
                id: l.id,
                nx: nx.clamp(0.0, 1.0),
                ny: ny.clamp(0.0, 1.0),
            }
        })
        .collect()
}

fn fallback_grid(count: usize) -> Vec<LampPos> {
    if count == 24 {
        return default_24_zone_layout();
    }
    let cols = if count <= 4 {
        count
    } else if count <= 12 {
        6
    } else {
        (count as f32).sqrt().ceil() as usize
    };
    let rows = count.div_ceil(cols).max(1);
    (0..count)
        .map(|i| {
            let r = i / cols;
            let c = i % cols;
            LampPos {
                id: i as u16,
                nx: (c as f32 + 0.5) / cols as f32,
                ny: (r as f32 + 0.5) / rows as f32,
            }
        })
        .collect()
}

pub fn udev_rule_content() -> String {
    format!(
        "# Lenovo LOQ ITE 8258 RGB Keyboard (HID LampArray)\n\
         SUBSYSTEM==\"hidraw\", ATTRS{{idVendor}}==\"{:04x}\", ATTRS{{idProduct}}==\"{:04x}\", GROUP=\"wheel\", MODE=\"0660\", TAG+=\"uaccess\"\n",
        LOQ_VID, LOQ_PID
    )
}

pub fn udev_rule_path() -> &'static Path {
    Path::new("/etc/udev/rules.d/60-loq-ambience.rules")
}
