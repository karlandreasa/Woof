//! Systemnära saker: uppdateringar (bootc/podman), dedup (bees) och lokal tid.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn run(cmd: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .with_context(|| format!("kunde inte köra {cmd}"))?;
    if !out.status.success() {
        bail!(
            "{cmd} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .lines()
                .last()
                .unwrap_or("fel")
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Minuter efter midnatt och dagnummer, i lokal tid.
pub fn local_time() -> (u32, i64) {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        (
            (tm.tm_hour * 60 + tm.tm_min) as u32,
            (t as i64 + tm.tm_gmtoff as i64) / 86400,
        )
    }
}

/// Är `now` (minuter) inom fönstret start..end (kan gå över midnatt)?
pub fn in_window(now: u32, start: u32, end: u32) -> bool {
    if start <= end {
        now >= start && now < end
    } else {
        now >= start || now < end
    }
}

// --- Uppdateringar ---------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize)]
pub struct SystemVersion {
    pub image: String,
    pub version: String,
    pub digest: String,
    /// En ny version är hämtad och används efter omstart.
    pub staged: Option<String>,
    /// En ny version finns i registret (enligt senaste kontroll).
    pub available: bool,
}

pub fn system_version() -> Result<SystemVersion> {
    let v: Value = serde_json::from_str(&run("bootc", &["status", "--format=json"])?)?;
    let booted = &v["status"]["booted"];
    let img = &booted["image"];
    let staged = &v["status"]["staged"];
    Ok(SystemVersion {
        image: img["image"]["image"].as_str().unwrap_or("").to_string(),
        version: img["version"].as_str().unwrap_or("").to_string(),
        digest: img["imageDigest"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(19)
            .collect(),
        staged: (!staged.is_null()).then(|| {
            staged["image"]["version"]
                .as_str()
                .unwrap_or("ny version")
                .to_string()
        }),
        available: !booted["cachedUpdate"].is_null(),
    })
}

/// Kollar om det finns en ny systemversion (hämtar bara metadata).
pub fn check_system_update() -> Result<bool> {
    run("bootc", &["upgrade", "--check"])?;
    Ok(system_version()?.available)
}

/// Hämtar en ny systemversion om det finns någon. Sant om en version väntar på omstart.
pub fn stage_system_update() -> Result<bool> {
    run("bootc", &["upgrade", "--quiet"])?;
    Ok(system_version()?.staged.is_some())
}

/// Uppdaterar Wolf (Quadlet med AutoUpdate=registry startas om om ny version finns)
/// och hämtar nya versioner av skrivbordsavbildningarna.
pub fn update_containers(images: &[String]) -> Vec<String> {
    let mut notes = Vec::new();
    match run(
        "podman",
        &["auto-update", "--format", "{{.Unit}} {{.Updated}}"],
    ) {
        Ok(out) => {
            for line in out.lines().filter(|l| l.ends_with("true")) {
                notes.push(format!("uppdaterad: {}", line.trim_end_matches(" true")));
            }
        }
        Err(e) => notes.push(format!("Wolf: {e:#}")),
    }
    for img in images {
        if let Err(e) = run("podman", &["pull", "-q", img]) {
            notes.push(format!("{img}: {e:#}"));
        }
    }
    notes
}

// --- Dedup (bees) ------------------------------------------------------------------

/// Filsystem och UUID för disken systemet körs från.
pub fn root_fs() -> (String, String) {
    for m in ["/sysroot", "/"] {
        if let Ok(out) = run("findmnt", &["-no", "FSTYPE,UUID", m]) {
            let mut it = out.split_whitespace();
            if let (Some(fs), Some(uuid)) = (it.next(), it.next()) {
                return (fs.to_string(), uuid.to_string());
            }
        }
    }
    (String::from("okänt"), String::new())
}

fn dedup_unit() -> Result<String> {
    let (fs, uuid) = root_fs();
    anyhow::ensure!(
        fs == "btrfs" && !uuid.is_empty(),
        "inte möjligt: filsystemet är {fs} (dedup kräver btrfs, se README)"
    );
    Ok(format!("beesd@{uuid}.service"))
}

pub fn set_timezone(tz: &str) -> Result<()> {
    let now = std::fs::read_link("/etc/localtime").unwrap_or_default();
    if now.ends_with(Path::new("zoneinfo").join(tz)) {
        return Ok(());
    }
    run("timedatectl", &["set-timezone", tz]).map(|_| ())
}

/// Skriver bees inställningar och stoppar det som körs. woof-seatd startar sedan bees med
/// `run_dedup` när ingen använder datorn, aldrig vid systemstart. Returnerar en statustext.
pub fn apply_dedup(enabled: bool, hash_mb: u32) -> Result<String> {
    let unit = match dedup_unit() {
        Ok(u) => u,
        Err(e) => return Ok(e.to_string()),
    };
    let _ = run("systemctl", &["disable", "--now", &unit]);
    if !enabled {
        return Ok("av".into());
    }
    std::fs::create_dir_all("/etc/bees")?;
    std::fs::write(
        "/etc/bees/woof.conf",
        format!(
            "# Skapad av Woof\nUUID={}\nDB_SIZE=$(({hash_mb}*1024*1024))\n",
            root_fs().1
        ),
    )?;
    Ok(DEDUP_WAITS.into())
}

const DEDUP_WAITS: &str = "på (väntar tills ingen använder datorn)";

/// Startar eller pausar dedup. Returnerar en statustext.
pub fn run_dedup(on: bool) -> Result<String> {
    let unit = match dedup_unit() {
        Ok(u) => u,
        Err(e) => return Ok(e.to_string()),
    };
    run("systemctl", &[if on { "start" } else { "stop" }, &unit])?;
    Ok(if on { "på (arbetar)" } else { DEDUP_WAITS }.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_handles_midnight() {
        assert!(in_window(150, 120, 180));
        assert!(!in_window(190, 120, 180));
        assert!(in_window(30, 1380, 60)); // 23:00–01:00
        assert!(!in_window(600, 1380, 60));
    }
}
