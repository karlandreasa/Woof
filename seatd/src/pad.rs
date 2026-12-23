//! Lokala handkontroller direkt in i skrivbordet: kontrollens egna enheter (`event`, `js` och
//! `hidraw`) läggs in i platsens container, så att spel och Steam ser den riktiga kontrollen med
//! vibration, gyro, pekyta och lampor. Samma sätt som Wolf använder för sina virtuella
//! kontroller: noderna skapas i containern, udev-uppgifterna läggs i dess /run/udev/data och
//! `fake-udev` (som Wolf monterar in) talar om för programmen att något kopplats in.

use crate::input::now_ms;
use anyhow::{bail, Context, Result};
use base64::Engine;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Containern som platsens skrivbord kör i just nu.
pub type Desktop = Arc<Mutex<Option<String>>>;

const RETRY: Duration = Duration::from_secs(2);

pub struct PadCtx {
    pub desktop: Desktop,
    /// Kontrollen flyttas från platsen.
    pub stop: Arc<AtomicBool>,
    /// Hela tjänsten stoppas. Skrivborden lever vidare och behåller sina kontroller.
    pub service_stop: Arc<AtomicBool>,
    pub activity: Arc<AtomicU64>,
}

/// En av kontrollens enheter, så som udev beskriver den.
#[derive(Debug, Clone, PartialEq)]
struct Node {
    /// Händelsens fält utan ACTION, t.ex. DEVNAME=/dev/input/event5.
    fields: Vec<(String, String)>,
    /// Filnamn och innehåll i /run/udev/data.
    record: Option<(String, Vec<u8>)>,
}

impl Node {
    fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Enhetsnodens sökväg, huvud- och undernummer.
    fn device(&self) -> Option<(&str, &str, &str)> {
        Some((
            self.field("DEVNAME")?,
            self.field("MAJOR")?,
            self.field("MINOR")?,
        ))
    }
}

/// Alla enheter som hör till samma kontroll som `event` (t.ex. även gyrot och pekytan).
/// `hidraw` först: Steam letar efter den när `event` dyker upp.
fn collect(event: &Path, sys: &Path, udev: &Path) -> Result<Vec<Node>> {
    let name = event.file_name().context("ogiltig enhet")?;
    let input = sys
        .join("class/input")
        .join(name)
        .join("device")
        .canonicalize()
        .with_context(|| format!("{} finns inte längre", event.display()))?;
    let mut dirs = Vec::new();
    let mut inputs = vec![input.clone()];
    if let Ok(controller) = input.join("device").canonicalize() {
        dirs.extend(children(&controller.join("hidraw"), "hidraw"));
        let all = children(&controller.join("input"), "input");
        if all.contains(&input) {
            inputs = all;
        }
    }
    for i in inputs {
        let nodes = children(&i, "")
            .into_iter()
            .filter(|d| d.join("dev").exists());
        dirs.push(i.clone());
        dirs.extend(nodes);
    }
    dirs.iter().map(|d| node(d, sys, udev)).collect()
}

