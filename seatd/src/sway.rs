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

    /// (namn, beskrivning) för alla anslutna skärmar.
    pub fn outputs(&self) -> Result<Vec<(String, String)>> {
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
                (name, desc.split_whitespace().collect::<Vec<_>>().join(" "))
            })
            .collect())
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
            "exec gst-launch-1.0 -q unixfdsrc socket-path={video_socket} ! \
             queue max-size-buffers=1 leaky=downstream ! waylandsink sync=false"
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
