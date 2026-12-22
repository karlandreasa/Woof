//! Företräde för den som spelar. När ett skrivbord använder grafikkortet på riktigt får dess
//! container större del av processor och disk än de andra, så att t.ex. en spelinstallation på
//! en annan plats inte stör. Vikterna märks bara när det är trångt: annars får alla allt.

use std::collections::HashMap;
use std::process::Command;
use std::time::{Duration, Instant};

const NORMAL: u32 = 100;
const PLAYING: u32 = 1000;
/// Så mycket av grafikkortet (procent) ska ett enda program använda för att räknas som spel.
const GPU_PERCENT: u32 = 15;
/// Företrädet ligger kvar en stund, så att laddskärmar inte räknas som att spelet är slut.
const KEEP: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Priority {
    /// Containerns id per namn (`WoofSeat-<plats>_<lobby>`).
    ids: HashMap<String, String>,
    playing: HashMap<String, Instant>,
    applied: HashMap<String, u32>,
}

/// Processer som använder grafikkortet, ur `nvidia-smi pmon`. Xwayland räknas inte: den ritar
/// även vanliga fönster och video.
fn busy_pids(pmon: &str) -> Vec<u32> {
    pmon.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let load: u32 = f.get(3)?.parse().ok()?;
            (load >= GPU_PERCENT && *f.last()? != "Xwayland").then(|| f[1].parse().ok())?
        })
        .collect()
}

/// Containerns id ur `/proc/<pid>/cgroup`.
fn container_of(cgroup: &str) -> Option<&str> {
    let rest = cgroup.split("/libpod-").nth(1)?;
    rest.split_once(".scope").map(|(id, _)| id)
}

impl Priority {
    /// `containers`: skrivborden som körs. Returnerar de som bytt företräde (namn, spelar).
    pub fn tick(&mut self, containers: &[String]) -> Vec<(String, bool)> {
        self.ids.retain(|n, _| containers.contains(n));
        self.playing.retain(|n, _| containers.contains(n));
        self.applied.retain(|n, _| containers.contains(n));
        if containers.is_empty() {
            return vec![];
        }
        if containers.iter().any(|n| !self.ids.contains_key(n)) {
            self.find_ids(containers);
        }
        // Finns inte nvidia-smi (AMD, Intel) får alla samma företräde.
        let Ok(o) = Command::new("nvidia-smi")
            .args(["pmon", "-c", "1", "-s", "u"])
            .output()
        else {
            return vec![];
        };
        let now = Instant::now();
        for pid in busy_pids(&String::from_utf8_lossy(&o.stdout)) {
            let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
            let Some(id) = container_of(&cgroup) else {
                continue;
            };
            if let Some((name, _)) = self.ids.iter().find(|(_, i)| *i == id) {
                self.playing.insert(name.clone(), now);
            }
        }
        self.playing.retain(|_, t| now.duration_since(*t) < KEEP);
        let mut changed = vec![];
        for (name, id) in &self.ids {
            let playing = self.playing.contains_key(name);
            let weight = if playing { PLAYING } else { NORMAL };
            if *self.applied.get(name).unwrap_or(&NORMAL) == weight {
                continue;
            }
            let ok = Command::new("systemctl")
                .args(["set-property", "--runtime"])
                .arg(format!("libpod-{id}.scope"))
                .arg(format!("CPUWeight={weight}"))
                .arg(format!("IOWeight={weight}"))
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                self.applied.insert(name.clone(), weight);
                changed.push((name.clone(), playing));
            }
        }
        changed
    }

    pub fn anyone_playing(&self) -> bool {
        !self.playing.is_empty()
    }

    fn find_ids(&mut self, containers: &[String]) {
        let Ok(o) = Command::new("podman")
            .args(["ps", "--no-trunc", "--format", "{{.ID}} {{.Names}}"])
            .output()
        else {
            return;
        };
        for l in String::from_utf8_lossy(&o.stdout).lines() {
            if let Some((id, name)) = l.split_once(' ') {
                if containers.iter().any(|c| c == name) {
                    self.ids.insert(name.into(), id.into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hittar_spel_men_inte_fonster() {
        let s = "# gpu pid type sm mem enc dec jpg ofa command\n\
                 0 10 G 60 5 - - - - Xwayland\n\
                 0 11 G 54 25 - - - - spel.exe\n\
                 0 12 G - - - - - - gnome-software\n\
                 0 13 C+G 5 1 - - - - firefox\n";
        assert_eq!(busy_pids(s), vec![11]);
    }

    #[test]
    fn container_ur_cgroup() {
        assert_eq!(
            container_of("0::/machine.slice/libpod-abc123.scope/container\n"),
            Some("abc123")
        );
        assert_eq!(container_of("0::/user.slice\n"), None);
    }
}
