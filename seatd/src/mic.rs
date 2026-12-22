//! Mikrofon per plats. Skrivbordet har en egen inspelningsenhet ("Mikrofon") som läser från ett
//! rör i platsens ljudmapp (se apps/xfce/50-woof-ljud.sh). Har platsen fått en mikrofon i
//! webbgränssnittet skickas dess ljud dit. Annars är det tyst: skrivbordet når aldrig värdens
//! mikrofoner på egen hand.

use crate::audio;
use anyhow::{Context, Result};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// En mikrofon som skickas till ett skrivbord. Stoppas när den släpps.
pub struct Feed {
    pub lobby: String,
    pub source: String,
    child: Child,
}

impl Feed {
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn pipe(run_dir: &Path, seat: &str) -> PathBuf {
    run_dir.join("ljud").join(seat).join("mikrofon")
}

/// Öppnar röret med liten buffert (ca 40 ms). Spelar inget program in blir röret fullt, och med
/// vanlig storlek hade nästa inspelning börjat med över en halv sekund gammalt ljud.
fn open_pipe(path: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .with_context(|| format!("kunde inte öppna {}", path.display()))?;
    unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) };
    Ok(f)
}

pub fn start(run_dir: &Path, seat: &str, lobby: &str, source: &str) -> Result<Feed> {
    let child = Command::new("gst-launch-1.0")
        .arg("-q")
        .args(["pulsesrc", &format!("server={}", audio::PULSE_SERVER)])
        .arg(format!("device={source}"))
        .arg(format!("client-name=woof-mikrofon-{seat}"))
        // Försvinner mikrofonen ska inspelningen inte flyttas till någon annan enhet.
        .arg("stream-properties=props,node.dont-reconnect=true")
        .args(["buffer-time=40000", "latency-time=10000"])
        .args(["!", "audioconvert", "!", "audioresample", "!"])
        .args(["audio/x-raw,format=S16LE,channels=1,rate=48000", "!"])
        // Är röret fullt slängs det äldsta, så att inspelningen från mikrofonen aldrig stannar.
        .args(["queue", "leaky=downstream", "max-size-buffers=0"])
        .args(["max-size-bytes=0", "max-size-time=40000000", "!"])
        .args(["fdsink", "fd=0", "sync=false"])
        // Röret som fd 0: på stdout skulle gst-launch egna utskrifter kunna hamna i ljudet.
        .stdin(Stdio::from(open_pipe(&pipe(run_dir, seat))?))
        .spawn()
        .context("kunde inte starta gst-launch-1.0")?;
    Ok(Feed {
        lobby: lobby.into(),
        source: source.into(),
        child,
    })
}
