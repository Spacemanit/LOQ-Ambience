use crate::color::Rgb;
use crate::config::LampPos;
use anyhow::{anyhow, bail, Result};
use std::path::PathBuf;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "linux")]
pub use linux::{udev_rule_content, udev_rule_path};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

use platform::HidBackend;

/// Lenovo LOQ / Legion ITE Tech USB Vendor ID
pub const LOQ_VID: u16 = 0x048d;
/// Lenovo LOQ 15AHP10 ITE 8258 24-zone HID LampArray PID
pub const LOQ_LAMPARRAY_PID: u16 = 0xc693;

/// Known Lenovo LOQ / Legion / IdeaPad Gaming ITE 8295 4-zone RGB PIDs (2020–2024+)
pub const KNOWN_ITE_4ZONE_PIDS: &[u16] = &[
    0xc995, // 2024 Legion / LOQ
    0xc994, // 2024 Legion / LOQ
    0xc993, // 2024 LOQ (e.g. LOQ 15IRX9)
    0xc985, // 2023 Legion / LOQ
    0xc984, // 2023 Legion / LOQ
    0xc983, // 2023 Legion / LOQ
    0xc975, // 2022 Legion / IdeaPad Gaming
    0xc973, // 2022 Legion / IdeaPad Gaming
    0xc965, // 2021 Legion / IdeaPad Gaming
    0xc963, // 2021 Legion / IdeaPad Gaming
    0xc955, // 2020 Legion / IdeaPad Gaming
];

// HID LampArray (Usage Page 0x59) Report IDs
const REPORT_ID_ATTRIBUTES: u8 = 0x01;
const REPORT_ID_LAMP_ATTR_REQ: u8 = 0x02;
const REPORT_ID_LAMP_ATTR_RESP: u8 = 0x03;
const REPORT_ID_MULTI_UPDATE: u8 = 0x04;
const REPORT_ID_RANGE_UPDATE: u8 = 0x05;
const REPORT_ID_CONTROL: u8 = 0x06;
const LAMP_UPDATE_COMPLETE: u8 = 0x01;

// Lenovo ITE 8295 4-zone RGB (Vendor Usage Page 0xFF89, Usage 0xCC) constants
const ITE_4ZONE_REPORT_ID: u8 = 0xcc;
const ITE_4ZONE_CMD_WRITE: u8 = 0x16;
const ITE_4ZONE_EFFECT_STATIC: u8 = 0x01;
const ITE_4ZONE_SPEED_DEFAULT: u8 = 0x01;
const ITE_4ZONE_BRIGHTNESS_HIGH: u8 = 0x02;
const ITE_4ZONE_REPORT_LEN: usize = 33;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceProtocol {
    /// Standard USB HID LampArray (Usage Page 0x59, e.g. ITE 8258 24-zone)
    LampArray,
    /// Lenovo ITE 8295 4-zone RGB (Vendor Usage Page 0xFF89, Report ID 0xCC)
    Ite4Zone,
}

