//! Själva tjänsten: platser (sessioner + visare), enheter och kortkommandon.
//! Webbgränssnittet ändrar konfigurationen via `Shared`; huvudloopen anpassar sig.

use crate::audio;
use crate::config::{Config, SeatConfig};
use crate::input::{self, DeviceCtx, DeviceInfo, Hotkey, Outgoing, Rule};
use crate::packets;
use crate::sway::Sway;
use crate::wolf::{self, WolfClient};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const WOOF_IMAGE_PREFIX: &str = "ghcr.io/karlandreasa/woof-";
const APPS_MARKER: &str = "/var/lib/woof/moonlight-apps-initialized";
const NETWORK_ENV: &str = "/run/woof/network.env";

/// Kommandon från webbgränssnittet.
pub enum WebCommand {
    RestartSeat(String),
    RestartWolf,
    DeleteApp(String),
    AddApp(String),
}

/// Delas mellan huvudloopen och webbgränssnittet.
pub struct Shared {
    pub cfg: Config,
    pub cfg_path: PathBuf,
    pub cfg_version: u64,
    pub view: Value,
    pub commands: Vec<WebCommand>,
}

impl Shared {
    /// Sparar en ändrad konfiguration och ber huvudloopen anpassa sig.
    pub fn update_cfg(&mut self, f: impl FnOnce(&mut Config) -> Result<()>) -> Result<()> {
        let mut cfg = self.cfg.clone();
        f(&mut cfg)?;
        cfg.validate()?;
        cfg.save(&self.cfg_path)?;
        self.cfg = cfg;
        self.cfg_version += 1;
        Ok(())
    }
}

struct SeatRt {
    cfg: SeatConfig,
    output: String,
    output_desc: String,
    workspace: String,
    video_socket: String,
    session: Arc<Mutex<Option<String>>>,
    tx: Sender<Outgoing>,
    pad_mask: Arc<AtomicU16>,
    restarts: u32,
    last_viewer_launch: Instant,
    last_ctrl_alt_del: Option<Instant>,
    status: String,
}

struct DevRt {
    info: DeviceInfo,
    seat: String,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    activity: Arc<AtomicU64>,
    pad: Option<u16>,
}

pub struct Daemon {
    shared: Arc<Mutex<Shared>>,
    cfg: Config,
    applied_version: u64,
    wolf: WolfClient,
    sway: Sway,
    seats: Vec<SeatRt>,
    devices: HashMap<PathBuf, DevRt>,
    hotkey_tx: Sender<Hotkey>,
    hotkey_rx: Receiver<Hotkey>,
    stop: Arc<AtomicBool>,
    messages: Vec<String>,
    sinks: Vec<audio::Sink>,
    outputs: Vec<(String, String)>,
}

pub fn network_mode() -> String {
    std::fs::read_to_string(NETWORK_ENV)
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                l.strip_prefix("WOOF_NETWORK=")
                    .map(|v| v.trim().to_string())
            })
        })
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "podman".into())
}

