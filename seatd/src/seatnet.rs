//! Platsernas nätverk. Podman ber om adress med containerns id som DHCP-identitet, så ett nytt
//! skrivbord får en ny adress vid varje start, även med samma MAC, och routerns adresser tar
//! slut. Varje plats har därför en liten Podman-pod som bara håller nätverket. Den finns kvar
//! mellan starterna, så platsen behåller id, MAC och adress.

use anyhow::{Context, Result};
use std::process::Command;

/// Podman via dess systemtjänst. Det som startas direkt från woof-seatd hör till woof-seatd i
/// systemd och dödas när tjänsten startas om; skrivborden skulle då tappa nätverket.
pub fn podman_service() -> Command {
    let mut c = Command::new("podman");
    c.args(["--url", "unix:///run/podman/podman.sock"]);
    c
}

fn pod(seat: &str) -> String {
    format!("woof-nat-{seat}")
}

fn podman(args: &[&str]) -> Result<String> {
    let o = podman_service().args(args).output()?;
    anyhow::ensure!(
        o.status.success(),
        "podman {}: {}",
        args[..2].join(" "),
        String::from_utf8_lossy(&o.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn infra_id(seat: &str) -> Result<String> {
    let id = podman(&[
        "pod",
        "inspect",
        &pod(seat),
        "--format",
        "{{.InfraContainerID}}",
    ])?;
    anyhow::ensure!(!id.is_empty(), "platsens nätverksdel saknas");
    Ok(id)
}

/// Startar platsens nätverk och ger det `NetworkMode` som skrivbordet ska använda.
pub fn start(seat: &str, network: &str, mac: &str) -> Result<String> {
    let id = match infra_id(seat) {
        Ok(id) => id,
        Err(_) => {
            // Rester (t.ex. om nätverket gjorts om efter byte av nätverkskort) tas bort först.
            remove(seat);
            podman(&[
                "pod",
                "create",
                "--name",
                &pod(seat),
                "--share",
                "net",
                "--network",
                network,
                "--mac-address",
                mac,
            ])?;
            infra_id(seat)?
        }
    };
    podman(&["pod", "start", &pod(seat)]).context("platsen fick ingen egen nätverksadress")?;
    // "container:<id>" går inte: Podman kräver att skrivbordet då också hör till podden.
    let pid = podman(&["inspect", "--format", "{{.State.Pid}}", &id])?;
    anyhow::ensure!(
        !pid.is_empty() && pid != "0",
        "platsens nätverksdel körs inte"
    );
    Ok(format!("ns:/proc/{pid}/ns/net"))
}

/// Tar bort platsens nätverk (platsen är borttagen).
pub fn remove(seat: &str) {
    let _ = Command::new("podman")
        .args(["pod", "rm", "-f", "-i", "-t", "1", &pod(seat)])
        .output();
}
