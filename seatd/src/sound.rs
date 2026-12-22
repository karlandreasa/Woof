//! Skrivbordets ljud till platsens ljudkort. En liten PipeWire-process per plats hämtar ljudet
//! från skrivbordets utgång i Wolfs mixer och spelar det på det riktiga ljudkortet.
//!
//! Ljudkortets klocka går aldrig exakt lika fort som datorns. PipeWire jämkar mjukt mellan dem.
//! Wolfs egen väg (interpipesrc till pulsesink) gör inte det: där växte fördröjningen utan
//! gräns, uppmätt till ca 15 ms i minuten.

use anyhow::{Context, Result};
use serde_json::Value;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Ljudvägen för en plats. Stoppas när den släpps.
pub struct Feed {
    pub lobby: String,
    pub sink: String,
    started: Instant,
    child: Child,
}

impl Feed {
    /// Lever processen, och spelar den (`playing`: från `playing()`)? Den får några sekunder
    /// på sig att komma igång.
    pub fn healthy(&mut self, seat: &str, playing: &[String]) -> bool {
        matches!(self.child.try_wait(), Ok(None))
            && (self.started.elapsed() < Duration::from_secs(8)
                || playing.contains(&node_name(seat)))
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn node_name(seat: &str) -> String {
    format!("woof-ljud-{seat}")
}

/// Namnen på alla ljudströmmar som spelas på värden.
pub fn playing() -> Result<Vec<String>> {
    let v: Value = serde_json::from_str(&crate::audio::pactl(&[
        "-f",
        "json",
        "list",
        "sink-inputs",
    ])?)?;
    Ok(v.as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|s| s["properties"]["node.name"].as_str().map(String::from))
        .collect())
}

fn config(seat: &str, lobby: &str, sink: &str, wolf_pid: &str) -> String {
    format!(
        r#"context.spa-libs = {{
    audio.convert.* = audioconvert/libspa-audioconvert
    support.* = support/libspa-support
}}
context.modules = [
    {{ name = libpipewire-module-rt args = {{ nice.level = -11 }} flags = [ ifexists nofail ] }}
    {{ name = libpipewire-module-protocol-native }}
    {{ name = libpipewire-module-client-node }}
    {{ name = libpipewire-module-adapter }}
    {{ name = libpipewire-module-pulse-tunnel args = {{
        tunnel.mode = source
        pulse.server.address = "unix:/proc/{wolf_pid}/root/run/user/wolf/pulse-socket"
        pulse.latency = 40
        target.object = "virtual_sink_{lobby}.monitor"
        audio.rate = 48000
        audio.channels = 2
        audio.position = [ FL FR ]
        stream.props = {{
            node.name = "{node}"
            node.description = "Woof {seat}"
            media.class = "Stream/Output/Audio"
            node.autoconnect = true
            node.dont-reconnect = true
            node.dont-fallback = true
            target.object = "{sink}"
        }}
    }} }}
]
"#,
        node = node_name(seat)
    )
}

pub fn start(run_dir: &Path, seat: &str, lobby: &str, sink: &str) -> Result<Feed> {
    let o = Command::new("podman")
        .args(["inspect", "--format", "{{.State.Pid}}", "wolf"])
        .output()?;
    let pid = String::from_utf8_lossy(&o.stdout).trim().to_string();
    anyhow::ensure!(!pid.is_empty() && pid != "0", "Wolf-containern körs inte");
    let conf = run_dir.join(format!("ljud-{seat}.conf"));
    std::fs::write(&conf, config(seat, lobby, sink, &pid))?;
    // Värdens PipeWire körs av samma användare som äger Pulse-adressen.
    let uid = std::fs::metadata("/run/woof/pulse/native")
        .context("värdens ljudserver körs inte")?
        .uid();
    let child = Command::new("pipewire")
        .arg("-c")
        .arg(&conf)
        .env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"))
        .env("PIPEWIRE_REMOTE", format!("/run/user/{uid}/pipewire-0"))
        .stdin(Stdio::null())
        .spawn()
        .context("kunde inte starta pipewire")?;
    Ok(Feed {
        lobby: lobby.into(),
        sink: sink.into(),
        started: Instant::now(),
        child,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_har_ratt_mal() {
        let c = config("plats1", "abc-1", "alsa_output.hdmi", "42");
        assert!(c.contains("unix:/proc/42/root/run/user/wolf/pulse-socket"));
        assert!(c.contains("target.object = \"virtual_sink_abc-1.monitor\""));
        assert!(c.contains("target.object = \"alsa_output.hdmi\""));
        // Försvinner utgången ska det bli tyst, inte spelas på standardutgången.
        assert!(c.contains("node.dont-fallback = true"));
        assert!(!c.contains("{{"));
    }
}