impl Daemon {
    pub fn new(shared: Arc<Mutex<Shared>>, stop: Arc<AtomicBool>) -> Result<Self> {
        let cfg = shared.lock().unwrap().cfg.clone();
        let wolf = WolfClient::new(&cfg.wolf.socket);
        log::info!("väntar på Wolf ({})", cfg.wolf.socket);
        while !wolf.is_up() {
            if stop.load(Ordering::SeqCst) {
                anyhow::bail!("avbruten");
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        log::info!("väntar på Sway");
        let sway = loop {
            match Sway::connect() {
                Ok(s) => break s,
                Err(e) => log::debug!("{e:#}"),
            }
            if stop.load(Ordering::SeqCst) {
                anyhow::bail!("avbruten");
            }
            std::thread::sleep(Duration::from_secs(2));
        };
        let (hotkey_tx, hotkey_rx) = channel();
        let applied_version = shared.lock().unwrap().cfg_version;
        Ok(Self {
            shared,
            cfg,
            applied_version,
            wolf,
            sway,
            seats: vec![],
            devices: HashMap::new(),
            hotkey_tx,
            hotkey_rx,
            stop,
            messages: vec![],
            sinks: vec![],
            outputs: vec![],
        })
    }

    fn note(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        log::info!("{msg}");
        self.messages.push(msg);
        if self.messages.len() > 30 {
            self.messages.remove(0);
        }
    }

    pub fn run(mut self) -> Result<()> {
        std::fs::create_dir_all(&self.cfg.wolf.socket_dir).ok();
        self.prepare_wolf()?;
        if let Err(e) = self.ensure_moonlight_apps() {
            self.note(format!("kunde inte lägga upp Woofs Moonlight-appar: {e:#}"));
        }
        if let Err(e) = self.apply_settings_to_moonlight_apps() {
            self.note(format!("kunde inte uppdatera Moonlight-apparna: {e:#}"));
        }
        if audio::available() {
            let _ = audio::set_hdmi_pro_audio(self.cfg.desktop.hdmi_pro_audio);
        }
        self.reconcile_seats();

        let mut last_slow = Instant::now() - Duration::from_secs(10);
        let mut last_session_check = Instant::now();
        while !self.stop.load(Ordering::SeqCst) {
            while let Ok(hk) = self.hotkey_rx.try_recv() {
                self.handle_hotkey(hk);
            }
            self.handle_web_commands();

            let version = self.shared.lock().unwrap().cfg_version;
            if version != self.applied_version {
                self.apply_new_config(version);
            }

            if last_slow.elapsed() >= Duration::from_secs(2) {
                last_slow = Instant::now();
                self.scan_devices();
                let check = last_session_check.elapsed() >= Duration::from_secs(5);
                if check {
                    last_session_check = Instant::now();
                }
                self.supervise_seats(check);
                self.publish_view();
            }
            std::thread::sleep(Duration::from_millis(200));
        }

        log::info!("avslutar, stoppar sessioner och släpper enheter");
        for d in self.devices.values() {
            d.stop.store(true, Ordering::SeqCst);
        }
        for s in &self.seats {
            if let Some(id) = s.session.lock().unwrap().take() {
                let _ = self.wolf.stop_session(&id);
            }
        }
        Ok(())
    }

    /// Varje plats behöver en egen fast klient i Wolf (egen session och sparad hemkatalog).
    fn prepare_wolf(&mut self) -> Result<()> {
        let names: Vec<String> = self.cfg.seats.iter().map(|s| s.name.clone()).collect();
        let path = PathBuf::from(&self.cfg.wolf.config_file);
        if !path.exists() {
            self.note(format!(
                "hittar inte {}, platserna får tillfälliga klienter",
                path.display()
            ));
            return Ok(());
        }
        if wolf::ensure_paired_clients(&path, &names)? {
            self.note("lade till platsernas klienter i Wolfs konfiguration, startar om Wolf");
            self.restart_wolf();
        }
        Ok(())
    }

    fn restart_wolf(&mut self) {
        for s in &mut self.seats {
            *s.session.lock().unwrap() = None;
        }
        let _ = Command::new("systemctl")
            .args(["restart", "wolf.service"])
            .status();
        let deadline = Instant::now() + Duration::from_secs(300);
        std::thread::sleep(Duration::from_secs(3));
        while !self.wolf.is_up() && Instant::now() < deadline && !self.stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(2));
        }
        for s in &mut self.seats {
            s.restarts = 0;
        }
    }

    // --- Moonlight-appar ------------------------------------------------------

    /// Första gången: lägg upp "Skrivbord" (XFCE) och "Steam Big Picture" med Woofs avbildningar.
    fn ensure_moonlight_apps(&mut self) -> Result<()> {
        if Path::new(APPS_MARKER).exists() {
            return Ok(());
        }
        for kind in ["desktop", "steam"] {
            self.add_woof_app(kind)?;
        }
        std::fs::write(APPS_MARKER, "")?;
        Ok(())
    }

