//! Styr värdens Sway via swaymsg: lista skärmar och visa varje plats i helskärm på sin skärm.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

/// Sways IPC-socket ligger under /run/user/<uid>/sway-ipc.<uid>.<pid>.sock.
pub fn find_socket() -> Option<PathBuf> {
    if let Ok(s) = std::env::var("SWAYSOCK") {
        return Some(PathBuf::from(s));
    }
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for user_dir in std::fs::read_dir("/run/user").ok()?.flatten() {
        if let Ok(entries) = std::fs::read_dir(user_dir.path()) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with("sway-ipc.") && name.ends_with(".sock") {
                    let mtime = e
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    found.push((mtime, e.path()));
                }
            }
        }
    }
    found.sort();
    found.pop().map(|(_, p)| p)
}

/// Ett läge som en skärm stödjer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    /// Uppdateringsfrekvens i tusendels Hz, som Sway anger den (119991 = 119,991 Hz).
    pub mhz: u32,
}

impl Mode {
    /// Avrundad till hela Hz (119,991 -> 120), så som platsens inställning anges.
    pub fn hz(&self) -> u32 {
        (self.mhz + 500) / 1000
    }

    fn from_json(m: &Value) -> Option<Self> {
        let n = |k: &str| m[k].as_u64().filter(|v| *v > 0).map(|v| v as u32);
        Some(Self {
            width: n("width")?,
            height: n("height")?,
            mhz: n("refresh").unwrap_or(60_000),
        })
    }
}

#[derive(Debug, Clone)]
pub struct Output {
    pub name: String,
    pub desc: String,
    /// Skärmens lägen i dess egen ordning: det första är skärmens egen upplösning.
    pub modes: Vec<Mode>,
}

/// Högsta uppdateringsfrekvens som väljs automatiskt (samma gräns som i inställningarna).
const MAX_AUTO_HZ: u32 = 240;

/// Platsens verkliga läge. 0 betyder automatiskt: skärmens egen upplösning respektive den
/// högsta frekvensen för upplösningen. Utan skärm: 1920x1080 respektive 60 Hz.
pub fn resolve_mode(width: u32, height: u32, hz: u32, modes: &[Mode]) -> (u32, u32, u32) {
    let (w, h) = if width == 0 || height == 0 {
        modes
            .first()
            .map(|m| (m.width, m.height))
            .unwrap_or((1920, 1080))
    } else {
        (width, height)
    };
    let hz = if hz == 0 {
        modes
            .iter()
            .filter(|m| (m.width, m.height) == (w, h))
            .map(Mode::hz)
            .filter(|x| *x <= MAX_AUTO_HZ)
            .max()
            .unwrap_or(60)
    } else {
        hz
    };
    (w, h, hz)
}

/// Skärmläget som passar platsens läge: samma upplösning och närmaste frekvens.
/// None om skärmen saknar upplösningen (då skalas bilden till skärmens nuvarande läge).
pub fn closest_mode(width: u32, height: u32, hz: u32, modes: &[Mode]) -> Option<Mode> {
    modes
        .iter()
        .filter(|m| (m.width, m.height) == (width, height))
        .min_by_key(|m| m.mhz.abs_diff(hz * 1000))
        .copied()
}

impl Output {
    /// Kontakt och skärm, utan läget (det ändras när Woof ställer in skärmen).
    pub fn id(&self) -> String {
        let monitor = self.desc.rsplit_once(" (").map_or("", |(m, _)| m);
        format!("{} {monitor}", self.name)
    }
}

pub struct Sway {
    socket: PathBuf,
}

impl Sway {
    pub fn connect() -> Result<Self> {
        let socket =
            find_socket().ok_or_else(|| anyhow!("hittar ingen körande Sway (sway-ipc-socket)"))?;
        let s = Self { socket };
        s.msg(&["-t", "get_version"])?;
        Ok(s)
    }

    fn msg(&self, args: &[&str]) -> Result<String> {
        let out = Command::new("swaymsg")
            .env("SWAYSOCK", &self.socket)
            .args(args)
            .output()
            .context("kunde inte köra swaymsg")?;
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        if !out.status.success() {
            bail!(
                "swaymsg {:?} misslyckades: {}{}",
                args,
                stdout,
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(stdout)
    }

    pub fn command(&self, cmd: &str) -> Result<()> {
        let out = self.msg(&[cmd])?;
        if let Ok(Value::Array(results)) = serde_json::from_str::<Value>(&out) {
            for r in results {
                if r["success"] == Value::Bool(false) {
                    bail!("sway vägrade '{cmd}': {}", r["error"]);
                }
            }
        }
        Ok(())
    }

    /// Alla anslutna skärmar.
    pub fn outputs(&self) -> Result<Vec<Output>> {
        let v: Value = serde_json::from_str(&self.msg(&["-t", "get_outputs", "-r"])?)?;
        Ok(v.as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|o| {
                let name = o["name"].as_str().unwrap_or("").to_string();
                let desc = format!(
                    "{} {} {} ({}x{})",
                    o["make"].as_str().unwrap_or(""),
                    o["model"].as_str().unwrap_or(""),
                    o["serial"].as_str().unwrap_or(""),
                    o["current_mode"]["width"],
                    o["current_mode"]["height"],
                );
                let mut modes: Vec<Mode> = o["modes"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Mode::from_json).collect())
                    .unwrap_or_default();
                if modes.is_empty() {
                    modes.extend(Mode::from_json(&o["current_mode"]));
                }
                Output {
                    name,
                    desc: desc.split_whitespace().collect::<Vec<_>>().join(" "),
                    modes,
                }
            })
            .collect())
    }