/// Underkataloger (inte länkar) vars namn börjar med `prefix`, i ordning.
fn children(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

fn node(dir: &Path, sys: &Path, udev: &Path) -> Result<Node> {
    let sys = sys.canonicalize()?;
    let subsystem = std::fs::read_link(dir.join("subsystem"))?;
    let subsystem = subsystem
        .file_name()
        .context("enhet utan subsystem")?
        .to_string_lossy()
        .to_string();
    let mut fields = vec![
        (
            "DEVPATH".to_string(),
            format!("/{}", dir.strip_prefix(&sys)?.display()),
        ),
        ("SUBSYSTEM".to_string(), subsystem.clone()),
        // libudev kastar händelser utan nummer.
        ("SEQNUM".to_string(), "1".to_string()),
    ];
    for line in std::fs::read_to_string(dir.join("uevent"))?.lines() {
        if let Some((k, v)) = line.split_once('=') {
            let v = match k {
                "DEVNAME" if !v.starts_with('/') => format!("/dev/{v}"),
                _ => v.to_string(),
            };
            fields.push((k.to_string(), v));
        }
    }
    let mut n = Node {
        fields,
        record: None,
    };
    let id = match n.device() {
        Some((_, major, minor)) => format!("c{major}:{minor}"),
        None => format!(
            "+{subsystem}:{}",
            dir.file_name().unwrap_or_default().to_string_lossy()
        ),
    };
    if let Ok(data) = std::fs::read(udev.join("data").join(&id)) {
        let mut tags = String::new();
        for line in String::from_utf8_lossy(&data).lines() {
            match line.split_once(':') {
                Some(("E", e)) => {
                    if let Some((k, v)) = e.split_once('=') {
                        n.fields.push((k.to_string(), v.to_string()));
                    }
                }
                Some(("I", t)) => n
                    .fields
                    .push(("USEC_INITIALIZED".to_string(), t.to_string())),
                Some(("G", t)) => tags.push_str(&format!(":{t}")),
                _ => {}
            }
        }
        if !tags.is_empty() {
            n.fields.push(("TAGS".to_string(), format!("{tags}:")));
        }
        n.record = Some((id, data));
    }
    Ok(n)
}

fn base64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn announce(n: &Node, action: &str) -> String {
    let mut msg = format!("ACTION={action}\0");
    for (k, v) in &n.fields {
        msg.push_str(&format!("{k}={v}\0"));
    }
    format!(
        "fake-udev -m {} --udev-subsystem {} >/dev/null\n",
        base64(msg.as_bytes()),
        quote(n.field("SUBSYSTEM").unwrap_or("input"))
    )
}

fn plug_script(nodes: &[Node]) -> String {
    let mut s = String::from("set -e\nmkdir -p /dev/input /run/udev/data\n");
    for n in nodes {
        if let Some((id, data)) = &n.record {
            s.push_str(&format!(
                "echo {} | base64 -d > {}\n",
                base64(data),
                quote(&format!("/run/udev/data/{id}"))
            ));
        }
        if let Some((path, major, minor)) = n.device() {
            let p = quote(path);
            s.push_str(&format!(
                "rm -f {p}; mknod -m 666 {p} c {} {}\n",
                quote(major),
                quote(minor)
            ));
        }
    }
    // Först när allt finns på plats: programmen öppnar enheterna direkt.
    for n in nodes {
        s.push_str(&announce(n, "add"));
    }
    s
}

fn unplug_script(nodes: &[Node]) -> String {
    let mut s = String::new();
    for n in nodes.iter().rev() {
        s.push_str(&announce(n, "remove"));
        if let Some((path, ..)) = n.device() {
            s.push_str(&format!("rm -f {}\n", quote(path)));
        }
        if let Some((id, _)) = &n.record {
            s.push_str(&format!(
                "rm -f {}\n",
                quote(&format!("/run/udev/data/{id}"))
            ));
        }
    }
    s
}

fn run_in(container: &str, script: &str) -> Result<()> {
    let o = Command::new("podman")
        .args(["exec", "--user", "root", container, "/bin/sh", "-c", script])
        .output()
        .context("podman exec")?;
    if !o.status.success() {
        bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(())
}

/// Håller kontrollen inkopplad i platsens skrivbord, även när skrivbordet startas om.
/// Returnerar när kontrollen dras ur, flyttas till en annan plats eller tjänsten stoppas.
pub fn attach(path: &Path, ctx: PadCtx) -> Result<()> {
    // Kärnan och udev lägger till kontrollens olika enheter en i taget.
    let _ = Command::new("udevadm")
        .args(["settle", "--timeout=3"])
        .status();
    std::thread::sleep(Duration::from_millis(500));

    // Läses utan att ta över den: spelen ska få händelserna, vi vill bara veta att den används.
    let mut dev =
        evdev::Device::open(path).with_context(|| format!("kan inte öppna {}", path.display()))?;
    dev.set_nonblocking(true)?;

    let mut plugged: Option<(String, Vec<Node>)> = None;
    let mut last_try: Option<Instant> = None;
    let mut warned = false;
    let result = loop {
        if ctx.service_stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        if ctx.stop.load(Ordering::SeqCst) {
            break Ok(());
        }
        let wanted = ctx.desktop.lock().unwrap().clone();
        if plugged.as_ref().map(|(c, _)| c) != wanted.as_ref() {
            // Ett skrivbord som försvunnit tog sina enheter med sig.
            plugged = None;
            if let Some(c) = wanted.filter(|_| last_try.is_none_or(|t| t.elapsed() >= RETRY)) {
                last_try = Some(Instant::now());
                let nodes = match collect(path, Path::new("/sys"), Path::new("/run/udev")) {
                    Ok(n) => n,
                    Err(e) => break Err(e),
                };
                match run_in(&c, &plug_script(&nodes)) {
                    Ok(()) => {
                        log::info!("{} inkopplad i {c}", path.display());
                        plugged = Some((c, nodes));
                        warned = false;
                    }
                    // Normalt medan skrivbordet startar.
                    Err(e) if warned => log::debug!("{}: {e:#}", path.display()),
                    Err(e) => {
                        log::info!("{} väntar på {c}: {e:#}", path.display());
                        warned = true;
                    }
                }
            }
        }
        if !crate::input::wait_readable(dev.as_raw_fd(), 250) {
            continue;
        }
        match dev.fetch_events() {
            Ok(events) => {
                if events.count() > 0 {
                    ctx.activity.store(now_ms(), Ordering::Relaxed);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => break Err(e.into()),
        }
    };
    if let Some((c, nodes)) = plugged {
        if let Err(e) = run_in(&c, &unplug_script(&nodes)) {
            log::debug!("urkoppling i {c}: {e:#}");
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// En DualSense i miniatyr: hidraw, kontrollen och gyrot under samma HID-enhet.
    fn fake(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("woof-pad-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let hid = root.join("sys/devices/usb1/0003:054C:0CE6.0001");
        let class = root.join("sys/class/input");
        std::fs::create_dir_all(&class).unwrap();
        std::fs::create_dir_all(root.join("sys/class/hidraw")).unwrap();
        std::fs::create_dir_all(root.join("udev/data")).unwrap();
        let add = |dir: &str, subsystem: &str, uevent: &str| {
            let d = hid.join(dir);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("uevent"), uevent).unwrap();
            symlink(root.join("sys/class").join(subsystem), d.join("subsystem")).unwrap();
            if uevent.contains("MAJOR") {
                std::fs::write(d.join("dev"), "").unwrap();
            }
        };
        add(
            "hidraw/hidraw4",
            "hidraw",
            "MAJOR=240\nMINOR=4\nDEVNAME=hidraw4\n",
        );
        for (i, e, minor) in [("input20", "event5", 69), ("input21", "event6", 70)] {
            add(&format!("input/{i}"), "input", "NAME=\"Dual'Sense\"\n");
            add(
                &format!("input/{i}/{e}"),
                "input",
                &format!("MAJOR=13\nMINOR={minor}\nDEVNAME=input/{e}\n"),
            );
            symlink(&hid, hid.join(format!("input/{i}/device"))).unwrap();
            symlink("..", hid.join(format!("input/{i}/{e}/device"))).unwrap();
            symlink(hid.join(format!("input/{i}/{e}")), class.join(e)).unwrap();
        }
        std::fs::write(
            root.join("udev/data/c13:69"),
            "I:123\nE:ID_INPUT=1\nE:ID_INPUT_JOYSTICK=1\nG:seat\nG:uaccess\nV:1\n",
        )
        .unwrap();
        root
    }

    #[test]
    fn all_parts_of_the_controller_are_found() {
        let root = fake("delar");
        let n = collect(
            Path::new("/dev/input/event5"),
            &root.join("sys"),
            &root.join("udev"),
        )
        .unwrap();
        let names: Vec<_> = n.iter().map(|n| n.field("DEVNAME")).collect();
        assert_eq!(
            names,
            [
                Some("/dev/hidraw4"),
                None,
                Some("/dev/input/event5"),
                None,
                Some("/dev/input/event6")
            ]
        );
        assert_eq!(n[0].field("SUBSYSTEM"), Some("hidraw"));
        assert_eq!(
            n[2].field("DEVPATH"),
            Some("/devices/usb1/0003:054C:0CE6.0001/input/input20/event5")
        );
        assert_eq!(n[2].field("ID_INPUT_JOYSTICK"), Some("1"));
        assert_eq!(n[2].field("USEC_INITIALIZED"), Some("123"));
        assert_eq!(n[2].field("TAGS"), Some(":seat:uaccess:"));
        assert_eq!(n[2].record.as_ref().unwrap().0, "c13:69");
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn scripts_create_everything_before_announcing_and_clean_up() {
        let root = fake("skript");
        let n = collect(
            Path::new("/dev/input/event5"),
            &root.join("sys"),
            &root.join("udev"),
        )
        .unwrap();
        let s = plug_script(&n);
        assert!(s.contains("mknod -m 666 '/dev/hidraw4' c '240' '4'"));
        assert!(s.contains("> '/run/udev/data/c13:69'"));
        assert!(s.rfind("mknod").unwrap() < s.find("fake-udev").unwrap());
        assert_eq!(s.matches("fake-udev").count(), 5);
        let u = unplug_script(&n);
        assert!(u.contains("rm -f '/dev/input/event6'"));
        assert!(u.contains("rm -f '/run/udev/data/c13:69'"));
        let msg = announce(&n[2], "remove");
        let msg = msg.split(' ').nth(2).unwrap();
        let msg = base64::engine::general_purpose::STANDARD
            .decode(msg)
            .unwrap();
        assert!(msg.starts_with(b"ACTION=remove\0DEVPATH=/devices/usb1/"));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_controller_without_parent_is_just_itself() {
        let root = fake("ensam");
        let hid = root.join("sys/devices/usb1/0003:054C:0CE6.0001");
        std::fs::remove_file(hid.join("input/input20/device")).unwrap();
        let n = collect(
            Path::new("/dev/input/event5"),
            &root.join("sys"),
            &root.join("udev"),
        )
        .unwrap();
        assert_eq!(n.len(), 2);
        std::fs::remove_dir_all(root).ok();
    }
}