    fn add_woof_app(&mut self, kind: &str) -> Result<()> {
        let (src_title, title, id, image, name) = match kind {
            "desktop" => (
                "Desktop (xfce)",
                "Skrivbord",
                "woof-skrivbord",
                "woof-xfce",
                "WoofDesktop",
            ),
            "steam" => (
                "Steam",
                "Steam Big Picture",
                "woof-steam",
                "woof-steam",
                "WoofSteam",
            ),
            other => {
                // En app från Wolfs katalog (andra profiler) kopieras som den är.
                let app = self
                    .wolf
                    .find_app(other)?
                    .with_context(|| format!("hittar ingen app '{other}'"))?;
                self.wolf.add_app(&app)?;
                self.note(format!("Moonlight: lade till '{other}'"));
                return Ok(());
            }
        };
        if self.wolf.moonlight_apps()?.iter().any(|a| a["id"] == id) {
            return Ok(());
        }
        let mut app = self
            .wolf
            .find_app(src_title)?
            .with_context(|| format!("hittar inte '{src_title}' i Wolfs appar"))?;
        app["title"] = json!(title);
        app["id"] = json!(id);
        app["runner"]["image"] = json!(format!("{WOOF_IMAGE_PREFIX}{}:latest", &image[5..]));
        app["runner"]["name"] = json!(name);
        self.customize_runner(&mut app["runner"], None)?;
        self.wolf.add_app(&app)?;
        self.note(format!("Moonlight: lade till '{title}'"));
        Ok(())
    }

    /// Språk, tangentbord och nätverk i en runner. `mac` sätts bara för lokala platser.
    fn customize_runner(&self, runner: &mut Value, mac: Option<&str>) -> Result<()> {
        if runner["type"]
            .as_str()
            .is_some_and(|t| t.eq_ignore_ascii_case("docker"))
        {
            let mut env = runner["env"].as_array().cloned().unwrap_or_default();
            wolf::apply_env(&mut env, &self.cfg.locale_env());
            runner["env"] = Value::Array(env);
            wolf::apply_network(runner, &network_mode(), mac)?;
        }
        Ok(())
    }

    /// Uppdaterar Woofs egna Moonlight-appar med aktuella inställningar.
    fn apply_settings_to_moonlight_apps(&mut self) -> Result<()> {
        for app in self.wolf.moonlight_apps()? {
            let is_woof = app["runner"]["image"]
                .as_str()
                .is_some_and(|i| i.starts_with(WOOF_IMAGE_PREFIX));
            if !is_woof {
                continue;
            }
            let mut updated = app.clone();
            self.customize_runner(&mut updated["runner"], None)?;
            if updated != app {
                let id = app["id"].as_str().unwrap_or_default().to_string();
                self.wolf.delete_app(&id)?;
                self.wolf.add_app(&updated)?;
                log::info!(
                    "uppdaterade Moonlight-appen '{}'",
                    app["title"].as_str().unwrap_or("?")
                );
            }
        }
        Ok(())
    }

    // --- Webbkommandon och ny konfiguration -----------------------------------

    fn handle_web_commands(&mut self) {
        let cmds: Vec<WebCommand> = std::mem::take(&mut self.shared.lock().unwrap().commands);
        for c in cmds {
            match c {
                WebCommand::RestartSeat(name) => {
                    if let Some(i) = self.seats.iter().position(|s| s.cfg.name == name) {
                        self.note(format!("plats '{name}': startas om från webbgränssnittet"));
                        self.restart_seat(i);
                    }
                }
                WebCommand::RestartWolf => {
                    self.note("startar om Wolf och alla platser");
                    self.restart_wolf();
                }
                WebCommand::DeleteApp(id) => match self.wolf.delete_app(&id) {
                    Ok(()) => self.note(format!("Moonlight: tog bort appen {id}")),
                    Err(e) => self.note(format!("kunde inte ta bort appen: {e:#}")),
                },
                WebCommand::AddApp(kind) => {
                    if let Err(e) = self.add_woof_app(&kind) {
                        self.note(format!("kunde inte lägga till appen: {e:#}"));
                    }
                }
            }
        }
    }