    /// Ställer in skärmens upplösning och uppdateringsfrekvens.
    pub fn set_output_mode(&self, output: &str, m: Mode) -> Result<()> {
        self.command(&format!(
            "output {output} mode {}x{}@{}.{:03}Hz",
            m.width,
            m.height,
            m.mhz / 1000,
            m.mhz % 1000
        ))
    }

    /// Låter skärmen följa bildernas takt (FreeSync/G-Sync Compatible). Skärmar som saknar
    /// stöd ignorerar det.
    pub fn set_adaptive_sync(&self, output: &str, on: bool) -> Result<()> {
        self.command(&format!(
            "output {output} adaptive_sync {}",
            if on { "on" } else { "off" }
        ))
    }

    /// Tänder eller släcker en skärm (DPMS).
    pub fn set_output_power(&self, output: &str, on: bool) -> Result<()> {
        self.command(&format!(
            "output {output} power {}",
            if on { "on" } else { "off" }
        ))
    }

    /// Stänger platsens visarfönster (om det finns kvar).
    pub fn close_workspace(&self, workspace: &str) -> Result<()> {
        let _ = self.command(&format!("[workspace=\"^{workspace}$\"] kill"));
        Ok(())
    }

    /// Finns det något fönster på arbetsytan?
    pub fn workspace_has_window(&self, workspace: &str) -> Result<bool> {
        let tree: Value = serde_json::from_str(&self.msg(&["-t", "get_tree", "-r"])?)?;
        Ok(find_workspace(&tree, workspace)
            .map(has_window)
            .unwrap_or(false))
    }

    /// Startar visaren för en plats på en viss skärm, på en egen arbetsyta.
    pub fn launch_viewer(&self, workspace: &str, output: &str, video_socket: &str) -> Result<()> {
        self.command(&format!("workspace {workspace} output {output}"))?;
        self.command(&format!("focus output {output}"))?;
        self.command(&format!("workspace {workspace}"))?;
        // Okodade bildrutor från Wolf via unixfd, rakt in i ett Wayland-fönster.
        let viewer = format!(
            "exec env GST_GL_WINDOW=wayland GST_GL_PLATFORM=egl gst-launch-1.0 -q \
             cudaipcsrc address={video_socket} ! \
             queue max-size-buffers=1 leaky=downstream ! cudadownload ! \
             glimagesink sync=false"
        );
        self.command(&viewer)
    }
}

fn find_workspace<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    if node["type"] == "workspace" && node["name"] == name {
        return Some(node);
    }
    for key in ["nodes", "floating_nodes"] {
        if let Some(children) = node[key].as_array() {
            for c in children {
                if let Some(found) = find_workspace(c, name) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn has_window(node: &Value) -> bool {
    for key in ["nodes", "floating_nodes"] {
        if let Some(children) = node[key].as_array() {
            for c in children {
                if c["pid"].is_number() || has_window(c) {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes() -> Vec<Mode> {
        [
            (3440, 1440, 59973),
            (3440, 1440, 119991),
            (3440, 1440, 99982),
            (1920, 1080, 59939),
            (1920, 1080, 50000),
        ]
        .map(|(width, height, mhz)| Mode { width, height, mhz })
        .to_vec()
    }

    #[test]
    fn auto_mode_is_native_and_fastest() {
        assert_eq!(resolve_mode(0, 0, 0, &modes()), (3440, 1440, 120));
        assert_eq!(resolve_mode(1920, 1080, 0, &modes()), (1920, 1080, 60));
        assert_eq!(resolve_mode(0, 0, 100, &modes()), (3440, 1440, 100));
        assert_eq!(resolve_mode(2560, 1440, 75, &modes()), (2560, 1440, 75));
        assert_eq!(resolve_mode(0, 0, 0, &[]), (1920, 1080, 60));
    }

    #[test]
    fn closest_mode_needs_same_resolution() {
        let m = closest_mode(3440, 1440, 120, &modes()).unwrap();
        assert_eq!(m.mhz, 119991);
        assert_eq!(closest_mode(1920, 1080, 144, &modes()).unwrap().mhz, 59939);
        assert_eq!(closest_mode(2560, 1440, 60, &modes()), None);
    }
}
