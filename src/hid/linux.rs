use super::{
    detect_protocol_from_descriptor, DiscoveredDevice, KNOWN_ITE_4ZONE_PIDS, LOQ_LAMPARRAY_PID,
    LOQ_VID,
};
use anyhow::{bail, Context, Result};
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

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

/// Discover all compatible Lenovo RGB / HID LampArray hidraw devices under /sys/class/hidraw.
pub(super) fn enumerate() -> Vec<DiscoveredDevice> {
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

        let uevent = fs::read_to_string(sys_dev.join("uevent")).unwrap_or_default();
        let mut name = String::from("HID RGB Keyboard");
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

        let Some(protocol) = detect_protocol_from_descriptor(vid, &desc) else {
            continue;
        };

        let hidraw_path = PathBuf::from("/dev").join(hidraw_name);
        found.push(DiscoveredDevice {
            hidraw_path,
            name,
            vid,
            pid,
            protocol,
        });
    }

    found
}

pub(super) struct HidBackend {
    file: File,
}

impl HidBackend {
    pub(super) fn open(path: &Path) -> Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)
            .with_context(|| format!("Cannot open {}. Run `loq-ambience install-udev --apply` to grant hidraw permissions", path.display()))?;
        Ok(Self { file })
    }

    pub(super) fn get_feature(&self, buf: &mut [u8]) -> Result<()> {
        let fd = self.file.as_raw_fd();
        let ret = unsafe { libc::ioctl(fd, hidiocgfeature(buf.len()), buf.as_mut_ptr()) };
        if ret < 0 {
            let err = std::io::Error::last_os_error();
            bail!("HIDIOCGFEATURE (report 0x{:02x}) failed: {}", buf[0], err);
        }
        Ok(())
    }

    pub(super) fn set_feature(&self, buf: &[u8]) -> Result<()> {
        let fd = self.file.as_raw_fd();
        let ret = unsafe { libc::ioctl(fd, hidiocsfeature(buf.len()), buf.as_ptr()) };
        if ret < 0 {
            let err = std::io::Error::last_os_error();
            bail!("HIDIOCSFEATURE (report 0x{:02x}) failed: {}", buf[0], err);
        }
        Ok(())
    }
}

pub fn udev_rule_content() -> String {
    let mut rules = String::new();
    rules.push_str("# Lenovo LOQ ITE 8258 RGB Keyboard (24-zone HID LampArray)\n");
    rules.push_str(&format!(
        "SUBSYSTEM==\"hidraw\", ATTRS{{idVendor}}==\"{:04x}\", ATTRS{{idProduct}}==\"{:04x}\", MODE=\"0660\", TAG+=\"uaccess\"\n",
        LOQ_VID, LOQ_LAMPARRAY_PID
    ));
    rules
        .push_str("\n# Lenovo LOQ / Legion / IdeaPad Gaming ITE 8295 RGB Keyboards (4-zone RGB)\n");
    for &pid in KNOWN_ITE_4ZONE_PIDS {
        rules.push_str(&format!(
            "SUBSYSTEM==\"hidraw\", ATTRS{{idVendor}}==\"{:04x}\", ATTRS{{idProduct}}==\"{:04x}\", MODE=\"0660\", TAG+=\"uaccess\"\n",
            LOQ_VID, pid
        ));
    }

    // Also include any other detected compatible RGB keyboard on this machine
    let mut extras = Vec::new();
    for dev in super::discover_devices() {
        let already_known = dev.vid == LOQ_VID
            && (dev.pid == LOQ_LAMPARRAY_PID || KNOWN_ITE_4ZONE_PIDS.contains(&dev.pid));
        if !already_known && !extras.contains(&(dev.vid, dev.pid)) {
            extras.push((dev.vid, dev.pid));
        }
    }
    if !extras.is_empty() {
        rules.push_str("\n# Auto-detected compatible RGB keyboard(s) on this system\n");
        for (vid, pid) in extras {
            rules.push_str(&format!(
                "SUBSYSTEM==\"hidraw\", ATTRS{{idVendor}}==\"{:04x}\", ATTRS{{idProduct}}==\"{:04x}\", MODE=\"0660\", TAG+=\"uaccess\"\n",
                vid, pid
            ));
        }
    }

    rules
}

pub fn udev_rule_path() -> &'static Path {
    Path::new("/etc/udev/rules.d/60-loq-ambience.rules")
}