    fn apply_new_config(&mut self, version: u64) {
        let new = self.shared.lock().unwrap().cfg.clone();
        let old = std::mem::replace(&mut self.cfg, new);
        self.applied_version = version;

        let d_old = old.desktop.clone();
        let d_new = self.cfg.desktop.clone();
        if d_old.hdmi_pro_audio != d_new.hdmi_pro_audio {
            if let Err(e) = audio::set_hdmi_pro_audio(d_new.hdmi_pro_audio) {
                self.note(format!("ljudprofil: {e:#}"));
            }
        }
        if (&d_old.keyboard, &d_old.keyboard_variant, &d_old.language)
            != (&d_new.keyboard, &d_new.keyboard_variant, &d_new.language)
        {
            if let Err(e) = self.apply_settings_to_moonlight_apps() {
                self.note(format!("kunde inte uppdatera Moonlight-apparna: {e:#}"));
            }
            self.note("språk/tangentbord sparat. Gäller nya sessioner; starta om Wolf för att ändra alla nu.");
        }

        // Nya platser behöver egna klienter i Wolf.
        if let Err(e) = self.prepare_wolf() {
            self.note(format!("{e:#}"));
        }
        self.reconcile_seats();

        // Enheter vars plats ändrats släpps och tas över igen vid nästa genomsökning.
        let rules = self.seat_rules();
        for d in self.devices.values() {
            let want = input::assign(&d.info, &rules).map(|i| self.seats[i].cfg.name.clone());
            if want.as_deref() != Some(d.seat.as_str()) {
                d.stop.store(true, Ordering::SeqCst);
            }
        }
    }

    // --- Platser ---------------------------------------------------------------

    /// Startar, stoppar och flyttar platser så att de stämmer med konfigurationen.
    fn reconcile_seats(&mut self) {
        self.outputs = self.sway.outputs().unwrap_or_default();
        if audio::available() {
            self.sinks = audio::sinks().unwrap_or_default();
        }
        let names: Vec<String> = self.outputs.iter().map(|(n, _)| n.clone()).collect();

        // Önskat läge: platser med angiven skärm först, sedan "*" i tur och ordning.
        let mut used = HashSet::new();
        let mut wanted: Vec<(SeatConfig, String)> = Vec::new();
        let mut ordered: Vec<&SeatConfig> =
            self.cfg.seats.iter().filter(|s| s.output != "*").collect();
        ordered.extend(self.cfg.seats.iter().filter(|s| s.output == "*"));
        let mut skipped = Vec::new();
        for sc in ordered {
            let out = if sc.output == "*" {
                names.iter().find(|o| !used.contains(*o)).cloned()
            } else {
                names.iter().find(|o| **o == sc.output).cloned()
            };
            match out {
                Some(o) if !used.contains(&o) => {
                    used.insert(o.clone());
                    wanted.push((sc.clone(), o));
                }
                _ => skipped.push(sc.name.clone()),
            }
        }
        for name in skipped {
            self.note(format!("plats '{name}': ingen (ledig) skärm, startas inte"));
        }

        // Stoppa platser som försvunnit eller ändrats.
        let mut i = 0;
        while i < self.seats.len() {
            let s = &self.seats[i];
            let keep = wanted.iter().any(|(c, o)| {
                c.name == s.cfg.name
                    && *o == s.output
                    && c.width == s.cfg.width
                    && c.height == s.cfg.height
                    && c.refresh == s.cfg.refresh
                    && c.app == s.cfg.app
                    && c.audio_sink == s.cfg.audio_sink
            });
            if keep {
                // Regler och admin-flagga kan ändras utan omstart.
                if let Some((c, _)) = wanted.iter().find(|(c, _)| c.name == s.cfg.name) {
                    self.seats[i].cfg = c.clone();
                }
                i += 1;
            } else {
                let s = self.seats.remove(i);
                if let Some(id) = s.session.lock().unwrap().take() {
                    let _ = self.wolf.stop_session(&id);
                }
                for d in self.devices.values() {
                    if d.seat == s.cfg.name {
                        d.stop.store(true, Ordering::SeqCst);
                    }
                }
                self.note(format!("plats '{}' stoppad", s.cfg.name));
            }
        }

        // Starta nya platser.
        for (sc, out) in wanted {
            if self.seats.iter().any(|s| s.cfg.name == sc.name) {
                continue;
            }
            let session = Arc::new(Mutex::new(None));
            let (tx, rx) = channel();
            spawn_sender(self.wolf.clone(), session.clone(), rx);
            let desc = self
                .outputs
                .iter()
                .find(|(n, _)| *n == out)
                .map(|(_, d)| d.clone())
                .unwrap_or_default();
            self.seats.push(SeatRt {
                workspace: format!("woof-{}", sc.name),
                video_socket: format!("{}/{}.sock", self.cfg.wolf.socket_dir, sc.name),
                output: out,
                output_desc: desc,
                session,
                tx,
                pad_mask: Arc::new(AtomicU16::new(0)),
                restarts: 0,
                last_viewer_launch: Instant::now(),
                last_ctrl_alt_del: None,
                status: "startar".into(),
                cfg: sc,
            });
            let idx = self.seats.len() - 1;
            self.restart_seat(idx);
        }
    }

