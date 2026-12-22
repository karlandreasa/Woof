//! AirPlay 2-mottagare per plats: shairport-syncs officiella avbildning i en egen container
//! bredvid skrivbordet. Den delar skrivbordets nätverk (AirPlay 2 kräver egen IP-adress) och
//! spelar i skrivbordets ljudserver, så att den syns som ett eget program i ljudmixern.

use crate::{seatnet, wolf};
use anyhow::{Context, Result};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const IMAGE: &str = "docker.io/mikebrady/shairport-sync:latest";
/// Där skrivbordets ljudserver lägger sin extra adress (se apps/xfce/50-woof-pulse.conf).
const IN_CONTAINER: &str = "/run/woof-ljud";

/// En igångsatt mottagare.
pub struct Receiver {
    pub lobby: String,
    pid: String,
}

impl Receiver {
    pub fn alive(&self) -> bool {
        Path::new("/proc").join(&self.pid).exists()
    }
}

fn dir(run_dir: &Path, seat: &str) -> PathBuf {
    run_dir.join("ljud").join(seat)
}

/// Skapar mappen som skrivbordet och mottagaren delar och ger monteringen till Wolf.
pub fn seat_mount(run_dir: &Path, seat: &str) -> Result<String> {
    let d = dir(run_dir, seat);
    std::fs::create_dir_all(&d).with_context(|| format!("kan inte skapa {}", d.display()))?;
    // Skrivbordets användare (inte root) skapar adressen där.
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o777))?;
    for old in ["native", "mikrofon"] {
        let _ = std::fs::remove_file(d.join(old));
    }
    Ok(format!("{}:{IN_CONTAINER}:rw", d.display()))
}

/// Har skrivbordet en egen ljudserver? (Bara Woofs avbildning har det.)
pub fn seat_has_audio(run_dir: &Path, seat: &str) -> bool {
    dir(run_dir, seat).join("native").exists()
}

pub fn container(seat: &str) -> String {
    format!("WoofAirplay-{seat}")
}

pub fn stop(seat: &str) {
    let _ = Command::new("podman")
        .args(["rm", "-f", "-i", "-t", "1", &container(seat)])
        .output();
}

fn podman(args: &[&str]) -> Result<String> {
    let o = seatnet::podman_service().args(args).output()?;
    anyhow::ensure!(
        o.status.success(),
        "podman {}: {}",
        args[0],
        String::from_utf8_lossy(&o.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Tiden från skrivbordets mixer till det riktiga ljudkortet. Uppmätt på testmaskinen (ca 40 ms
/// till Wolfs mixer och 40 ms därifrån). Mottagaren spelar så mycket tidigare, så att
/// platsen är i takt med andra AirPlay-högtalare. Moonlight-klienter hör ljudet senare.
const OUTPUT_DELAY_MS: u32 = 80;

const SHARED_AVAHI: [&str; 6] = [
    "-e",
    "ENABLE_AVAHI=0",
    "-v",
    "/run/dbus:/run/dbus",
    "-v",
    "/run/avahi-daemon:/run/avahi-daemon",
];

fn config(seat: &str) -> String {
    let offset = f64::from(OUTPUT_DELAY_MS) / -1000.0;
    // Fast id, så att telefoner känner igen platsen.
    let id = wolf::seat_mac(seat).replace(':', "");
    format!(
        "general = {{ name = \"{seat}\"; output_backend = \"pulseaudio\"; \
         airplay_device_id = 0x{id}L; audio_backend_latency_offset_in_seconds = {offset:.3}; }};\n\
         pulseaudio = {{ server = \"unix:{IN_CONTAINER}/native\"; application_name = \"AirPlay\"; }};\n"
    )
}

/// Startar mottagaren i skrivbordets nätverk. Nätverket anges med process-id och inte med
/// containernamn: annars blir mottagaren beroende av skrivbordet, som då inte går att ta bort.
/// `shared`: skrivborden saknar egna adresser (wifi). Mottagaren använder då datorns adress,
/// och bara en kan köras åt gången (AirPlay 2 har fasta portar).
pub fn start(run_dir: &Path, seat: &str, lobby: &str, shared: bool) -> Result<Receiver> {
    let desktop = format!("WoofSeat-{seat}_{lobby}");
    let pid = podman(&["inspect", "--format", "{{.State.Pid}}", &desktop])?;
    anyhow::ensure!(pid != "0" && !pid.is_empty(), "skrivbordet körs inte");
    let d = dir(run_dir, seat);
    std::fs::write(d.join("shairport.conf"), config(seat))?;
    let name = container(seat);
    let network = if shared {
        "host".to_string()
    } else {
        format!("ns:/proc/{pid}/ns/net")
    };
    let mount = format!("{}:{IN_CONTAINER}", d.display());
    let conf = format!("{IN_CONTAINER}/shairport.conf");
    let mut args = vec![
        "run",
        "-d",
        "--rm",
        "--replace",
        "--name",
        &name,
        "--security-opt",
        "label=disable",
        "--network",
        &network,
        "-v",
        &mount,
    ];
    if shared {
        // Datorn har redan en Avahi på samma adress: mottagaren annonseras genom den.
        args.extend(SHARED_AVAHI);
    }
    args.extend([IMAGE, "-c", &conf]);
    podman(&args)?;
    let pid = podman(&["inspect", "--format", "{{.State.Pid}}", &name])?;
    Ok(Receiver {
        lobby: lobby.to_string(),
        pid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_uses_the_seat_name_and_audio() {
        let c = config("plats1");
        assert!(c.contains("name = \"plats1\""));
        assert!(c.contains("unix:/run/woof-ljud/native"));
        assert!(c.contains("offset_in_seconds = -0.080;"));
        assert!(!c.contains("{{"));
    }
}
