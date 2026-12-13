//! Read-only DRM telemetry. An Intel card is not a controllable NVIDIA/AMD GPU.
use std::{fmt, fs, path::Path};

#[derive(Clone, Debug)]
pub struct IntelGpu {
    pub clock_mhz: Option<u32>,
    pub temperature_c: Option<f32>,
}

impl IntelGpu {
    pub fn read(root: &Path) -> Option<Self> {
        let mut cards: Vec<_> = fs::read_dir(root)
            .ok()?
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let index = name.to_str()?.strip_prefix("card")?.parse::<u32>().ok()?;
                Some((index, entry.path()))
            })
            .collect();
        cards.sort();
        for (_, card) in cards {
            let device = card.join("device");
            if !fs::read_to_string(device.join("vendor")).is_ok_and(|v| v.trim() == "0x8086") {
                continue;
            }
            let clock_mhz = [
                "gt/gt0/rps_act_freq_mhz",
                "gt_act_freq_mhz",
                "device/tile0/gt0/freq0/act_freq",
            ]
            .iter()
            .find_map(|path| {
                fs::read_to_string(card.join(path))
                    .ok()?
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|v| *v <= 20_000)
            });
            let temperature_c = fs::read_dir(device.join("hwmon"))
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| {
                    fs::read_to_string(entry.path().join("temp1_input"))
                        .ok()?
                        .trim()
                        .parse::<i32>()
                        .ok()
                })
                .filter(|v| (-30_000..=150_000).contains(v))
                .max()
                .map(|v| v as f32 / 1000.0);
            return Some(Self {
                clock_mhz,
                temperature_c,
            });
        }
        None
    }
}

impl fmt::Display for IntelGpu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Intel Graphics (мониторинг)")?;
        if let Some(mhz) = self.clock_mhz {
            write!(f, "\n  Частота: {mhz} MHz")?;
        }
        if let Some(temp) = self.temperature_c {
            write!(f, "\n  Температура: {temp:.1}°C")?;
        }
        if self.clock_mhz.is_none() && self.temperature_c.is_none() {
            write!(f, "\n  Датчики недоступны")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drm_selects_intel_cards_only_and_never_invents_missing_sensors() {
        let root = std::env::temp_dir().join(format!("zenflow-drm-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for card in ["card1", "card0-DP-1", "renderD128"] {
            let path = root.join(card);
            fs::create_dir_all(path.join("device/hwmon/hwmon2")).unwrap();
            fs::write(path.join("device/vendor"), "0x8086\n").unwrap();
            fs::write(path.join("gt_act_freq_mhz"), "900\n").unwrap();
        }
        let card = root.join("card1");
        let temp = card.join("device/hwmon/hwmon2/temp1_input");
        fs::write(&temp, "51000").unwrap();
        let gpu = IntelGpu::read(&root).unwrap();
        assert_eq!(gpu.clock_mhz, Some(900));
        assert_eq!(gpu.temperature_c, Some(51.0));
        fs::write(&temp, "NaN").unwrap();
        fs::remove_file(card.join("gt_act_freq_mhz")).unwrap();
        let gpu = IntelGpu::read(&root).unwrap();
        assert_eq!(gpu.temperature_c, None);
        assert_eq!(gpu.clock_mhz, None);
        let xe = card.join("device/tile0/gt0/freq0");
        fs::create_dir_all(&xe).unwrap();
        fs::write(xe.join("act_freq"), "1700").unwrap();
        assert_eq!(IntelGpu::read(&root).unwrap().clock_mhz, Some(1700));
        fs::write(card.join("device/vendor"), "0x1002").unwrap();
        let other = IntelGpu::read(&root);
        fs::remove_dir_all(root).unwrap();
        assert!(other.is_none());
    }
}