    fn restart_seat(&mut self, idx: usize) {
        if let Err(e) = self.start_seat(idx) {
            let name = self.seats[idx].cfg.name.clone();
            self.seats[idx].status = format!("fel: {e:#}");
            self.note(format!("plats '{name}': {e:#}"));
        }
    }

    fn start_seat(&mut self, idx: usize) -> Result<()> {
        if let Some(old) = self.seats[idx].session.lock().unwrap().take() {
            let _ = self.wolf.stop_session(&old);
            std::thread::sleep(Duration::from_secs(1));
        }
        let seat = &self.seats[idx];
        let name = seat.cfg.name.clone();
        let app_title = seat
            .cfg
            .app
            .clone()
            .unwrap_or_else(|| self.cfg.wolf.app.clone());
        let mut runner = self
            .wolf
            .find_app(&app_title)?
            .with_context(|| format!("hittar ingen Wolf-app '{app_title}'"))?["runner"]
            .clone();
        if runner["type"]
            .as_str()
            .is_some_and(|t| t.eq_ignore_ascii_case("docker"))
        {
            runner["name"] = json!(format!("WoofSeat-{name}"));
        }
        self.customize_runner(&mut runner, Some(&wolf::seat_mac(&name)))?;

        let client_id = self
            .wolf
            .clients()?
            .into_iter()
            .find(|(_, folder)| *folder == wolf::seat_folder(&name))
            .map(|(id, _)| id)
            .context("platsen saknar klient i Wolf (starta om woof-seatd)")?;

        // Ljud: platsens utgång, annars skärmens HDMI/DP-ljud, annars standardutgången
        // om det bara finns en plats.
        let fallback = if self.cfg.seats.len() == 1 {
            audio::default_sink()
        } else {
            None
        };
        let sink = audio::pick_sink(
            &self.sinks,
            &seat.cfg.audio_sink,
            &seat.output_desc,
            fallback.as_deref(),
        );
        let audio = sink.as_deref().map(|s| (audio::PULSE_SERVER, s));
        let silent_note = sink
            .is_none()
            .then(|| format!("plats '{name}': ingen ljudutgång vald, platsen blir tyst"));

        let _ = std::fs::remove_file(&seat.video_socket);
        log::info!(
            "plats '{name}': startar '{app_title}' {}x{}@{} på {} (ljud: {})",
            seat.cfg.width,
            seat.cfg.height,
            seat.cfg.refresh,
            seat.output,
            sink.as_deref().unwrap_or("inget")
        );
        let id = wolf::start_local_session(
            &self.wolf,
            &wolf::LocalSessionSpec {
                seat: &name,
                client_id: &client_id,
                runner,
                width: seat.cfg.width,
                height: seat.cfg.height,
                refresh: seat.cfg.refresh,
                video_socket: &seat.video_socket,
                audio,
                video_port: self.cfg.wolf.video_port,
                audio_port: self.cfg.wolf.audio_port,
                secret: wolf::random_secret(),
            },
        )?;
        *seat.session.lock().unwrap() = Some(id.clone());

        // Vänta på att Wolf skapar bildsocketen och gör den läsbar för visaren.
        let deadline = Instant::now() + Duration::from_secs(60);
        while !Path::new(&seat.video_socket).exists() {
            anyhow::ensure!(
                Instant::now() < deadline,
                "Wolf skapade aldrig {} (se journalctl -u wolf)",
                seat.video_socket
            );
            std::thread::sleep(Duration::from_millis(250));
        }
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&seat.video_socket, std::fs::Permissions::from_mode(0o666)).ok();

