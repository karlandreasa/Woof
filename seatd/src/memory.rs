//! Hur mycket arbetsminne och grafikminne som används, för webbgränssnittet och varningen när
//! det börjar ta slut. Intels grafik delar datorns arbetsminne och har inget eget att visa.

use serde::Serialize;
use std::path::Path;
use std::process::Command;

/// Varna från så här många procent, och sluta varna först under `CALM`, så att det inte hoppar.
const FULL: u64 = 90;
const CALM: u64 = 85;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Memory {
    pub name: String,
    pub used_mb: u64,
    pub total_mb: u64,
    pub full: bool,
}

impl Memory {
    fn new(name: impl Into<String>, used_mb: u64, total_mb: u64) -> Self {
        Self {
            name: name.into(),
            used_mb,
            total_mb,
            full: false,
        }
    }
}

fn ram(meminfo: &str) -> Option<Memory> {
    let kb = |key: &str| -> Option<u64> {
        let line = meminfo.lines().find(|l| l.starts_with(key))?;
        line.split_whitespace().nth(1)?.parse().ok()
    };
    let (total, available) = (kb("MemTotal:")?, kb("MemAvailable:")?);
    Some(Memory::new(
        "Arbetsminne",
        total.saturating_sub(available) / 1024,
        total / 1024,
    ))
}

/// Svaret från `nvidia-smi --query-gpu=name,memory.used,memory.total`.
fn nvidia(csv: &str) -> Vec<Memory> {
    csv.lines()
        .filter_map(|l| {
            let mut f = l.rsplitn(3, ',').map(str::trim);
            let (total, used, name) = (f.next()?, f.next()?, f.next()?);
            Some(Memory::new(
                format!(
                    "Grafikminne ({})",
                    name.trim_start_matches("NVIDIA GeForce ")
                ),
                used.parse().ok()?,
                total.parse().ok()?,
            ))
        })
        .collect()
}

/// AMD-korten (drivrutinen amdgpu) visar sitt minne som filer.
fn amd(drm: &Path) -> Vec<Memory> {
    let mut v: Vec<_> = std::fs::read_dir(drm)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            // card0, men inte dess utgångar (card0-DP-1).
            if !name.starts_with("card") || name.contains('-') || asleep(&e.path().join("device")) {
                return None;
            }
            let mb = |f: &str| -> Option<u64> {
                let t = std::fs::read_to_string(e.path().join("device").join(f)).ok()?;
                Some(t.trim().parse::<u64>().ok()? / (1024 * 1024))
            };
            Some(Memory::new(
                format!("Grafikminne (AMD, {name})"),
                mb("mem_info_vram_used")?,
                mb("mem_info_vram_total")?,
            ))
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// Ett sovande grafikkort i en bärbar dator ska inte väckas bara för att vi frågar.
fn asleep(device: &Path) -> bool {
    std::fs::read_to_string(device.join("power/runtime_status"))
        .is_ok_and(|s| s.trim() == "suspended")
}

fn nvidia_awake() -> bool {
    std::fs::read_dir("/sys/bus/pci/drivers/nvidia")
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().contains(':') && !asleep(&e.path()))
}

/// Läser av allt minne. `before` är förra avläsningen (för att varningen inte ska hoppa).
pub fn read(before: &[Memory]) -> Vec<Memory> {
    let mut v: Vec<Memory> = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|t| ram(&t))
        .into_iter()
        .collect();
    if nvidia_awake() {
        if let Ok(o) = Command::new("nvidia-smi")
            .args([
                "--query-gpu=name,memory.used,memory.total",
                "--format=csv,noheader,nounits",
            ])
            .output()
        {
            v.extend(nvidia(&String::from_utf8_lossy(&o.stdout)));
        }
    }
    v.extend(amd(Path::new("/sys/class/drm")));
    mark_full(&mut v, before);
    v
}

fn mark_full(now: &mut [Memory], before: &[Memory]) {
    for m in now {
        let was = before.iter().any(|b| b.name == m.name && b.full);
        let limit = if was { CALM } else { FULL };
        m.full = m.total_mb > 0 && m.used_mb * 100 >= m.total_mb * limit;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_parsed() {
        let r = ram("MemTotal:       20480000 kB\nMemFree: 1 kB\nMemAvailable:   10240000 kB\n");
        assert_eq!(r, Some(Memory::new("Arbetsminne", 10000, 20000)));
        assert_eq!(
            nvidia("NVIDIA GeForce RTX 3060, 476, 12288\nfel\nKort, med komma, 1, [N/A]\n"),
            [Memory::new("Grafikminne (RTX 3060)", 476, 12288)]
        );
    }

    #[test]
    fn amd_cards_are_read_unless_asleep() {
        let root = std::env::temp_dir().join(format!("woof-minne-{}", std::process::id()));
        for (card, status) in [
            ("card0", "active"),
            ("card1", "suspended"),
            ("card0-DP-1", ""),
        ] {
            let d = root.join(card).join("device");
            std::fs::create_dir_all(d.join("power")).unwrap();
            std::fs::write(d.join("power/runtime_status"), status).unwrap();
            std::fs::write(d.join("mem_info_vram_used"), "1048576000\n").unwrap();
            std::fs::write(d.join("mem_info_vram_total"), "8589934592\n").unwrap();
        }
        assert_eq!(
            amd(&root),
            [Memory::new("Grafikminne (AMD, card0)", 1000, 8192)]
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn warning_does_not_flicker() {
        let at = |used| vec![Memory::new("x", used, 100)];
        let mut a = at(89);
        mark_full(&mut a, &[]);
        assert!(!a[0].full);
        let mut b = at(90);
        mark_full(&mut b, &a);
        assert!(b[0].full);
        let mut c = at(86);
        mark_full(&mut c, &b);
        assert!(c[0].full);
        let mut d = at(84);
        mark_full(&mut d, &c);
        assert!(!d[0].full);
    }
}