impl DeviceProtocol {
    pub fn label(self) -> &'static str {
        match self {
            DeviceProtocol::LampArray => "HID LampArray",
            DeviceProtocol::Ite4Zone => "ITE 4-Zone RGB",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DiscoveredDevice {
    pub hidraw_path: PathBuf,
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub protocol: DeviceProtocol,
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

pub struct KeyboardDevice {
    backend: HidBackend,
    pub info: DiscoveredDevice,
    pub attrs: ArrayAttributes,
    pub raw_lamps: Vec<LampInfo>,
    pub normalized_lamps: Vec<LampPos>,
    autonomous: bool,
}

/// Default fallback 24-zone keyboard layout (6 columns x 4 rows) used in Virtual Preview
/// or if a 24-zone controller reports zeroed physical coordinates.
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

/// Default 4-zone keyboard layout (4 horizontal zones: Left, Center-Left, Center-Right, Numpad).
pub fn default_4_zone_layout() -> Vec<LampPos> {
    let cols = 4usize;
    (0..cols)
        .map(|c| LampPos {
            id: c as u16,
            nx: (c as f32 + 0.5) / cols as f32,
            ny: 0.5,
        })
        .collect()
}

/// Select a preview without requesting write access to the keyboard.
pub fn default_preview_layout() -> (Vec<LampPos>, String) {
    if let Some(dev) = discover_devices().first() {
        match dev.protocol {
            DeviceProtocol::Ite4Zone => {
                return (
                    default_4_zone_layout(),
                    format!("Virtual 4-Zone Preview ({:04x}:{:04x})", dev.vid, dev.pid),
                );
            }
            DeviceProtocol::LampArray => {
                return (
                    default_24_zone_layout(),
                    format!("Virtual 24-Zone Preview ({:04x}:{:04x})", dev.vid, dev.pid),
                );
            }
        }
    }
    (
        default_24_zone_layout(),
        "Virtual 24-Zone Preview".to_string(),
    )
}

/// Inspect a raw HID report descriptor to detect supported RGB keyboard protocols.
#[cfg_attr(windows, allow(dead_code))]
pub fn detect_protocol_from_descriptor(vid: u16, mut desc: &[u8]) -> Option<DeviceProtocol> {
    let mut has_ite_vendor_page = false;
    let mut has_rgb_report_id = false;
    while let Some((&prefix, rest)) = desc.split_first() {
        if prefix == 0xfe {
            let [size, _tag, data @ ..] = rest else { break };
            let Some(next) = data.get(*size as usize..) else {
                break;
            };
            desc = next;
            continue;
        }

        let len = [0, 1, 2, 4][(prefix & 3) as usize];
        let Some((payload, next)) = rest.split_at_checked(len) else {
            break;
        };
        desc = next;
        if (prefix >> 2) & 3 != 1 {
            continue; // Only global items can set Usage Page or Report ID.
        }
        let mut bytes = [0; 4];
        bytes[..len].copy_from_slice(payload);
        match (prefix >> 4, u32::from_le_bytes(bytes)) {
            (0, 0x59) => return Some(DeviceProtocol::LampArray),
            (0, 0xff89) => has_ite_vendor_page = true,
            (8, id) if id == u32::from(ITE_4ZONE_REPORT_ID) => has_rgb_report_id = true,
            _ => {}
        }
    }
    (vid == LOQ_VID && has_ite_vendor_page && has_rgb_report_id).then_some(DeviceProtocol::Ite4Zone)
}

pub fn discover_devices() -> Vec<DiscoveredDevice> {
    let mut found = platform::enumerate();
    // Prioritize known Lenovo LOQ/Legion controllers so built-in laptop keyboards win
    // over external HID peripherals if multiple devices are attached.
    found.sort_by_key(|d| match d.protocol {
        DeviceProtocol::LampArray if d.vid == LOQ_VID && d.pid == LOQ_LAMPARRAY_PID => 0,
        DeviceProtocol::Ite4Zone if d.vid == LOQ_VID && KNOWN_ITE_4ZONE_PIDS.contains(&d.pid) => 1,
        DeviceProtocol::LampArray if d.vid == LOQ_VID => 2,
        DeviceProtocol::Ite4Zone => 3,
        DeviceProtocol::LampArray => 4,
    });
    found
}

/// Build the 33-byte HID Feature Report for Lenovo ITE 8295 4-zone RGB keyboards.
///
/// Layout:
/// - `[0]`: `0xCC` (HID Report ID)
/// - `[1]`: `0x16` (RGB write command)
/// - `[2]`: `0x01` (Static effect — software drives dynamic effects/ambient at target FPS)
/// - `[3]`: `0x01` (Speed 1..4)
/// - `[4]`: `0x02` (High hardware brightness; software applies smooth brightness + gamma to RGB)
/// - `[5..17]`: 4 × (R, G, B) zone colors left-to-right
/// - `[17..33]`: zero padding
pub fn build_ite_4zone_report(colors: &[Rgb]) -> [u8; ITE_4ZONE_REPORT_LEN] {
    let mut buf = [0u8; ITE_4ZONE_REPORT_LEN];
    buf[0] = ITE_4ZONE_REPORT_ID;
    buf[1] = ITE_4ZONE_CMD_WRITE;
    buf[2] = ITE_4ZONE_EFFECT_STATIC;
    buf[3] = ITE_4ZONE_SPEED_DEFAULT;
    buf[4] = ITE_4ZONE_BRIGHTNESS_HIGH;

    for zone in 0..4 {
        let c = colors
            .get(zone)
            .or_else(|| colors.last())
            .copied()
            .unwrap_or(Rgb::BLACK);
        let off = 5 + zone * 3;
        buf[off] = c.r;
        buf[off + 1] = c.g;
        buf[off + 2] = c.b;
    }

    buf
}

fn scale_channel(val: u8, levels: u8) -> u8 {
    match levels {
        0 | 255 => val,
        _ => ((val as u16 * levels as u16 + 127) / 255) as u8,
    }
}

fn lamp_rgb(color: Rgb, lamp: Option<&LampInfo>) -> [u8; 3] {
    match lamp {
        Some(l) => [
            scale_channel(color.r, l.red_levels),
            scale_channel(color.g, l.green_levels),
            scale_channel(color.b, l.blue_levels),
        ],
        None => [color.r, color.g, color.b],
    }
}

impl KeyboardDevice {
    pub fn open_auto() -> Result<Self> {
        let devices = discover_devices();
        if devices.is_empty() {
            bail!(
                "No compatible RGB keyboard found \
                 (expected HID LampArray Usage Page 0x59 or Lenovo ITE 4-Zone 0xFF89/0xCC)"
            );
        }
        let mut last_err = None;
        for dev in devices {
            match Self::open_device(dev) {
                Ok(opened) => return Ok(opened),
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("Failed to open any RGB keyboard device")))
    }

    pub fn open_device(info: DiscoveredDevice) -> Result<Self> {
        let backend = HidBackend::open(&info.hidraw_path)?;

        match info.protocol {
            DeviceProtocol::LampArray => {
                let mut dev = Self {
                    backend,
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
            DeviceProtocol::Ite4Zone => {
                // ITE 8295 4-zone controllers have 4 fixed horizontal RGB zones across the keyboard.
                let normalized_lamps = default_4_zone_layout();
                let raw_lamps = (0..4u16)
                    .map(|id| LampInfo {
                        id,
                        pos_x_um: (id as u32) * 90_000 + 45_000,
                        pos_y_um: 60_000,
                        pos_z_um: 0,
                        update_latency_us: 16_000,
                        purposes: 1,
                        red_levels: 255,
                        green_levels: 255,
                        blue_levels: 255,
                        intensity_levels: 2,
                        is_programmable: 1,
                    })
                    .collect();

                Ok(Self {
                    backend,
                    info,
                    attrs: ArrayAttributes {
                        lamp_count: 4,
                        width_um: 360_000,
                        height_um: 120_000,
                        depth_um: 0,
                        kind: 1,
                        min_update_interval_us: 16_000,
                    },
                    raw_lamps,
                    normalized_lamps,
                    autonomous: true,
                })
            }
        }
    }

    fn read_array_attributes(&self) -> Result<ArrayAttributes> {
        let mut buf = [0u8; 23];
        buf[0] = REPORT_ID_ATTRIBUTES;
        self.backend.get_feature(&mut buf)?;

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
            if self.backend.set_feature(&req).is_err() {
                break;
            }

            let mut resp = [0u8; 29];
            resp[0] = REPORT_ID_LAMP_ATTR_RESP;
            if self.backend.get_feature(&mut resp).is_err() {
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
        match self.info.protocol {
            DeviceProtocol::LampArray => {
                let buf = [REPORT_ID_CONTROL, if autonomous { 1 } else { 0 }];
                self.backend.set_feature(&buf)?;
                self.autonomous = autonomous;
                Ok(())
            }
            DeviceProtocol::Ite4Zone => {
                // ITE 8295 does not lock out Fn+Space; simply stop pushing frames in autonomous mode.
                self.autonomous = autonomous;
                Ok(())
            }
        }
    }

    /// Push per-zone RGB colors to the keyboard using the detected hardware protocol.
    pub fn set_zone_colors(&mut self, colors: &[Rgb]) -> Result<()> {
        match self.info.protocol {
            DeviceProtocol::LampArray => {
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

                    for (i, &color) in colors[start..end].iter().enumerate() {
                        let lamp_id = self
                            .normalized_lamps
                            .get(start + i)
                            .map(|l| l.id)
                            .unwrap_or((start + i) as u16);
                        let id_off = 3 + i * 2;
                        buf[id_off..id_off + 2].copy_from_slice(&lamp_id.to_le_bytes());

                        let col_off = 19 + i * 4;
                        buf[col_off..col_off + 3]
                            .copy_from_slice(&lamp_rgb(color, self.raw_lamps.get(start + i)));
                        buf[col_off + 3] = 0xFF;
                    }

                    self.backend.set_feature(&buf)?;
                }
                Ok(())
            }
            DeviceProtocol::Ite4Zone => {
                self.autonomous = false;
                let buf = build_ite_4zone_report(colors);
                self.backend.set_feature(&buf)?;
                Ok(())
            }
        }
    }

    /// Fast single-packet solid fill across all zones.
    pub fn set_all_solid(&mut self, color: Rgb) -> Result<()> {
        match self.info.protocol {
            DeviceProtocol::LampArray => {
                if self.autonomous {
                    self.set_autonomous(false)?;
                }
                if self.attrs.lamp_count == 0 {
                    return Ok(());
                }
                let ids = self.raw_lamps.iter().map(|lamp| lamp.id);
                let start_id = ids.clone().min().unwrap_or(0);
                let end_id = ids.max().unwrap_or(self.attrs.lamp_count - 1);
                let mut buf = [0u8; 10];
                buf[0] = REPORT_ID_RANGE_UPDATE;
                buf[1] = LAMP_UPDATE_COMPLETE;
                buf[2..4].copy_from_slice(&start_id.to_le_bytes());
                buf[4..6].copy_from_slice(&end_id.to_le_bytes());
                buf[6..9].copy_from_slice(&lamp_rgb(color, self.raw_lamps.first()));
                buf[9] = 0xFF;
                self.backend.set_feature(&buf)?;
                Ok(())
            }
            DeviceProtocol::Ite4Zone => {
                self.autonomous = false;
                let buf = build_ite_4zone_report(&[color; 4]);
                self.backend.set_feature(&buf)?;
                Ok(())
            }
        }
    }

    pub fn lamp_count(&self) -> usize {
        self.attrs.lamp_count as usize
    }

    pub fn protocol(&self) -> DeviceProtocol {
        self.info.protocol
    }
}

impl Drop for KeyboardDevice {
    fn drop(&mut self) {
        // Restore autonomous firmware control on LampArray if we exit cleanly while holding host control
        if !self.autonomous && self.info.protocol == DeviceProtocol::LampArray {
            let _ = self.set_autonomous(true);
        }
    }
}

fn normalize_lamp_positions(attrs: &ArrayAttributes, raw: &[LampInfo]) -> Vec<LampPos> {
    let count = attrs.lamp_count as usize;
    if raw.len() != count || count == 0 {
        return fallback_grid(count.max(24), raw);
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
        return fallback_grid(count, raw);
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

fn fallback_grid(count: usize, raw: &[LampInfo]) -> Vec<LampPos> {
    // Missing coordinates do not invalidate reported lamp IDs.
    let mut grid = grid_positions(count);
    for (pos, lamp) in grid.iter_mut().zip(raw) {
        pos.id = lamp.id;
    }
    grid
}

fn grid_positions(count: usize) -> Vec<LampPos> {
    if count == 24 {
        return default_24_zone_layout();
    }
    if count == 4 {
        return default_4_zone_layout();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_lamparray_descriptor() {
        let desc = [0x05, 0x59, 0x09, 0x01, 0xa1, 0x01, 0xc0];
        assert_eq!(
            detect_protocol_from_descriptor(0x048d, &desc),
            Some(DeviceProtocol::LampArray)
        );
        // Any vendor with HID LampArray should also be detected
        assert_eq!(
            detect_protocol_from_descriptor(0x1234, &desc),
            Some(DeviceProtocol::LampArray)
        );
    }

    #[test]
    fn detects_ite_4zone_descriptor_and_ignores_non_rgb_interfaces() {
        // Real descriptor prefix from Lenovo LOQ 15IRX9 (048d:c993) hidraw0
        let hidraw0_desc = [
            0x06, 0x89, 0xff, 0x09, 0x10, 0xa1, 0x01, 0x85, 0x5a, 0x09, 0x01, 0xc0, 0x06, 0x89,
            0xff, 0x09, 0xcc, 0xa1, 0x01, 0x85, 0xcc, 0x09, 0x01, 0x15, 0x00, 0x26, 0xff, 0x00,
            0x75, 0x08, 0x95, 0x20, 0xb1, 0x00, 0xc0,
        ];
        assert_eq!(
            detect_protocol_from_descriptor(0x048d, &hidraw0_desc),
            Some(DeviceProtocol::Ite4Zone)
        );

        // Real descriptor from 048d:c993 hidraw1 (no 0xFF89 / 0xCC)
        let hidraw1_desc = [
            0x06, 0xc2, 0xff, 0x09, 0x04, 0xa1, 0x01, 0x15, 0x00, 0x26, 0xff, 0x00, 0x95, 0x40,
            0x75, 0x08, 0x09, 0x02, 0xb1, 0x02, 0x09, 0x04, 0x91, 0x02, 0xc0,
        ];
        assert_eq!(detect_protocol_from_descriptor(0x048d, &hidraw1_desc), None);

        // Real descriptor prefix from 048d:c996 hidraw2 (has 0xFF89/0x5A but no 0xCC)
        let hidraw2_desc = [
            0x06, 0x89, 0xff, 0x09, 0x10, 0xa1, 0x01, 0x85, 0x5a, 0x09, 0x01, 0x15, 0x00, 0x26,
            0xff, 0x00, 0x75, 0x08, 0x95, 0x10, 0xb1, 0x00, 0xc0,
        ];
        assert_eq!(detect_protocol_from_descriptor(0x048d, &hidraw2_desc), None);
    }

    #[test]
    fn builds_valid_33_byte_ite_4zone_report() {
        let colors = [
            Rgb::new(0x11, 0x22, 0x33),
            Rgb::new(0x44, 0x55, 0x66),
            Rgb::new(0x77, 0x88, 0x99),
            Rgb::new(0xaa, 0xbb, 0xcc),
        ];
        let pkt = build_ite_4zone_report(&colors);
        assert_eq!(pkt.len(), 33);
        assert_eq!(&pkt[0..5], &[0xcc, 0x16, 0x01, 0x01, 0x02]);
        assert_eq!(
            &pkt[5..17],
            &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc]
        );
        assert!(pkt[17..].iter().all(|&b| b == 0));
    }

    #[test]
    fn default_4_zone_layout_spans_horizontally() {
        let layout = default_4_zone_layout();
        assert_eq!(layout.len(), 4);
        assert!((layout[0].nx - 0.125).abs() < 1e-5);
        assert!((layout[1].nx - 0.375).abs() < 1e-5);
        assert!((layout[2].nx - 0.625).abs() < 1e-5);
        assert!((layout[3].nx - 0.875).abs() < 1e-5);
        assert!(layout.iter().all(|l| (l.ny - 0.5).abs() < 1e-5));
    }

    #[test]
    fn descriptor_skips_payloads_and_truncated_items() {
        for desc in [
            &[0x46, 0x05, 0x59][..],
            &[0x47, 0x05, 0x59, 0, 0],
            &[0x06, 0x89, 0xff, 0x46, 0x85, 0xcc],
            &[0xfe, 2, 0xaa, 0x05, 0x59],
            &[0xfe, 3, 0xaa, 0x05, 0x59],
            &[0xfe, 0],
            &[0x47, 0x05, 0x59],
        ] {
            assert_eq!(detect_protocol_from_descriptor(LOQ_VID, desc), None);
        }
        let desc = [0xfe, 2, 0xaa, 0x05, 0x59, 0x06, 0x89, 0xff, 0x85, 0xcc];
        assert_eq!(
            detect_protocol_from_descriptor(LOQ_VID, &desc),
            Some(DeviceProtocol::Ite4Zone)
        );
        assert_eq!(detect_protocol_from_descriptor(1, &desc), None);
        let both = [0x85, 0xcc, 0x06, 0x89, 0xff, 0x07, 0x59, 0, 0, 0];
        assert_eq!(
            detect_protocol_from_descriptor(LOQ_VID, &both),
            Some(DeviceProtocol::LampArray)
        );
    }

    #[test]
    fn scales_channels_with_rounding() {
        assert_eq!(scale_channel(128, 0), 128);
        assert_eq!(scale_channel(128, 255), 128);
        assert_eq!(scale_channel(128, 15), 8);
        assert_eq!(scale_channel(127, 15), 7);
        assert_eq!(scale_channel(255, 100), 100);
        assert_eq!(scale_channel(128, 100), 50);
        assert_eq!(scale_channel(0, 100), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn udev_grants_session_access_without_wheel() {
        let rules = udev_rule_content();
        assert!(!rules.contains(r#"GROUP="wheel""#));
        assert!(rules.contains(r#"MODE="0660", TAG+="uaccess""#));
    }
}