        self.sway
            .launch_viewer(&seat.workspace, &seat.output, &seat.video_socket)?;
        let seat = &mut self.seats[idx];
        seat.last_viewer_launch = Instant::now();
        seat.status = format!("kör (session {id})");
        log::info!("plats '{name}': session {id}");
        if let Some(n) = silent_note {
            self.note(n);
        }
        Ok(())
    }

    fn supervise_seats(&mut self, check_sessions: bool) {
        let running: Option<HashSet<String>> = if check_sessions {
            self.wolf
                .running_sessions()
                .ok()
                .map(|v| v.into_iter().collect())
        } else {
            None
        };
        for i in 0..self.seats.len() {
            let current = self.seats[i].session.lock().unwrap().clone();
            let alive = match (&current, &running) {
                (None, _) => false,
                (Some(id), Some(ids)) => ids.contains(id),
                (Some(_), None) => true,
            };
            if !alive && (current.is_some() || check_sessions) {
                if self.seats[i].restarts >= 5 {
                    self.seats[i].status =
                        "stoppad efter upprepade fel (starta om i webbgränssnittet)".into();
                    continue;
                }
                self.seats[i].restarts += 1;
                let name = self.seats[i].cfg.name.clone();
                self.note(format!("plats '{name}': sessionen körs inte, startar om"));
                self.restart_seat(i);
                continue;
            }
            let s = &self.seats[i];
            if current.is_some()
                && s.last_viewer_launch.elapsed() > Duration::from_secs(10)
                && Path::new(&s.video_socket).exists()
                && !self.sway.workspace_has_window(&s.workspace).unwrap_or(true)
            {
                log::info!("plats '{}': startar visaren igen", s.cfg.name);
                if let Err(e) = self
                    .sway
                    .launch_viewer(&s.workspace, &s.output, &s.video_socket)
                {
                    log::error!("plats '{}': {e:#}", s.cfg.name);
                }
                self.seats[i].last_viewer_launch = Instant::now();
            }
        }
    }

    // --- Enheter ---------------------------------------------------------------

    fn seat_rules(&self) -> Vec<(Vec<Rule>, bool)> {
        self.seats
            .iter()
            .map(|s| {
                (
                    s.cfg
                        .devices
                        .iter()
                        .filter_map(|r| Rule::parse(r).ok())
                        .collect(),
                    s.cfg.default,
                )
            })
            .collect()
    }

    fn scan_devices(&mut self) {
        // Städa bort trådar som avslutats (enheten urkopplad eller flyttad).
        self.devices.retain(|_, d| !d.done.load(Ordering::SeqCst));

        let rules = self.seat_rules();
        for info in input::scan() {
            if self.devices.contains_key(&info.path) {
                continue;
            }
            let Some(idx) = input::assign(&info, &rules) else {
                continue;
            };
            let seat = &self.seats[idx];
            let pad = if info.gamepad {
                let used: HashSet<u16> = self
                    .devices
                    .values()
                    .filter(|d| d.seat == seat.cfg.name)
                    .filter_map(|d| d.pad)
                    .collect();
                match (0..16).find(|n| !used.contains(n)) {
                    Some(n) => Some(n),
                    None => continue,
                }
            } else {
                None
            };
            log::info!(
                "{} ({}, {}) -> plats '{}'",
                info.name,
                info.kind(),
                info.path.display(),
                seat.cfg.name
            );
            let stop = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));
            let activity = Arc::new(AtomicU64::new(0));
            let ctx = DeviceCtx {
                seat: seat.cfg.name.clone(),
                tx: seat.tx.clone(),
                hotkeys: self.hotkey_tx.clone(),
                stop: stop.clone(),
                activity: activity.clone(),
                pad: pad.map(|n| (n, seat.pad_mask.clone())),
            };
            let (path, done2, global_stop) = (info.path.clone(), done.clone(), self.stop.clone());
            let stop2 = stop.clone();
            std::thread::spawn(move || {
                // Avslutas även när hela tjänsten stoppas.
                let watcher_stop = stop2.clone();
                std::thread::spawn(move || {
                    while !global_stop.load(Ordering::SeqCst)
                        && !watcher_stop.load(Ordering::SeqCst)
                    {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                    watcher_stop.store(true, Ordering::SeqCst);
                });
                if let Err(e) = input::forward_device(&path, ctx) {
                    log::info!("{} släppt: {e:#}", path.display());
                }
                stop2.store(true, Ordering::SeqCst);
                done2.store(true, Ordering::SeqCst);
            });
            self.devices.insert(
                info.path.clone(),
                DevRt {
                    seat: seat.cfg.name.clone(),
                    info,
                    stop,
                    done,
                    activity,
                    pad,
                },
            );
        }
    }

    // --- Kortkommandon -----------------------------------------------------------

    fn handle_hotkey(&mut self, hk: Hotkey) {
        match hk {
            Hotkey::SwitchVt(n) => {
                log::info!("Ctrl+Alt+F{n}: byter till konsol {n}");
                let _ = Command::new("chvt").arg(n.to_string()).status();
            }
            Hotkey::CtrlAltDel { seat } => {
                let Some(i) = self.seats.iter().position(|s| s.cfg.name == seat) else {
                    return;
                };
                let again = self.seats[i]
                    .last_ctrl_alt_del
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(5));
                if again {
                    self.seats[i].last_ctrl_alt_del = None;
                    self.note(format!(
                        "plats '{seat}': Ctrl+Alt+Del två gånger, startar om platsen"
                    ));
                    self.seats[i].restarts = 0;
                    self.restart_seat(i);
                } else {
                    self.seats[i].last_ctrl_alt_del = Some(Instant::now());
                    self.note(format!(
                        "plats '{seat}': Ctrl+Alt+Del, öppnar aktivitetshanteraren"
                    ));
                    if let Err(e) = open_task_manager(&seat) {
                        self.note(format!("plats '{seat}': {e:#}"));
                    }
                }
            }
        }
    }

    // --- Läge för webbgränssnittet ------------------------------------------------

    fn publish_view(&mut self) {
        if audio::available() {
            if let Ok(s) = audio::sinks() {
                self.sinks = s;
            }
        }
        let now = input::now_ms();
        let devices: Vec<Value> = {
            let mut all: Vec<Value> = self
                .devices
                .values()
                .map(|d| {
                    let ms = d.activity.load(Ordering::Relaxed);
                    json!({
                        "path": d.info.path, "name": d.info.name, "kind": d.info.kind(),
                        "seat": d.seat, "device_rule": d.info.device_rule(), "port_rule": d.info.port_rule(),
                        "active_ms_ago": if ms == 0 { Value::Null } else { json!(now.saturating_sub(ms)) },
                    })
                })
                .collect();
            // Enheter utan plats (ingen regel och inget admin-skrivbord).
            for info in input::scan() {
                if !self.devices.contains_key(&info.path) {
                    all.push(json!({
                        "path": info.path, "name": info.name, "kind": info.kind(), "seat": null,
                        "device_rule": info.device_rule(), "port_rule": info.port_rule(), "active_ms_ago": null,
                    }));
                }
            }
            all.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
            all
        };
        let seats: Vec<Value> = self
            .cfg
            .seats
            .iter()
            .map(|c| {
                let rt = self.seats.iter().find(|s| s.cfg.name == c.name);
                json!({
                    "config": c,
                    "output": rt.map(|s| s.output.clone()),
                    "status": rt.map(|s| s.status.clone()).unwrap_or_else(|| "startas inte (ingen skärm)".into()),
                })
            })
            .collect();
        let apps: Vec<Value> = self
            .wolf
            .moonlight_apps()
            .unwrap_or_default()
            .iter()
            .map(|a| json!({"id": a["id"], "title": a["title"], "image": a["runner"]["image"]}))
            .collect();
        let mut catalog: Vec<String> = self
            .wolf
            .profiles()
            .unwrap_or_default()
            .iter()
            .filter(|p| p["id"] != wolf::MOONLIGHT_PROFILE)
            .flat_map(|p| p["apps"].as_array().cloned().unwrap_or_default())
            .filter_map(|a| a["title"].as_str().map(str::to_string))
            .collect();
        catalog.sort();
        catalog.dedup();

        let view = json!({
            "seats": seats,
            "outputs": self.outputs.iter().map(|(n, d)| json!({"name": n, "desc": d})).collect::<Vec<_>>(),
            "sinks": self.sinks,
            "devices": devices,
            "desktop": self.cfg.desktop,
            "network": network_mode(),
            "moonlight_apps": apps,
            "catalog": catalog,
            "messages": self.messages,
        });
        self.shared.lock().unwrap().view = view;
    }
}

/// Öppnar en aktivitetshanterare inne i platsens container (XFCE eller Sway).
fn open_task_manager(seat: &str) -> Result<()> {
    let out = Command::new("podman")
        .args([
            "ps",
            "--format",
            "{{.Names}}",
            "--filter",
            &format!("name=WoofSeat-{seat}_"),
        ])
        .output()
        .context("podman ps")?;
    let names = String::from_utf8_lossy(&out.stdout);
    let ctr = names
        .lines()
        .next()
        .context("hittar inte platsens container")?;
    let script = r#"if [ -S "$XDG_RUNTIME_DIR/sway.socket" ]; then
  SWAYSOCK="$XDG_RUNTIME_DIR/sway.socket" swaymsg exec xfce4-taskmanager
else
  DISPLAY=:0 xfce4-taskmanager
fi"#;
    let status = Command::new("podman")
        .args(["exec", "-d", "-u", "retro", ctr, "sh", "-c", script])
        .status()
        .context("podman exec")?;
    anyhow::ensure!(status.success(), "kunde inte starta aktivitetshanteraren");
    Ok(())
}

/// En tråd per plats som skickar inmatning till Wolf, och slår ihop musrörelser
/// som hunnit samlas på hög så att musen inte släpar efter.
fn spawn_sender(wolf: WolfClient, session: Arc<Mutex<Option<String>>>, rx: Receiver<Outgoing>) {
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut batch = vec![first];
            while let Ok(more) = rx.try_recv() {
                batch.push(more);
            }
            let mut out: Vec<Vec<u8>> = Vec::new();
            let (mut dx, mut dy) = (0i32, 0i32);
            for msg in batch {
                match msg {
                    Outgoing::MouseMove(x, y) => {
                        dx += x;
                        dy += y;
                    }
                    Outgoing::Packet(p) => {
                        push_move(&mut out, &mut dx, &mut dy);
                        out.push(p);
                    }
                }
            }
            push_move(&mut out, &mut dx, &mut dy);

            let Some(id) = session.lock().unwrap().clone() else {
                continue;
            };
            for p in out {
                if let Err(e) = wolf.send_input(&id, &packets::to_hex(&p)) {
                    log::debug!("inmatning till session {id} misslyckades: {e:#}");
                }
            }
        }
    });
}

fn push_move(out: &mut Vec<Vec<u8>>, dx: &mut i32, dy: &mut i32) {
    if *dx != 0 || *dy != 0 {
        out.push(packets::mouse_move_rel(
            input::clamp16(*dx),
            input::clamp16(*dy),
        ));
        *dx = 0;
        *dy = 0;
    }
}
