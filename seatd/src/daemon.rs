//! Själva tjänsten.
//!
//! Varje plats är en Wolf-lobby: skrivbordet körs i lobbyn och lever vidare oavsett vem
//! som tittar. Den lokala skärmen är en egen Wolf-session som ansluts till lobbyn, och
//! Moonlight-klienter ansluts till samma lobby. Lokal visning kan slås
//! av och på medan skrivbordet fortsätter.
//!
//! Webbgränssnittet ändrar konfigurationen och skickar kommandon via `Shared`;
//! huvudloopen anpassar sig.

use crate::airplay;
use crate::audio;
use crate::config::{self, Config, MoonlightResize, SeatConfig, MOONLIGHT_SEAT};
use crate::input::{self, DeviceCtx, DeviceInfo, Hotkey, Outgoing, Rule};
use crate::login;
use crate::memory;
use crate::mic;
use crate::packets;
use crate::pad;
use crate::priority;
use crate::seatnet;
use crate::sound;
use crate::sway::{self, Sway};
use crate::system;
use crate::wolf::{self, WolfClient};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const WOOF_IMAGE_PREFIX: &str = "ghcr.io/karlandreasa/woof-";
/// Woofs egna appar, valbara för platserna.
const DESKTOP_APP: &str = "Skrivbord";
const KDE_APP: &str = "Skrivbord KDE";
/// Så länge ska datorn ha varit oanvänd innan dedup får köras.
const DEDUP_IDLE_MINUTES: u64 = 10;
const STEAM_APP: &str = "Steam Big Picture";
/// Woofs egna skrivbord och vad de heter för användaren.
pub const CHOICES: [(&str, &str); 3] = [
    (KDE_APP, "KDE"),
    (DESKTOP_APP, "XFCE"),
    (STEAM_APP, "Steam Big Picture"),
];
/// Det enda Woof själv visar i Moonlight (se `login`).
const LOGIN_APP: &str = "Logga in";
/// Hemmappar som håller på att raderas.
const TRASH: &str = ".borttagen-";
/// Skrivbord i Moonlight som inte hör till någon plats (läggs till för hand).
const SEPARATE_DESKTOP: &str = "Separat skrivbord";
/// Appar utan plats delar datorns adress: med egen adress skulle varje start ta en ny ur
/// routern (se `seatnet`).
const SEPARATE_NETWORK: &str = "podman";
/// Testpaketet (skriptet bäddas in så att det fungerar även på system som saknar filen).
const TESTPAKET_SCRIPT: &str = include_str!("../../system_files/usr/libexec/woof/testpaket");
/// Woof-version (commit) som binären byggdes från; sätts av GitHub Actions.
const WOOF_VERSION: &str = match option_env!("WOOF_VERSION") {
    Some(v) => v,
    None => "från systemavbildningen",
};

/// Woofs beständiga data (kan ändras med WOOF_STATE_DIR, används av testerna).
fn state_dir() -> PathBuf {
    std::env::var("WOOF_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| "/var/lib/woof".into())
}
/// Woofs körtidsfiler (kan ändras med WOOF_RUN_DIR, används av testerna).
fn run_dir() -> PathBuf {
    std::env::var("WOOF_RUN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| "/run/woof".into())
}
fn ssh_dir() -> PathBuf {
    std::env::var("WOOF_SSH_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| "/root/.ssh".into())
}
fn apps_marker() -> PathBuf {
    state_dir().join("moonlight-apps-initialized")
}
fn lobby_state_file() -> PathBuf {
    state_dir().join("lobbies.json")
}
fn network_env() -> PathBuf {
    run_dir().join("network.env")
}
fn wolf_env() -> PathBuf {
    run_dir().join("wolf.env")
}

/// Kommandon från webbgränssnittet.
pub enum WebCommand {
    RestartSeat(String),
    /// Stänger ett skrivbord som startats för Moonlight.
    CloseDesktop(String),
    SetLocal(String, bool),
    KickMoonlight(String),
    /// En klient som loggat in vill till användarens skrivbord. `app`: valt skrivbord, om inget körs.
    OpenDesktop {
        session: String,
        user: String,
        app: Option<String>,
        reply: SyncSender<Value>,
    },
    /// Raderar hemmappen för en användare som tagits bort ur inställningarna.
    DeleteHome(String),
    RestartWolf,
    DeleteApp(String),
    AddApp(String),
    Pair {
        secret: String,
        pin: String,
    },
    Unpair(String),
    CheckUpdates,
    UpdateNow,
    Reboot,
    Testpaket,
    /// Fjärrinloggning med SSH-nyckel (root, bara nyckel).
    Ssh {
        enabled: bool,
        keys: String,
    },
}

/// Delas mellan huvudloopen och webbgränssnittet.
pub struct Shared {
    pub cfg: Config,
    pub cfg_path: PathBuf,
    pub cfg_version: u64,
    pub view: Value,
    pub commands: Vec<WebCommand>,
    pub login: login::State,
    /// Hemmapparnas storlek i byte, räknas på begäran. None = räknar.
    pub sizes: HashMap<String, Option<u64>>,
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

#[derive(Default)]
struct UpdateState {
    running: bool,
    last_result: String,
    version: Option<system::SystemVersion>,
    last_auto_day: i64,
    reboot_wanted: bool,
    log: Vec<String>,
}

struct SeatRt {
    cfg: SeatConfig,
    output: Option<String>,
    output_desc: String,
    workspace: String,
    video_socket: String,
    lobby_id: Option<String>,
    lobby_key: String,
    /// Skrivbordets bredd, höjd och Hz just nu. None = okänt (det kördes redan när vi startade).
    size: Option<(u32, u32, u32)>,
    /// Ljudutgången som valdes när den lokala visningen startade.
    sink: Option<String>,
    session: Arc<Mutex<Option<String>>>,
    tx: Sender<Outgoing>,
    /// Skrivbordets container, dit platsens handkontroller kopplas.
    desktop: pad::Desktop,
    restarts: u32,
    /// Väntar på att skrivbordsavbildningen hämtas.
    pulling: bool,
    last_viewer_launch: Instant,
    last_ctrl_alt_del: Option<Instant>,
    status: String,
    local_on: bool,
    screen_on: bool,
    /// Senaste inmatning eller start (ms), för skärmsläckning och viloläge.
    last_input_ms: u64,
    moonlight: usize,
}

struct DevRt {
    info: DeviceInfo,
    seat: String,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    activity: Arc<AtomicU64>,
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
    memory: Vec<memory::Memory>,
    sinks: Vec<audio::Sink>,
    sources: Vec<audio::Sink>,
    /// Mikrofoner som skickas till skrivborden, per plats.
    mics: HashMap<String, mic::Feed>,
    priority: priority::Priority,
    /// Skrivbordens ljud till ljudkorten, per plats.
    sounds: HashMap<String, sound::Feed>,
    /// När varje Moonlight-session med automatisk inloggning först syntes (se `join_moonlight`).
    ml_seen: HashMap<String, Instant>,
    /// Sessioner som automatiskt har fått ett skrivbord startat.
    ml_opened: HashSet<String>,
    /// Skärmar som skiljer sig från `outputs`, sedda en gång (se `check_outputs`).
    outputs_seen: Option<Vec<String>>,
    /// Igångsatta AirPlay-mottagare per plats.
    airplay: HashMap<String, airplay::Receiver>,
    outputs: Vec<sway::Output>,
    updates: Arc<Mutex<UpdateState>>,
    dedup_status: String,
    /// Skrivbord för användare utan fysisk plats. Startas när en Moonlight-klient vill ha dem.
    moonlight_seats: Vec<SeatConfig>,
    /// Om bees ska köras just nu. None = inte bestämt sedan start eller ändrad inställning.
    dedup_running: Option<bool>,
    /// Senaste aktivitet totalt (ms), inkl. Moonlight och uppvaknande.
    last_any_activity_ms: u64,
    /// Skrivbordsavbildningar som hämtas i bakgrunden: avbildning → None (pågår) eller
    /// Some(resultat). Wolf väntar bara ~20 s när ett skrivbord skapas, så första
    /// hämtningen måste vara klar innan.
    pulls: Arc<Mutex<HashMap<String, PullState>>>,
}

/// None: hämtning pågår, Some: klar (med resultat).
type PullState = Option<Result<(), String>>;

/// Utfall av att starta en plats skrivbord.
enum LobbyStart {
    Ready,
    /// Skrivbordsavbildningen hämtas fortfarande; försök igen senare (räknas inte som fel).
    Pulling(String),
}

pub fn network_mode() -> String {
    read_env(&network_env(), "WOOF_NETWORK").unwrap_or_else(|| "podman".into())
}

/// Öppnar Steam Big Picture ovanpå platsens skrivbord. Sköts i bakgrunden: skrivbordet kan
/// behöva en stund på sig att starta (woof-bigpicture i avbildningen väntar på det).
fn open_big_picture(seat: &str, lobby: &str) {
    let container = format!("WoofSeat-{seat}_{lobby}");
    std::thread::spawn(move || {
        for _ in 0..30 {
            let o = Command::new("podman")
                .args(["exec", "-u", "1000", &container, "woof-bigpicture"])
                .output();
            match o {
                Ok(o) if o.status.success() => {
                    log::info!("{container}: öppnar Steam Big Picture");
                    return;
                }
                Ok(o) if o.status.code() == Some(125) => {}
                Ok(o) => {
                    let e = String::from_utf8_lossy(&o.stderr);
                    log::warn!("{container}: Big Picture: {}", e.trim());
                    return;
                }
                Err(e) => return log::warn!("{container}: Big Picture: {e}"),
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        log::warn!("{container}: Big Picture: skrivbordet startade aldrig");
    });
}

fn read_env(file: &Path, key: &str) -> Option<String> {
    std::fs::read_to_string(file).ok().and_then(|t| {
        t.lines()
            .find_map(|l| {
                l.strip_prefix(&format!("{key}="))
                    .map(|v| v.trim().to_string())
            })
            .filter(|v| !v.is_empty())
    })
}

/// Känner programmet i Wolf-containern till namnet på en egen ändring?
fn wolf_has(name: &str) -> Result<bool> {
    let status = Command::new("podman")
        .args(["exec", "wolf", "grep", "-qF", name, "/wolf/wolf"])
        .status()?;
    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!("kunde inte kontrollera Wolf ({status})"),
    }
}

/// Bredd, höjd och Hz som en Moonlight-klient har begärt. Orimliga värden ersätts.
fn client_mode(session: &Value, or: (u32, u32, u32)) -> (u32, u32, u32) {
    let num = |k: &str, min: u64, max: u64, or: u32| {
        session[k]
            .as_u64()
            .filter(|v| (min..=max).contains(v))
            .map_or(or, |v| v as u32)
    };
    (
        num("video_width", 320, 7680, or.0),
        num("video_height", 200, 4320, or.1),
        num("video_refresh_rate", 24, 240, or.2),
    )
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
            memory: Vec::new(),
            sinks: vec![],
            sources: vec![],
            mics: HashMap::new(),
            sounds: HashMap::new(),
            priority: priority::Priority::default(),
            ml_seen: HashMap::new(),
            ml_opened: HashSet::new(),
            airplay: HashMap::new(),
            outputs_seen: None,
            outputs: vec![],
            updates: Arc::new(Mutex::new(UpdateState::default())),
            dedup_status: String::new(),
            moonlight_seats: vec![],
            dedup_running: None,
            last_any_activity_ms: input::now_ms(),
            pulls: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn note(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        log::info!("{msg}");
        self.messages.push(msg);
        if self.messages.len() > 40 {
            self.messages.remove(0);
        }
    }

    pub fn run(mut self) -> Result<()> {
        std::fs::create_dir_all(&self.cfg.wolf.socket_dir).ok();
        std::fs::create_dir_all(state_dir()).ok();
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
        self.apply_dedup();
        self.apply_timezone();
        self.restore_moonlight_seats();
        self.empty_trash();
        if let Err(e) = login::spawn(&run_dir(), self.shared.clone()) {
            self.note(format!("inloggningen i Moonlight kunde inte starta: {e:#}"));
        }
        {
            let u = self.updates.clone();
            std::thread::spawn(move || {
                let v = system::system_version().ok();
                u.lock().unwrap().version = v;
            });
        }
        self.reconcile_seats(false);

        let mut last_slow = Instant::now() - Duration::from_secs(10);
        let mut last_session_check = Instant::now();
        let mut last_join = Instant::now();
        let mut last_minute = Instant::now();
        while !self.stop.load(Ordering::SeqCst) {
            while let Ok(hk) = self.hotkey_rx.try_recv() {
                self.handle_hotkey(hk);
            }
            self.handle_web_commands();

            self.sync_config();

            self.power_tick_fast();
            if last_join.elapsed() >= Duration::from_secs(1) {
                last_join = Instant::now();
                self.join_moonlight();
            }
            if last_slow.elapsed() >= Duration::from_secs(2) {
                last_slow = Instant::now();
                self.scan_devices();
                let check = last_session_check.elapsed() >= Duration::from_secs(5);
                if check {
                    last_session_check = Instant::now();
                    self.check_memory();
                }
                if check {
                    self.check_outputs();
                }
                self.supervise_seats(check);
                if check {
                    self.supervise_airplay();
                    self.supervise_mics();
                    self.supervise_sound();
                    self.supervise_priority();
                    self.supervise_dedup();
                    if let Err(e) = self.publish_login_app() {
                        log::warn!("Moonlight-listan: {e:#}");
                    }
                }
                self.publish_view();
            }
            if last_minute.elapsed() >= Duration::from_secs(60) {
                last_minute = Instant::now();
                self.power_tick_slow();
                self.updates_tick();
            }
            std::thread::sleep(Duration::from_millis(200));
        }

        log::info!(
            "avslutar: släpper enheter och stänger lokala visningar (skrivborden lever vidare)"
        );
        for d in self.devices.values() {
            d.stop.store(true, Ordering::SeqCst);
        }
        self.mics.clear();
        self.sounds.clear();
        for seat in self.airplay.keys() {
            airplay::stop(seat);
        }
        for i in 0..self.seats.len() {
            self.stop_local(i);
        }
        Ok(())
    }

    /// Skriver valet av tidsstämplar till Wolfs konfiguration. Wolf läser den bara när den startar.
    fn apply_timestamps(&mut self, config_file: &Path) -> Result<()> {
        // En Wolf utan inställningen kan inte starta någon Moonlight-ström alls med den i raden.
        let wanted = self.cfg.wolf.real_timestamps;
        let on = wanted && wolf_has("real_timestamps")?;
        if wanted && !on {
            self.note("den här versionen av Wolf saknar riktiga tidsstämplar i Moonlight");
        }
        if wolf::set_real_timestamps(config_file, on)? {
            self.note(format!(
                "riktiga tidsstämplar i Moonlight {}, startar om Wolf",
                if on { "på" } else { "av" }
            ));
            self.restart_wolf();
        }
        Ok(())
    }

    /// Varje plats behöver en egen fast klient i Wolf för sin lokala session.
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
        if let Err(e) = self.apply_timestamps(&path) {
            self.note(format!("Moonlights tidsstämplar: {e:#}"));
        }
        let missing = wolf::seats_without_client(&path, &names)?;
        if missing.is_empty() {
            return Ok(());
        }
        match missing
            .iter()
            .try_for_each(|s| self.wolf.add_seat_client(s))
        {
            Ok(()) => {
                log::info!("nya klienter i Wolf: {}", missing.join(", "));
                return Ok(());
            }
            Err(e) => log::warn!("Wolf kan inte lägga till klienter medan den kör: {e:#}"),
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
            s.lobby_id = None;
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

    /// Första gången: ta bort Wolfs egna appar, så att Moonlight bara visar inloggningen
    /// (se `publish_login_app`). Annat läggs till i webbgränssnittet.
    fn ensure_moonlight_apps(&mut self) -> Result<()> {
        let first = !apps_marker().exists();
        for app in self.wolf.moonlight_apps()? {
            let title = app["title"].as_str().unwrap_or("");
            // Tidigare versioners "Skrivbord" var ett eget skrivbord, inte platsens.
            let old = title == DESKTOP_APP && !wolf::is_login_app(&app);
            if old || (first && ["Wolf UI", "Test ball"].contains(&title)) {
                self.wolf
                    .delete_app(app["id"].as_str().unwrap_or_default())?;
            }
        }
        if first {
            std::fs::write(apps_marker(), "")?;
        }
        Ok(())
    }

    /// Woofs egna appar, som bygger på motsvarande app i Wolfs katalog.
    fn woof_app(&self, title: &str) -> Result<Option<Value>> {
        let (src_title, image, name) = match title {
            DESKTOP_APP => ("Desktop (xfce)", "xfce", "WoofDesktop"),
            KDE_APP => ("Desktop (xfce)", "kde", "WoofDesktopKde"),
            // Äldre inställningar: Big Picture är nu skrivbordet med Steam ovanpå.
            STEAM_APP => ("Desktop (xfce)", "xfce", "WoofDesktop"),
            _ => return Ok(None),
        };
        let mut app = self
            .wolf
            .find_app(src_title)?
            .with_context(|| format!("hittar inte '{src_title}' i Wolfs appar"))?;
        app["title"] = json!(title);
        app["id"] = json!(wolf::app_id(image));
        app["runner"]["image"] = json!(format!("{WOOF_IMAGE_PREFIX}{image}:latest"));
        app["runner"]["name"] = json!(name);
        Ok(Some(app))
    }

    /// Lägger upp en app i Moonlight som startar för sig, skild från platserna.
    fn add_woof_app(&mut self, kind: &str) -> Result<()> {
        let title = match kind {
            "desktop" => SEPARATE_DESKTOP,
            other => other,
        };
        if self
            .wolf
            .moonlight_apps()?
            .iter()
            .any(|a| a["title"] == title)
        {
            return Ok(());
        }
        let source = if kind == "desktop" {
            DESKTOP_APP
        } else {
            title
        };
        let app = match self.woof_app(source)? {
            Some(mut app) => {
                app["title"] = json!(title);
                self.customize_runner(&mut app["runner"], SEPARATE_NETWORK)?;
                app
            }
            // En app från Wolfs katalog (andra profiler) kopieras som den är.
            None => self
                .wolf
                .find_app(title)?
                .with_context(|| format!("hittar ingen app '{title}'"))?,
        };
        self.wolf.add_app(&app)?;
        self.note(format!("Moonlight: lade till '{title}'"));
        Ok(())
    }

    /// Valet "Logga in" i Moonlight: inloggningsappen i en egen container, byggd på samma avbildning
    /// som skrivbordet (se `login`). `join_moonlight` och `open_desktop` släpper sedan in klienten.
    fn publish_login_app(&mut self) -> Result<()> {
        let mut app = self
            .woof_app(DESKTOP_APP)?
            .context("Woofs skrivbord saknas")?;
        let image = app["runner"]["image"].as_str().unwrap_or("").to_string();
        // Wolf väntar inte på en hämtning. Visa valet först när det fungerar.
        if !self.image_ready(&image)? {
            return Ok(());
        }
        app["title"] = json!(LOGIN_APP);
        app["id"] = json!(wolf::login_app_id());
        app["icon_png_path"] = json!("");
        // Samma slags minne som skrivborden: annars bryts strömmen vid bytet till skrivbordet.
        app["video_producer_buffer_caps"] = json!(wolf::BUFFER_CAPS);
        app["runner"]["name"] = json!(login::RUNNER);
        app["runner"]["mounts"] = json!(login::mounts(&run_dir()));
        self.customize_runner(&mut app["runner"], SEPARATE_NETWORK)?;
        let key = |a: &Value| {
            let r = &a["runner"];
            json!([
                a["id"],
                a["title"],
                a["video_producer_buffer_caps"],
                a["h264_gst_pipeline"],
                r["name"],
                r["image"],
                r["env"],
                r["mounts"],
            ])
        };
        let mut found = false;
        for old in self.wolf.moonlight_apps()? {
            if !wolf::is_login_app(&old) {
                continue;
            }
            if !found && key(&old) == key(&app) {
                found = true;
            } else {
                self.wolf
                    .delete_app(old["id"].as_str().unwrap_or_default())?;
            }
        }
        if !found {
            self.wolf.add_app(&app)?;
        }
        Ok(())
    }

    /// Är platsens skrivbord ett av Woofs egna? De har Steam.
    fn has_steam(&self, sc: &SeatConfig) -> bool {
        let app = sc.app.as_deref().unwrap_or(&self.cfg.wolf.app);
        [DESKTOP_APP, KDE_APP, STEAM_APP].contains(&app)
    }

    /// Skärmar som kopplats in eller ur: starta, flytta eller pausa den lokala visningen.
    /// Ändringen ska synas två gånger i rad (5 s emellan), så att en skärm som bara byter
    /// läge eller vaknar inte räknas.
    fn check_outputs(&mut self) {
        // En skärm som Woof själv släckt kan försvinna helt. Den ska vara kvar på sin plats,
        // annars kan rörelse på musen inte tända den igen.
        if self
            .seats
            .iter()
            .any(|s| s.output.is_some() && !s.screen_on)
        {
            self.outputs_seen = None;
            return;
        }
        let Ok(now) = self.sway.outputs() else {
            return;
        };
        let ids = |o: &[sway::Output]| o.iter().map(sway::Output::id).collect::<Vec<_>>();
        let (new, old) = (ids(&now), ids(&self.outputs));
        if new == old {
            self.outputs_seen = None;
        } else if self.outputs_seen.as_ref() == Some(&new) {
            self.outputs_seen = None;
            for o in new.iter().filter(|o| !old.contains(o)) {
                self.note(format!("skärm inkopplad: {o}"));
            }
            for o in old.iter().filter(|o| !new.contains(o)) {
                self.note(format!("skärm urkopplad: {o}"));
            }
            self.reconcile_seats(true);
        } else {
            self.outputs_seen = Some(new);
        }
    }

    /// Den som spelar får större del av processor och disk än de andra platserna.
    fn supervise_priority(&mut self) {
        let containers: Vec<String> = self
            .seats
            .iter()
            .filter_map(|s| Some(format!("WoofSeat-{}_{}", s.cfg.name, s.lobby_id.as_ref()?)))
            .collect();
        for (name, playing) in self.priority.tick(&containers) {
            let seat = name.trim_start_matches("WoofSeat-").split('_').next();
            log::info!(
                "plats '{}': {}",
                seat.unwrap_or(&name),
                if playing {
                    "spelar, får företräde till processor och disk"
                } else {
                    "spelar inte längre, vanligt företräde"
                }
            );
        }
    }

    /// Dedup körs bara när ingen har använt datorn på en stund: även med lägsta företräde tar
    /// bees en hel processorkärna medan nyhämtade spel gås igenom.
    fn supervise_dedup(&mut self) {
        if !self.cfg.storage.dedup {
            return;
        }
        let idle = self.idle_for(DEDUP_IDLE_MINUTES) && !self.priority.anyone_playing();
        if self.dedup_running == Some(idle) {
            return;
        }
        self.dedup_running = Some(idle);
        self.dedup_status = match system::run_dedup(idle) {
            Ok(s) => s,
            Err(e) => format!("fel: {e:#}"),
        };
        log::info!("dedup: {}", self.dedup_status);
    }

    /// Spelar skrivbordens ljud på platsernas ljudkort så länge de visas lokalt.
    fn supervise_sound(&mut self) {
        let wanted: HashMap<String, (String, String)> = self
            .seats
            .iter()
            .filter(|s| s.session.lock().unwrap().is_some())
            .filter_map(|s| Some((s.cfg.name.clone(), (s.lobby_id.clone()?, s.sink.clone()?))))
            .collect();
        if wanted.is_empty() {
            self.sounds.clear();
            return;
        }
        // Svarar inte ljudservern får det som spelar vara i fred till nästa gång.
        let (Ok(playing), Ok(sinks)) = (sound::playing(), audio::sinks()) else {
            return;
        };
        // En utgång som saknas (urkopplad, avstängd högtalare) ger tystnad tills den är tillbaka.
        let wanted: HashMap<String, (String, String)> = wanted
            .into_iter()
            .filter_map(|(seat, (lobby, sink))| {
                Some((seat, (lobby, audio::find_sink(&sinks, &sink)?)))
            })
            .collect();
        self.sounds.retain(|seat, f| {
            wanted
                .get(seat)
                .is_some_and(|(lobby, sink)| *lobby == f.lobby && *sink == f.sink)
                && f.healthy(seat, &playing)
        });
        for (seat, (lobby, sink)) in wanted {
            if self.sounds.contains_key(&seat) {
                continue;
            }
            match sound::start(&run_dir(), &seat, &lobby, &sink) {
                Ok(f) => {
                    log::info!("plats '{seat}': ljudet spelas på {sink}");
                    self.sounds.insert(seat, f);
                }
                Err(e) => log::warn!("plats '{seat}': ljud: {e:#}"),
            }
        }
    }

    /// Skickar platsernas valda mikrofoner till skrivborden och slutar när valet ändras,
    /// skrivbordet byts eller mikrofonen kopplas ur.
    fn supervise_mics(&mut self) {
        self.sources = audio::sources().unwrap_or_default();
        let wanted: HashMap<String, (String, String)> = self
            .seats
            .iter()
            .filter(|s| self.sources.iter().any(|m| m.name == s.cfg.microphone))
            .filter_map(|s| {
                Some((
                    s.cfg.name.clone(),
                    (s.lobby_id.clone()?, s.cfg.microphone.clone()),
                ))
            })
            .collect();
        self.mics.retain(|seat, f| {
            wanted
                .get(seat)
                .is_some_and(|(lobby, source)| *lobby == f.lobby && *source == f.source)
                && f.alive()
        });
        for (seat, (lobby, source)) in wanted {
            if self.mics.contains_key(&seat) || !mic::pipe(&run_dir(), &seat).exists() {
                continue;
            }
            match mic::start(&run_dir(), &seat, &lobby, &source) {
                Ok(f) => {
                    log::info!("plats '{seat}': mikrofon {source}");
                    self.mics.insert(seat, f);
                }
                Err(e) => log::warn!("plats '{seat}': mikrofon: {e:#}"),
            }
        }
    }

    /// Startar, byter och stoppar AirPlay-mottagarna så att de följer platserna. En mottagare
    /// hör till ett visst skrivbord och görs om när skrivbordet startas om.
    fn supervise_airplay(&mut self) {
        // Utan egna adresser (wifi) når telefoner bara datorns adress: en mottagare i taget.
        let shared = network_mode() == "podman";
        let wanted: HashMap<String, String> = self
            .seats
            .iter()
            .filter(|s| s.cfg.airplay)
            .take(if shared { 1 } else { usize::MAX })
            .filter_map(|s| Some((s.cfg.name.clone(), s.lobby_id.clone()?)))
            .collect();
        let old: Vec<String> = self
            .airplay
            .iter()
            .filter(|(seat, r)| wanted.get(*seat) != Some(&r.lobby) || !r.alive())
            .map(|(seat, _)| seat.clone())
            .collect();
        for seat in old {
            airplay::stop(&seat);
            self.airplay.remove(&seat);
        }
        for (seat, lobby) in wanted {
            if self.airplay.contains_key(&seat) || !airplay::seat_has_audio(&run_dir(), &seat) {
                continue;
            }
            match self.image_ready(airplay::IMAGE) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    log::warn!("AirPlay: {e:#}");
                    continue;
                }
            }
            match airplay::start(&run_dir(), &seat, &lobby, shared) {
                Ok(r) => {
                    self.note(format!("plats '{seat}': AirPlay-mottagare igång"));
                    self.airplay.insert(seat, r);
                }
                Err(e) => log::warn!("plats '{seat}': AirPlay: {e:#}"),
            }
        }
    }

    /// Klienter med automatisk inloggning ansluts till sin användares skrivbord. Görs två
    /// sekunder efter att sessionen dök upp: Wolf kopplar först sin egen inmatning till den.
    fn join_moonlight(&mut self) {
        let sessions = self.wolf.sessions().unwrap_or_default();
        let alive = |id: &String| sessions.iter().any(|s| s["client_id"] == id.as_str());
        self.ml_seen.retain(|id, _| alive(id));
        self.ml_opened.retain(alive);
        self.shared.lock().unwrap().login.asked.retain(alive);
        let mut wants = Vec::new();
        for s in &sessions {
            let (Some(app), Some(id)) = (s["app_id"].as_str(), s["client_id"].as_str()) else {
                continue;
            };
            let client = self.cfg.clients.iter().find(|c| c.id == id);
            let Some(user) = client.map(|c| c.user.clone()).filter(|u| !u.is_empty()) else {
                continue;
            };
            if app != wolf::login_app_id() {
                continue;
            }
            let Some(seat) = self.seats.iter().find(|r| r.cfg.user() == user) else {
                // Skrivbordet har stängts sedan klienten kom in: låt den välja själv.
                if !self.ml_opened.insert(id.to_string()) {
                    self.shared.lock().unwrap().login.asked.insert(id.into());
                    continue;
                }
                let app = self.cfg.user_app(&user);
                self.open_moonlight_seat(&user, app, s);
                return;
            };
            if let Some(lobby) = &seat.lobby_id {
                wants.push((id.to_string(), seat.cfg.name.clone(), lobby.clone()));
            }
        }
        if wants.is_empty() {
            return;
        }
        let Ok(lobbies) = self.wolf.lobbies() else {
            return;
        };
        for (id, seat, lobby) in wants {
            let seen = *self.ml_seen.entry(id.clone()).or_insert_with(Instant::now);
            self.ml_opened.insert(id.clone());
            let joined = lobbies.iter().any(|l| {
                l["connected_sessions"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|c| c == id.as_str()))
            });
            if joined || seen.elapsed() < Duration::from_secs(2) {
                continue;
            }
            // Storleken först, så att klienten får rätt bild direkt.
            if let Ok(i) = self.seat_index(&seat) {
                let info = sessions.iter().find(|s| s["client_id"] == id.as_str());
                self.fit_to_client(i, info);
            }
            match self.wolf.join_lobby(&lobby, &id, None) {
                Ok(()) => log::info!("plats '{seat}': Moonlight-klient {id} ansluten"),
                Err(e) => log::warn!("plats '{seat}': Moonlight-klient {id}: {e:#}"),
            }
        }
    }

    /// Släpper in en klient som loggat in. Startar användarens skrivbord om det inte körs.
    /// Svaret går till inloggningsappen: "ok", "wait" (fråga igen) eller "error".
    fn open_desktop(&mut self, session: &str, user: &str, choice: Option<String>) -> Result<Value> {
        // Användaren kan vara alldeles ny.
        self.sync_config();
        let sessions = self.wolf.sessions()?;
        let info = sessions
            .iter()
            .find(|s| s["client_id"] == session)
            .context("anslutningen finns inte längre")?;
        anyhow::ensure!(
            self.cfg.user(user).is_some(),
            "användaren finns inte längre"
        );
        if !self.seats.iter().any(|s| s.cfg.user() == user) {
            let saved = self.cfg.user_app(user);
            let choice = choice
                .filter(|c| CHOICES.iter().any(|(app, _)| app == c) || saved.as_ref() == Some(c));
            if let Some(app) = choice.clone().filter(|c| saved.as_ref() != Some(c)) {
                // Förvalt nästa gång.
                let res = self.shared.lock().unwrap().update_cfg(|c| {
                    if let Some(u) = c.users.iter_mut().find(|u| u.id == user) {
                        u.app = app;
                    }
                    Ok(())
                });
                if let Err(e) = res {
                    log::warn!("kunde inte spara valet av skrivbord: {e:#}");
                }
            }
            self.open_moonlight_seat(user, choice.or(saved), info);
        }
        let idx = self
            .seats
            .iter()
            .position(|s| s.cfg.user() == user)
            .context("skrivbordet kunde inte startas")?;
        let seat = &self.seats[idx];
        if seat.pulling {
            return Ok(json!({
                "wait": "Hämtar skrivbordet. Första gången kan det ta en stund…"
            }));
        }
        let Some(lobby) = seat.lobby_id.clone() else {
            anyhow::bail!("skrivbordet kunde inte startas ({})", seat.status);
        };
        self.fit_to_client(idx, Some(info));
        self.wolf.join_lobby(&lobby, session, None)?;
        log::info!(
            "plats '{}': {user} loggade in från {session}",
            self.seats[idx].cfg.name
        );
        Ok(json!({ "ok": true }))
    }

    /// Ger platsens skrivbord klientens upplösning, om platsens val tillåter det. Utan klient får
    /// det tillbaka skärmens; finns ingen skärm behåller det storleken till nästa klient.
    fn fit_to_client(&mut self, idx: usize, client: Option<&Value>) {
        let s = &self.seats[idx];
        let own = (s.cfg.width, s.cfg.height, s.cfg.refresh);
        let screen = s.output.is_some();
        let follow = match s.cfg.moonlight_resize {
            MoonlightResize::NoScreen => !screen,
            MoonlightResize::Always => true,
            MoonlightResize::Never => false,
        };
        let want = match client {
            Some(c) if follow => client_mode(c, own),
            None if follow && !screen => return,
            _ => own,
        };
        let Some(lobby) = s.lobby_id.clone().filter(|_| s.size != Some(want)) else {
            return;
        };
        let name = s.cfg.name.clone();
        let known = s.size.is_some();
        let pin = wolf::pin_digits(&s.cfg.pin);
        // Även vid fel, så att det inte görs om var femte sekund.
        self.seats[idx].size = Some(want);
        match self.wolf.resize_lobby(&lobby, want, pin.as_deref()) {
            Ok(()) if known => log::info!(
                "plats '{name}': skrivbordet är nu {}x{}@{}",
                want.0,
                want.1,
                want.2
            ),
            Ok(()) => {}
            Err(e) => log::warn!("plats '{name}': kunde inte ändra skrivbordets storlek: {e:#}"),
        }
    }

    /// Startar ett skrivbord för en användare utan fysisk plats, i klientens upplösning.
    fn open_moonlight_seat(&mut self, user: &str, app: Option<String>, session: &Value) {
        let (width, height, refresh) = client_mode(session, (1920, 1080, 60));
        self.moonlight_seats.push(SeatConfig {
            name: format!("{MOONLIGHT_SEAT}{user}"),
            user: user.to_string(),
            output: String::new(),
            width,
            height,
            refresh,
            app,
            local: false,
            default: false,
            ..SeatConfig::new_default("")
        });
        self.note(format!(
            "startar skrivbordet för {} i Moonlight",
            self.cfg.user_name(user)
        ));
        self.reconcile_seats(true);
    }

    /// Skrivbord som startats för Moonlight-klienter och lever kvar sedan woof-seatd startades om.
    /// De som inte körs längre (Wolf eller datorn har startats om) startas först vid inloggning.
    fn restore_moonlight_seats(&mut self) {
        let running = self.wolf.lobbies().unwrap_or_default();
        for (name, (id, key)) in Self::lobby_state() {
            let (Some(user), Ok(key)) = (
                name.strip_prefix(MOONLIGHT_SEAT),
                serde_json::from_str::<Value>(&key),
            ) else {
                continue;
            };
            if !running.iter().any(|l| l["id"] == id.as_str()) {
                self.forget_lobby(&name);
                continue;
            }
            let num = |k: &str| key[k].as_u64().unwrap_or(0) as u32;
            self.moonlight_seats.push(SeatConfig {
                user: user.to_string(),
                output: String::new(),
                width: num("w"),
                height: num("h"),
                refresh: num("r"),
                app: key["app"].as_str().map(str::to_string),
                local: false,
                name: name.clone(),
                default: false,
                ..SeatConfig::new_default("")
            });
        }
    }

    /// Raderar en borttagen användares hemmapp. Mappen byter namn först, så att den är borta
    /// direkt även om raderingen tar tid.
    fn delete_home(&mut self, user: &str) -> Result<()> {
        // Ta till sig att användaren är borta, så att skrivbordet är stängt.
        self.sync_config();
        anyhow::ensure!(
            self.cfg.user(user).is_none() && !self.seats.iter().any(|s| s.cfg.user() == user),
            "filerna för '{user}' raderas inte: användaren finns kvar"
        );
        let homes = self.cfg.homes();
        let home = homes.join(wolf::seat_folder(user));
        let Ok(meta) = std::fs::symlink_metadata(&home) else {
            return Ok(());
        };
        anyhow::ensure!(meta.is_dir(), "{} är ingen mapp", home.display());
        let used = Command::new("podman")
            .args(["ps", "-q", "--filter"])
            .arg(format!("volume={}", home.display()))
            .output()
            .is_ok_and(|o| !o.stdout.is_empty());
        anyhow::ensure!(
            !used,
            "filerna i {} raderas inte: skrivbordet körs fortfarande",
            home.display()
        );
        let trash = homes.join(format!("{TRASH}{user}-{}", input::now_ms()));
        std::fs::rename(&home, &trash)?;
        self.note(format!("raderar filerna för '{user}'"));
        self.empty_trash();
        Ok(())
    }

    /// Raderar det som `delete_home` lagt undan, även om woof-seatd startats om under tiden.
    fn empty_trash(&self) {
        let homes = self.cfg.homes();
        std::thread::spawn(move || {
            for e in std::fs::read_dir(homes).into_iter().flatten().flatten() {
                if e.file_name().to_string_lossy().starts_with(TRASH) {
                    match std::fs::remove_dir_all(e.path()) {
                        Ok(()) => log::info!("raderade {}", e.path().display()),
                        Err(err) => log::warn!("kunde inte radera {}: {err}", e.path().display()),
                    }
                }
            }
        });
    }

    /// Språk, tangentbord och nätverk i en runner. `mac` sätts bara för platser.
    fn customize_runner(&self, runner: &mut Value, network: &str) -> Result<()> {
        if runner["type"]
            .as_str()
            .is_some_and(|t| t.eq_ignore_ascii_case("docker"))
        {
            let mut env = runner["env"].as_array().cloned().unwrap_or_default();
            wolf::apply_env(&mut env, &self.cfg.locale_env());
            // Inte i lobby_key: en ändrad tidszon ska inte stänga skrivbord som körs.
            wolf::apply_env(&mut env, &[format!("TZ={}", self.cfg.desktop.timezone)]);
            runner["env"] = Value::Array(env);
            wolf::apply_network(runner, network)?;
            // Dokumentportalen: filväljaren i Flatpak-program lämnar över filer den vägen.
            if Path::new("/dev/fuse").exists() {
                wolf::add_device(runner, "/dev/fuse");
            }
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
            self.customize_runner(&mut updated["runner"], SEPARATE_NETWORK)?;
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

    /// Datorns tidszon: styr bl.a. när på natten uppdateringar görs.
    fn apply_timezone(&mut self) {
        if let Err(e) = system::set_timezone(&self.cfg.desktop.timezone) {
            self.note(format!("tidszon: {e:#}"));
        }
    }

    fn apply_dedup(&mut self) {
        self.dedup_running = None;
        self.dedup_status =
            match system::apply_dedup(self.cfg.storage.dedup, self.cfg.storage.dedup_hash_mb) {
                Ok(s) => s,
                Err(e) => format!("fel: {e:#}"),
            };
    }

    // --- Webbkommandon och ny konfiguration -----------------------------------

    fn handle_web_commands(&mut self) {
        let cmds: Vec<WebCommand> = std::mem::take(&mut self.shared.lock().unwrap().commands);
        for c in cmds {
            let res: Result<()> = (|| {
                match c {
                    WebCommand::RestartSeat(name) => {
                        let i = self.seat_index(&name)?;
                        self.note(format!("plats '{name}': startas om (skrivbordet stängs)"));
                        self.stop_seat(i);
                        self.seats[i].restarts = 0;
                        self.start_seat(i);
                    }
                    WebCommand::SetLocal(name, on) => {
                        let i = self.seat_index(&name)?;
                        self.seats[i].local_on = on;
                        if on {
                            self.note(format!("plats '{name}': lokal visning på"));
                            self.start_local_logged(i);
                        } else {
                            self.note(format!(
                                "plats '{name}': lokal visning av (skrivbordet fortsätter)"
                            ));
                            self.stop_local(i);
                        }
                    }
                    WebCommand::KickMoonlight(name) => {
                        let i = self.seat_index(&name)?;
                        let n = self.kick_moonlight(i)?;
                        self.note(format!(
                            "plats '{name}': kopplade från {n} Moonlight-klient(er)"
                        ));
                    }
                    WebCommand::OpenDesktop {
                        session,
                        user,
                        app,
                        reply,
                    } => {
                        let res = self.open_desktop(&session, &user, app);
                        let _ = reply.send(match &res {
                            Ok(v) => v.clone(),
                            Err(e) => json!({ "error": format!("{e:#}") }),
                        });
                        res?;
                    }
                    WebCommand::DeleteHome(user) => self.delete_home(&user)?,
                    WebCommand::CloseDesktop(name) => {
                        self.moonlight_seats.retain(|m| m.name != name);
                        self.reconcile_seats(true);
                    }
                    WebCommand::RestartWolf => {
                        self.note("startar om Wolf och alla skrivbord");
                        self.restart_wolf();
                    }
                    WebCommand::DeleteApp(id) => {
                        self.wolf.delete_app(&id)?;
                        self.note(format!("Moonlight: tog bort appen {id}"));
                    }
                    WebCommand::AddApp(kind) => self.add_woof_app(&kind)?,
                    WebCommand::Pair { secret, pin } => {
                        self.wolf.pair(&secret, &pin)?;
                        self.note("Moonlight-klient parad");
                    }
                    WebCommand::Unpair(id) => {
                        self.wolf.unpair(&id)?;
                        self.note("Moonlight-klient borttagen");
                    }
                    WebCommand::CheckUpdates => self.spawn_update(false, false),
                    WebCommand::UpdateNow => self.spawn_update(true, false),
                    WebCommand::Reboot => {
                        self.note("startar om datorn");
                        let _ = Command::new("systemctl").arg("reboot").status();
                    }
                    WebCommand::Testpaket => self.start_testpaket()?,
                    WebCommand::Ssh { enabled, keys } => self.apply_ssh(enabled, &keys)?,
                }
                Ok(())
            })();
            if let Err(e) = res {
                self.note(format!("{e:#}"));
            }
        }
    }

    fn seat_index(&self, name: &str) -> Result<usize> {
        self.seats
            .iter()
            .position(|s| s.cfg.name == name)
            .context("okänd plats")
    }

    /// Tar till sig en ändrad konfiguration, om det finns någon.
    fn sync_config(&mut self) {
        let version = self.shared.lock().unwrap().cfg_version;
        if version != self.applied_version {
            self.apply_new_config(version);
        }
    }

    fn apply_new_config(&mut self, version: u64) {
        let new = self.shared.lock().unwrap().cfg.clone();
        let old = std::mem::replace(&mut self.cfg, new);
        self.applied_version = version;

        if old.desktop.hdmi_pro_audio != self.cfg.desktop.hdmi_pro_audio {
            if let Err(e) = audio::set_hdmi_pro_audio(self.cfg.desktop.hdmi_pro_audio) {
                self.note(format!("ljudprofil: {e:#}"));
            }
        }
        if old.desktop.timezone != self.cfg.desktop.timezone {
            self.apply_timezone();
        }
        if old.locale_env() != self.cfg.locale_env() {
            if let Err(e) = self.apply_settings_to_moonlight_apps() {
                self.note(format!("kunde inte uppdatera Moonlight-apparna: {e:#}"));
            }
            self.note(
                "språk/tangentbord sparat. Gäller nya skrivbord; starta om platserna (eller Wolf) för att ändra de som körs.",
            );
        }
        if (old.storage.dedup, old.storage.dedup_hash_mb)
            != (self.cfg.storage.dedup, self.cfg.storage.dedup_hash_mb)
        {
            self.apply_dedup();
            let s = self.dedup_status.clone();
            self.note(format!("dedup: {s}"));
        }

        if let Err(e) = self.prepare_wolf() {
            self.note(format!("{e:#}"));
        }
        self.reconcile_seats(false);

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

    /// Allt som gör att lobbyn (skrivbordet) måste startas om om det ändras.
    fn lobby_key(&self, sc: &SeatConfig) -> String {
        let mut key = json!({
            "w": sc.width, "h": sc.height, "r": sc.refresh, "app": sc.app, "pin": sc.pin,
            "caps": "cuda", "ljud": 2, "pod": 1, "defapp": self.cfg.wolf.app, "env": self.cfg.locale_env(), "net": network_mode(),
        });
        if sc.user() != sc.name {
            key["user"] = json!(sc.user());
        }
        if sc.vrr {
            key["vrr"] = json!(true);
        }
        key.to_string()
    }

    /// Startar, stoppar och flyttar platser så att de stämmer med konfigurationen.
    ///
    /// `keep_size`: skrivbord som körs behåller sin storlek även om skärmen är en annan
    /// (bilden skalas). Används när skärmar kopplas in och ur: att byta storlek startar om
    /// skrivbordet och stänger det som är öppet.
    fn reconcile_seats(&mut self, keep_size: bool) {
        self.outputs = self.sway.outputs().unwrap_or_default();
        if audio::available() {
            self.sinks = audio::sinks().unwrap_or_default();
        }
        let names: Vec<String> = self.outputs.iter().map(|o| o.name.clone()).collect();

        // Skärmar: platser med angiven skärm först, sedan "*" i tur och ordning.
        // Platser utan skärm körs ändå (bara via Moonlight).
        let mut used = HashSet::new();
        let mut wanted: Vec<(SeatConfig, Option<String>)> = Vec::new();
        let mut ordered: Vec<&SeatConfig> =
            self.cfg.seats.iter().filter(|s| s.output != "*").collect();
        ordered.extend(self.cfg.seats.iter().filter(|s| s.output == "*"));
        for sc in ordered {
            let out = if sc.output == "*" {
                names.iter().find(|o| !used.contains(*o)).cloned()
            } else {
                names
                    .iter()
                    .find(|o| **o == sc.output && !used.contains(*o))
                    .cloned()
            };
            if let Some(o) = &out {
                used.insert(o.clone());
            }
            // 0 = automatiskt. Saknas skärmen just nu behåller ett skrivbord som redan körs
            // sin storlek, så att det inte startas om i onödan.
            let mut c = sc.clone();
            c.app = self.cfg.user_app(sc.user());
            let current = self.seats.iter().find(|s| s.cfg.name == sc.name);
            match current {
                Some(cur) if out.is_none() || (keep_size && cur.lobby_id.is_some()) => {
                    if c.width == 0 {
                        (c.width, c.height) = (cur.cfg.width, cur.cfg.height);
                    }
                    if c.refresh == 0 {
                        c.refresh = cur.cfg.refresh;
                    }
                }
                _ => {
                    (c.width, c.height, c.refresh) = sway::resolve_mode(
                        c.width,
                        c.height,
                        c.refresh,
                        self.output_modes(out.as_deref()),
                    );
                }
            }
            wanted.push((c, out));
        }
        // En användare som fått en fysisk plats, eller som tagits bort, behöver inget eget
        // skrivbord för Moonlight.
        let cfg = &self.cfg;
        self.moonlight_seats.retain(|m| {
            !cfg.seats.iter().any(|s| s.user() == m.user) && cfg.user(&m.user).is_some()
        });
        wanted.extend(self.moonlight_seats.iter().map(|m| (m.clone(), None)));

        // Byter användare plats måste alla berörda skrivbord stängas innan något startar: två
        // skrivbord får aldrig använda samma hemmapp samtidigt.
        for i in 0..self.seats.len() {
            let new = wanted
                .iter()
                .find(|(c, _)| c.name == self.seats[i].cfg.name);
            if new.is_none_or(|(c, _)| c.user() != self.seats[i].cfg.user()) {
                self.stop_seat(i);
            }
        }

        // Ta bort platser som försvunnit; starta om lobbyn för de som ändrats.
        let mut i = 0;
        while i < self.seats.len() {
            let name = self.seats[i].cfg.name.clone();
            match wanted.iter().find(|(c, _)| c.name == name).cloned() {
                None => {
                    self.stop_seat(i);
                    let s = self.seats.remove(i);
                    for d in self.devices.values() {
                        if d.seat == s.cfg.name {
                            d.stop.store(true, Ordering::SeqCst);
                        }
                    }
                    self.forget_lobby(&s.cfg.name);
                    airplay::stop(&s.cfg.name);
                    self.airplay.remove(&s.cfg.name);
                    seatnet::remove(&s.cfg.name);
                    self.note(format!("plats '{name}' borttagen"));
                    continue;
                }
                Some((c, out)) => {
                    let key = self.lobby_key(&c);
                    let lobby_changed = key != self.seats[i].lobby_key;
                    let local_changed =
                        out != self.seats[i].output || c.audio_sink != self.seats[i].cfg.audio_sink;
                    if c.local != self.seats[i].cfg.local {
                        self.seats[i].local_on = c.local;
                    }
                    let local_toggled =
                        self.seats[i].local_on != self.seats[i].session.lock().unwrap().is_some();
                    self.seats[i].cfg = c;
                    if lobby_changed {
                        self.note(format!(
                            "plats '{name}': inställningar ändrade, skrivbordet startas om"
                        ));
                        self.stop_seat(i);
                        self.seats[i].output = out.clone();
                        self.seats[i].output_desc = self.output_desc(out.as_deref());
                        self.seats[i].restarts = 0;
                        self.start_seat(i);
                    } else if local_changed || local_toggled {
                        self.stop_local(i);
                        self.seats[i].output = out.clone();
                        self.seats[i].output_desc = self.output_desc(out.as_deref());
                        if self.seats[i].local_on {
                            self.start_local_logged(i);
                        }
                    }
                }
            }
            i += 1;
        }

        // Nya platser.
        for (sc, out) in wanted {
            if self.seats.iter().any(|s| s.cfg.name == sc.name) {
                continue;
            }
            let session = Arc::new(Mutex::new(None));
            let (tx, rx) = channel();
            spawn_sender(self.wolf.clone(), session.clone(), rx);
            self.seats.push(SeatRt {
                workspace: format!("woof-{}", sc.name),
                video_socket: format!("{}/{}.sock", self.cfg.wolf.socket_dir, sc.name),
                output_desc: self.output_desc(out.as_deref()),
                output: out,
                lobby_id: None,
                lobby_key: String::new(),
                size: None,
                session,
                tx,
                desktop: pad::Desktop::default(),
                restarts: 0,
                pulling: false,
                last_viewer_launch: Instant::now(),
                last_ctrl_alt_del: None,
                status: "startar".into(),
                local_on: sc.local,
                screen_on: true,
                sink: None,
                last_input_ms: input::now_ms(),
                moonlight: 0,
                cfg: sc,
            });
            let idx = self.seats.len() - 1;
            self.start_seat(idx);
        }

        // Skärmar utan plats släcks.
        let in_use: HashSet<String> = self
            .seats
            .iter()
            .filter(|s| s.local_on)
            .filter_map(|s| s.output.clone())
            .collect();
        for n in &names {
            let _ = self.sway.set_output_power(n, in_use.contains(n));
        }
        for s in &mut self.seats {
            s.screen_on = s.local_on && s.output.is_some();
        }
    }

    fn output_desc(&self, out: Option<&str>) -> String {
        out.and_then(|o| {
            self.outputs
                .iter()
                .find(|x| x.name == o)
                .map(|x| x.desc.clone())
        })
        .unwrap_or_default()
    }

    /// Lägena som en skärm stödjer (tomt om den inte är ansluten).
    fn output_modes(&self, out: Option<&str>) -> &[sway::Mode] {
        out.and_then(|o| self.outputs.iter().find(|x| x.name == o))
            .map(|x| x.modes.as_slice())
            .unwrap_or_default()
    }

    /// Startar platsens skrivbord (lobby) och, om den ska visas lokalt, den lokala visningen.
    fn start_seat(&mut self, idx: usize) {
        match self.ensure_lobby(idx) {
            Ok(LobbyStart::Ready) => self.seats[idx].pulling = false,
            Ok(LobbyStart::Pulling(image)) => {
                if !self.seats[idx].pulling {
                    let name = self.seats[idx].cfg.name.clone();
                    self.note(format!(
                        "plats '{name}': hämtar skrivbordet {image} (första gången kan ta en stund)"
                    ));
                }
                self.seats[idx].pulling = true;
                self.seats[idx].status = format!("hämtar skrivbordet ({image})…");
                return;
            }
            Err(e) => {
                self.seats[idx].pulling = false;
                let name = self.seats[idx].cfg.name.clone();
                self.seats[idx].status = format!("fel: {e:#}");
                self.note(format!("plats '{name}': {e:#}"));
                return;
            }
        }
        if self.seats[idx].local_on {
            self.start_local_logged(idx);
        } else {
            self.seats[idx].status = "kör (bara Moonlight)".into();
        }
    }

    fn lobby_state() -> HashMap<String, (String, String)> {
        std::fs::read_to_string(lobby_state_file())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn remember_lobby(&self, seat: &str, id: &str, key: &str) {
        let mut st = Self::lobby_state();
        st.insert(seat.into(), (id.into(), key.into()));
        let _ = std::fs::write(
            lobby_state_file(),
            serde_json::to_string_pretty(&st).unwrap_or_default(),
        );
    }

    fn forget_lobby(&self, seat: &str) {
        let mut st = Self::lobby_state();
        st.remove(seat);
        let _ = std::fs::write(
            lobby_state_file(),
            serde_json::to_string_pretty(&st).unwrap_or_default(),
        );
    }

    /// Återanvänder platsens lobby om den redan körs med samma inställningar
    /// (t.ex. efter omstart av woof-seatd), annars skapas en ny.
    fn ensure_lobby(&mut self, idx: usize) -> Result<LobbyStart> {
        let name = self.seats[idx].cfg.name.clone();
        let key = self.lobby_key(&self.seats[idx].cfg.clone());
        let running: Vec<String> = self
            .wolf
            .lobbies()?
            .iter()
            .filter_map(|l| l["id"].as_str().map(str::to_string))
            .collect();
        if let Some((id, old_key)) = Self::lobby_state().get(&name).cloned() {
            if running.contains(&id) {
                if old_key == key {
                    log::info!("plats '{name}': återanvänder skrivbordet {id}");
                    self.seats[idx].lobby_id = Some(id);
                    self.seats[idx].lobby_key = key;
                    self.seats[idx].size = None;
                    return Ok(LobbyStart::Ready);
                }
                self.stop_lobby_id(&name, &id, &old_key);
            }
        }

        let sc = self.seats[idx].cfg.clone();
        let app_title = sc.app.clone().unwrap_or_else(|| self.cfg.wolf.app.clone());
        let app = match self.woof_app(&app_title)? {
            Some(app) => app,
            None => self
                .wolf
                .find_app(&app_title)?
                .with_context(|| format!("hittar ingen Wolf-app '{app_title}'"))?,
        };
        let mut runner = app["runner"].clone();
        if runner["type"]
            .as_str()
            .is_some_and(|t| t.eq_ignore_ascii_case("docker"))
        {
            runner["name"] = json!(format!("WoofSeat-{name}"));
            let mut mounts = runner["mounts"].as_array().cloned().unwrap_or_default();
            mounts.push(json!(airplay::seat_mount(&run_dir(), &name)?));
            runner["mounts"] = Value::Array(mounts);
        }
        if let Some(image) = runner["image"].as_str() {
            if !self.image_ready(image)? {
                return Ok(LobbyStart::Pulling(image.to_string()));
            }
        }
        let mut network = network_mode();
        if network != "podman" {
            network = match seatnet::start(&name, &network, &wolf::seat_mac(&name)) {
                Ok(n) => n,
                Err(e) => {
                    self.note(format!(
                        "plats '{name}': {e:#}. Använder datorns adress tills skrivbordet startas om"
                    ));
                    "podman".into()
                }
            };
        }
        self.customize_runner(&mut runner, &network)?;

        let render = read_env(&wolf_env(), "WOLF_RENDER_NODE")
            .unwrap_or_else(|| "/dev/dri/renderD128".into());
        let mut req = json!({
            "profile_id": wolf::MOONLIGHT_PROFILE,
            "name": format!("Woof: {name}"),
            "icon_png_path": app["icon_png_path"],
            "multi_user": true,
            "stop_when_everyone_leaves": false,
            "video_settings": {
                "width": sc.width, "height": sc.height, "refresh_rate": sc.refresh,
                "wayland_render_node": render, "runner_render_node": render,
                "video_producer_buffer_caps": wolf::BUFFER_CAPS,
            },
            "audio_settings": { "channel_count": 2 },
            "runner_state_folder": wolf::seat_folder(sc.user()),
            "runner": runner,
        });
        if let Some(pin) = wolf::pin_digits(&sc.pin) {
            req["pin"] = json!(pin);
        }
        if sc.vrr {
            // Egen ändring i woof-wolf (vrr-wolf.patch).
            req["video_settings"]["variable_refresh_rate"] = json!(true);
        }
        log::info!(
            "plats '{name}': startar skrivbordet '{app_title}' {}x{}@{}",
            sc.width,
            sc.height,
            sc.refresh
        );
        let id = self.wolf.create_lobby(&req)?;
        self.remember_lobby(&name, &id, &key);
        if self.has_steam(&sc) && (sc.big_picture || app_title == STEAM_APP) {
            open_big_picture(&name, &id);
        }
        self.seats[idx].lobby_id = Some(id);
        self.seats[idx].lobby_key = key;
        self.seats[idx].size = Some((sc.width, sc.height, sc.refresh));
        Ok(LobbyStart::Ready)
    }

    /// Finns avbildningen lokalt? Om inte startas hämtningen i bakgrunden och false
    /// returneras tills den är klar. Ett misslyckat försök ger fel (och nytt försök nästa gång).
    fn image_ready(&mut self, image: &str) -> Result<bool> {
        // Lås upp innan grenarna nedan (de låser igen).
        let state = self.pulls.lock().unwrap().get(image).cloned();
        if let Some(state) = state {
            return match state {
                None => Ok(false),
                Some(res) => {
                    self.pulls.lock().unwrap().remove(image);
                    res.map(|_| true)
                        .map_err(|e| anyhow::anyhow!("kunde inte hämta {image}: {e}"))
                }
            };
        }
        match Command::new("podman")
            .args(["image", "exists", image])
            .status()
        {
            Ok(st) if st.success() => return Ok(true),
            Ok(_) => {}
            Err(e) => {
                // Utan podman (t.ex. i tester) får Wolf hämta själv.
                log::debug!("kan inte kontrollera {image}: {e}");
                return Ok(true);
            }
        }
        self.pulls.lock().unwrap().insert(image.to_string(), None);
        let pulls = self.pulls.clone();
        let image = image.to_string();
        std::thread::spawn(move || {
            log::info!("hämtar {image}");
            let res = match Command::new("podman")
                .args(["pull", "--quiet", &image])
                .output()
            {
                Ok(o) if o.status.success() => Ok(()),
                Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                Err(e) => Err(e.to_string()),
            };
            match &res {
                Ok(()) => log::info!("hämtade {image}"),
                Err(e) => log::error!("kunde inte hämta {image}: {e}"),
            }
            pulls.lock().unwrap().insert(image, Some(res));
        });
        Ok(false)
    }

    fn stop_lobby(&mut self, idx: usize) {
        let key = std::mem::take(&mut self.seats[idx].lobby_key);
        if let Some(id) = self.seats[idx].lobby_id.take() {
            self.stop_lobby_id(&self.seats[idx].cfg.name, &id, &key);
        }
    }

    /// Stoppar en lobby med den PIN den skapades med (kan ha ändrats sedan dess) och väntar
    /// tills containern är borta: nästa har samma nätverksadress och kan annars inte starta.
    fn stop_lobby_id(&self, seat: &str, id: &str, key: &str) {
        let pin = serde_json::from_str::<Value>(key)
            .ok()
            .and_then(|k| wolf::pin_digits(k["pin"].as_str()?));
        if let Err(e) = self.wolf.stop_lobby(id, pin.as_deref()) {
            log::warn!("plats '{seat}': kunde inte stoppa skrivbordet {id}: {e:#}");
            return;
        }
        let filter = format!("name=WoofSeat-{seat}_{id}");
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            match Command::new("podman")
                .args(["ps", "-q", "--filter", &filter])
                .output()
            {
                Ok(o) if !o.stdout.is_empty() => std::thread::sleep(Duration::from_millis(300)),
                _ => break,
            }
        }
        // Wolf städar platsens udev-mapp strax efter att containern försvunnit.
        std::thread::sleep(Duration::from_secs(1));
    }

    /// Stoppar platsens skrivbord och lokala visning. Skrivbordet först, med tid att stängas:
    /// försvinner visningen medan Wolf fortfarande ritar rivs grafikkortets kontext (CUDA)
    /// och hela Wolf kraschar, med alla platser.
    fn stop_seat(&mut self, idx: usize) {
        if self.seats[idx].lobby_id.is_some() {
            self.stop_lobby(idx);
            std::thread::sleep(Duration::from_secs(1));
        }
        self.stop_local(idx);
        std::thread::sleep(Duration::from_millis(500));
    }

    fn start_local_logged(&mut self, idx: usize) {
        if let Err(e) = self.start_local(idx) {
            let name = self.seats[idx].cfg.name.clone();
            self.seats[idx].status = format!("fel: {e:#}");
            self.note(format!("plats '{name}': {e:#}"));
        }
    }

    /// Den lokala visningen: en Wolf-session som ansluts till platsens lobby och visas
    /// i helskärm på platsens skärm.
    fn start_local(&mut self, idx: usize) -> Result<()> {
        self.stop_local_inner(idx, false);
        let name = self.seats[idx].cfg.name.clone();
        let Some(output) = self.seats[idx].output.clone() else {
            self.seats[idx].status = "kör (ingen skärm, bara Moonlight)".into();
            return Ok(());
        };
        let lobby = self.seats[idx]
            .lobby_id
            .clone()
            .context("platsens skrivbord körs inte")?;
        let client_id = self
            .wolf
            .clients()?
            .into_iter()
            .find(|(_, folder)| *folder == wolf::seat_folder(&name))
            .map(|(id, _)| id)
            .context("platsen saknar klient i Wolf (starta om woof-seatd)")?;

        // Skärmen i samma läge som skrivbordet. Saknar den upplösningen skalas bilden.
        // Tänds före ljudvalet: HDMI/DP-ljudet finns bara när skärmen är tänd.
        let c = &self.seats[idx].cfg;
        let modes = self.output_modes(Some(&output));
        if let Some(m) = sway::closest_mode(c.width, c.height, c.refresh, modes) {
            if let Err(e) = self.sway.set_output_mode(&output, m) {
                log::warn!("plats '{name}': kunde inte ställa in skärmens läge: {e:#}");
            }
        }
        if let Err(e) = self.sway.set_adaptive_sync(&output, c.vrr) {
            log::warn!("plats '{name}': kunde inte ändra skärmens VRR: {e:#}");
        }
        let _ = self.sway.set_output_power(&output, true);

        // Ljud: platsens utgång, annars skärmens HDMI/DP-ljud, annars standardutgången
        // om det bara finns en plats. Utgången dyker upp en stund efter att skärmen tänts.
        let deadline = Instant::now() + Duration::from_secs(4);
        let sink = loop {
            if !audio::available() {
                break None;
            }
            self.sinks = audio::sinks().unwrap_or_default();
            let fallback = if self.cfg.seats.len() == 1 {
                audio::default_sink()
            } else {
                None
            };
            let s = &self.seats[idx];
            let sink = audio::pick_sink(
                &self.sinks,
                &s.cfg.audio_sink,
                &s.output_desc,
                fallback.as_deref(),
            );
            if sink.is_some() || Instant::now() >= deadline {
                break sink;
            }
            std::thread::sleep(Duration::from_millis(400));
        };
        let s = &self.seats[idx];
        let _ = std::fs::remove_file(&s.video_socket);

        let id = wolf::start_viewer_session(
            &self.wolf,
            &wolf::LocalSessionSpec {
                seat: &name,
                client_id: &client_id,
                width: s.cfg.width,
                height: s.cfg.height,
                refresh: s.cfg.refresh,
                video_socket: &s.video_socket,
                video_port: self.cfg.wolf.video_port,
                audio_port: self.cfg.wolf.audio_port,
                secret: wolf::random_secret(),
            },
        )?;
        *s.session.lock().unwrap() = Some(id.clone());

        // Vänta på att bildpipelinen körs (socketen skapas) innan sessionen ansluts till
        // lobbyn, annars hinner Wolf inte byta bildkälla.
        let deadline = Instant::now() + Duration::from_secs(60);
        while !Path::new(&s.video_socket).exists() {
            anyhow::ensure!(
                Instant::now() < deadline,
                "Wolf skapade aldrig {} (se journalctl -u wolf)",
                s.video_socket
            );
            std::thread::sleep(Duration::from_millis(250));
        }
        std::thread::sleep(Duration::from_millis(500));
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&s.video_socket, std::fs::Permissions::from_mode(0o666)).ok();
        let pin = wolf::pin_digits(&s.cfg.pin);
        self.wolf
            .join_lobby(&lobby, &id, pin.as_deref())
            .context("kunde inte ansluta till skrivbordet")?;

        self.sway
            .launch_viewer(&s.workspace, &output, &s.video_socket)?;
        let s = &mut self.seats[idx];
        s.last_viewer_launch = Instant::now();
        s.screen_on = true;
        // Den valda utgången gäller även om den saknas just nu (se `supervise_sound`).
        s.sink = sink
            .clone()
            .or_else(|| Some(s.cfg.audio_sink.clone()).filter(|c| !c.is_empty()));
        s.last_input_ms = input::now_ms();
        s.status = format!("kör på {output}");
        log::info!(
            "plats '{name}': lokal visning på {output} (ljud: {})",
            sink.as_deref().unwrap_or("inget")
        );
        if sink.is_none() {
            self.note(format!(
                "plats '{name}': ingen ljudutgång vald, platsen blir tyst lokalt"
            ));
        }
        self.supervise_sound();
        Ok(())
    }

    fn stop_local(&mut self, idx: usize) {
        self.stop_local_inner(idx, true);
    }

    /// `blank`: släck skärmen (inte när visningen ska startas igen direkt).
    fn stop_local_inner(&mut self, idx: usize, blank: bool) {
        let s = &self.seats[idx];
        if let Some(id) = s.session.lock().unwrap().take() {
            if let Some(lobby) = &s.lobby_id {
                let _ = self.wolf.leave_lobby(lobby, &id);
            }
            let _ = self.wolf.stop_session(&id);
        }
        let _ = self.sway.close_workspace(&s.workspace);
        if blank {
            if let Some(o) = &s.output {
                let _ = self.sway.set_output_power(o, false);
            }
        }
        let s = &mut self.seats[idx];
        s.screen_on = false;
        if s.lobby_id.is_some() {
            s.status = "kör (lokal visning av, nås via Moonlight)".into();
        }
    }

    /// Kopplar från Moonlight-klienter som är anslutna till platsens skrivbord.
    fn kick_moonlight(&mut self, idx: usize) -> Result<usize> {
        let Some(lobby) = self.seats[idx].lobby_id.clone() else {
            return Ok(0);
        };
        let local = self.seats[idx].session.lock().unwrap().clone();
        let mut n = 0;
        for l in self.wolf.lobbies()? {
            if l["id"] != lobby.as_str() {
                continue;
            }
            for sid in l["connected_sessions"]
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                let sid = sid.as_str().unwrap_or("").to_string();
                if Some(&sid) != local.as_ref() && !sid.is_empty() {
                    let _ = self.wolf.leave_lobby(&lobby, &sid);
                    let _ = self.wolf.stop_session(&sid);
                    n += 1;
                }
            }
        }
        Ok(n)
    }

    fn supervise_seats(&mut self, check: bool) {
        if !check {
            return;
        }
        // Svarar Wolf inte är det Wolf som startar om: vänta, i stället för att förbruka
        // platsernas startförsök.
        let Ok(lobbies) = self.wolf.lobbies() else {
            return;
        };
        let sessions = self.wolf.sessions().unwrap_or_default();
        let running: HashSet<String> = sessions
            .iter()
            .filter_map(|s| s["client_id"].as_str().map(str::to_string))
            .collect();
        // Ett skrivbord som bara finns i Moonlight startas inte om av sig själv: användaren har
        // loggat ut (eller det kraschade), och klienten är tillbaka på inloggningen.
        let ended: Vec<(String, String)> = self
            .seats
            .iter()
            .filter(|s| s.cfg.name.starts_with(MOONLIGHT_SEAT) && !s.pulling)
            .filter(|s| {
                !lobbies
                    .iter()
                    .any(|l| l["id"].as_str() == s.lobby_id.as_deref())
            })
            .map(|s| (s.cfg.name.clone(), s.cfg.user().to_string()))
            .collect();
        if !ended.is_empty() {
            for (name, user) in &ended {
                let user = self.cfg.user_name(user);
                self.note(format!("skrivbordet för {user} avslutades"));
                self.moonlight_seats.retain(|m| m.name != *name);
                // Redan borta i Wolf: inget att stoppa.
                if let Ok(i) = self.seat_index(name) {
                    self.seats[i].lobby_id = None;
                }
            }
            self.reconcile_seats(true);
            return;
        }
        for i in 0..self.seats.len() {
            let name = self.seats[i].cfg.name.clone();
            // Skrivbordet (lobbyn)
            let lobby = self.seats[i]
                .lobby_id
                .as_ref()
                .and_then(|id| lobbies.iter().find(|l| l["id"] == id.as_str()).cloned());
            let Some(lobby) = lobby else {
                if self.seats[i].pulling {
                    // Väntar på hämtningen: inte ett fel.
                    self.start_seat(i);
                    continue;
                }
                if self.seats[i].restarts >= 5 {
                    self.seats[i].status =
                        "stoppad efter upprepade fel (starta om i webbgränssnittet)".into();
                    continue;
                }
                self.seats[i].restarts += 1;
                if self.seats[i].lobby_id.is_some() {
                    self.note(format!(
                        "plats '{name}': skrivbordet körs inte längre, startar om"
                    ));
                }
                self.stop_local(i);
                self.seats[i].lobby_id = None;
                self.seats[i].lobby_key.clear();
                self.start_seat(i);
                continue;
            };
            let local = self.seats[i].session.lock().unwrap().clone();
            let remote: Vec<&str> = lobby["connected_sessions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str())
                .filter(|s| Some(*s) != local.as_deref())
                .collect();
            self.seats[i].moonlight = remote.len();
            // Den som anslöt sist bestämmer.
            let last = remote
                .iter()
                .rev()
                .find_map(|id| sessions.iter().find(|s| s["client_id"] == **id));
            self.fit_to_client(i, last);

            // Lokal visning
            if !self.seats[i].local_on || self.seats[i].output.is_none() {
                continue;
            }
            match local {
                Some(id) if !running.contains(&id) => {
                    self.note(format!(
                        "plats '{name}': lokala visningen stängdes, startar den igen"
                    ));
                    self.start_local_logged(i);
                }
                None if self.seats[i].restarts < 5 => {
                    self.seats[i].restarts += 1;
                    self.start_local_logged(i);
                }
                Some(_) => {
                    let s = &self.seats[i];
                    if s.screen_on
                        && s.last_viewer_launch.elapsed() > Duration::from_secs(10)
                        && Path::new(&s.video_socket).exists()
                        && !self.sway.workspace_has_window(&s.workspace).unwrap_or(true)
                    {
                        log::info!("plats '{name}': startar visaren igen");
                        let output = s.output.clone().unwrap_or_default();
                        if let Err(e) =
                            self.sway
                                .launch_viewer(&s.workspace, &output, &s.video_socket)
                        {
                            log::error!("plats '{name}': {e:#}");
                        }
                        self.seats[i].last_viewer_launch = Instant::now();
                    }
                }
                None => {}
            }
        }
    }

    // --- Ström ----------------------------------------------------------------

    fn seat_activity(&self, seat: &str) -> u64 {
        self.devices
            .values()
            .filter(|d| d.seat == seat)
            .map(|d| d.activity.load(Ordering::Relaxed))
            .max()
            .unwrap_or(0)
    }

    /// Tänder skärmen direkt vid inmatning, släcker den efter inställd tid.
    fn power_tick_fast(&mut self) {
        let now = input::now_ms();
        let off_ms = self.cfg.power.screen_off_minutes as u64 * 60_000;
        for i in 0..self.seats.len() {
            let act = self.seat_activity(&self.seats[i].cfg.name.clone());
            let s = &mut self.seats[i];
            if act > s.last_input_ms {
                s.last_input_ms = act;
                self.last_any_activity_ms = self.last_any_activity_ms.max(act);
            }
            let Some(output) = s.output.clone() else {
                continue;
            };
            if !s.local_on || s.session.lock().unwrap().is_none() {
                continue;
            }
            if !s.screen_on && now.saturating_sub(s.last_input_ms) < 2_000 {
                s.screen_on = true;
                let _ = self.sway.set_output_power(&output, true);
            } else if s.screen_on && off_ms > 0 && now.saturating_sub(s.last_input_ms) > off_ms {
                s.screen_on = false;
                log::info!("plats '{}': släcker skärmen (ingen aktivitet)", s.cfg.name);
                let _ = self.sway.set_output_power(&output, false);
            }
        }
    }

    /// Läser av minnet och säger till en gång när något av det börjar ta slut.
    fn check_memory(&mut self) {
        let now = memory::read(&self.memory);
        let before = std::mem::replace(&mut self.memory, now);
        for m in self.memory.clone().iter().filter(|m| m.full) {
            if !before.iter().any(|b| b.name == m.name && b.full) {
                self.note(format!(
                    "{} börjar ta slut: {} av {} MB används",
                    m.name, m.used_mb, m.total_mb
                ));
            }
        }
    }

    /// Viloläge när ingen använt datorn på inställd tid.
    fn power_tick_slow(&mut self) {
        let mins = self.cfg.power.suspend_minutes as u64;
        let now = input::now_ms();
        if self.seats.iter().any(|s| s.moonlight > 0) || self.updates.lock().unwrap().running {
            self.last_any_activity_ms = now;
            return;
        }
        if mins == 0 || now.saturating_sub(self.last_any_activity_ms) < mins * 60_000 {
            return;
        }
        self.note("ingen aktivitet, går i viloläge");
        self.last_any_activity_ms = now;
        let _ = Command::new("systemctl").arg("suspend").status();
        // Efter uppvaknandet: räkna från nu.
        self.last_any_activity_ms = input::now_ms();
        for s in &mut self.seats {
            s.last_input_ms = self.last_any_activity_ms;
        }
    }

    /// Ingen har använt datorn (lokalt eller via Moonlight) på `mins` minuter.
    fn idle_for(&self, mins: u64) -> bool {
        self.seats.iter().all(|s| s.moonlight == 0)
            && input::now_ms().saturating_sub(self.last_any_activity_ms) > mins * 60_000
    }

    // --- Uppdateringar ------------------------------------------------------------

    fn updates_tick(&mut self) {
        let u = &self.cfg.updates;
        let (now, day) = system::local_time();
        let start = config::parse_hhmm(&u.window_start).unwrap_or(120);
        let end = config::parse_hhmm(&u.window_end).unwrap_or(180);
        let in_window = system::in_window(now, start, end);

        let (running, reboot_wanted, done_today) = {
            let s = self.updates.lock().unwrap();
            (s.running, s.reboot_wanted, s.last_auto_day == day)
        };
        if running {
            return;
        }
        if reboot_wanted && in_window && self.cfg.updates.reboot && self.idle_for(30) {
            self.note("ny systemversion hämtad och ingen använder datorn: startar om");
            self.updates.lock().unwrap().reboot_wanted = false;
            let _ = Command::new("systemctl").arg("reboot").status();
            return;
        }
        if !self.cfg.updates.automatic || !in_window || done_today {
            return;
        }
        if !self.idle_for(30) {
            log::info!("uppdatering väntar: datorn används");
            return;
        }
        self.updates.lock().unwrap().last_auto_day = day;
        self.spawn_update(true, true);
    }

    fn container_images(&self) -> Vec<String> {
        let mut imgs: Vec<String> = self
            .wolf
            .moonlight_apps()
            .unwrap_or_default()
            .iter()
            .filter_map(|a| a["runner"]["image"].as_str().map(str::to_string))
            .collect();
        // Platsernas skrivbord: Moonlight-valen pekar på platsen och har ingen egen avbildning.
        imgs.extend(self.cfg.seats.iter().filter_map(|s| {
            let app = s.app.as_ref().unwrap_or(&self.cfg.wolf.app);
            let app = self.woof_app(app).ok()??;
            app["runner"]["image"].as_str().map(str::to_string)
        }));
        imgs.retain(|i| i.starts_with(WOOF_IMAGE_PREFIX));
        imgs.sort();
        imgs.dedup();
        imgs
    }

    /// `apply`: hämta och installera (annars bara kontrollera). `auto`: nattlig körning.
    fn spawn_update(&mut self, apply: bool, auto: bool) {
        let state = self.updates.clone();
        {
            let mut s = state.lock().unwrap();
            if s.running {
                return;
            }
            s.running = true;
            s.last_result = if apply {
                "uppdaterar…".into()
            } else {
                "kontrollerar…".into()
            };
        }
        let images = self.container_images();
        let reboot = self.cfg.updates.reboot;
        std::thread::spawn(move || {
            let mut log_lines = Vec::new();
            let result: Result<String> = (|| {
                if !apply {
                    let avail = system::check_system_update()?;
                    return Ok(if avail {
                        "ny systemversion finns".into()
                    } else {
                        "systemet är uppdaterat".into()
                    });
                }
                let staged = system::stage_system_update()?;
                log_lines.extend(system::update_containers(&images));
                Ok(if staged {
                    if auto && reboot {
                        "ny systemversion hämtad, startar om när ingen använder datorn".into()
                    } else {
                        "ny systemversion hämtad, används efter omstart".into()
                    }
                } else {
                    "systemet är uppdaterat".into()
                })
            })();
            let version = system::system_version().ok();
            let mut s = state.lock().unwrap();
            s.running = false;
            s.last_result = match &result {
                Ok(r) => r.clone(),
                Err(e) => format!("fel: {e:#}"),
            };
            if auto && reboot && version.as_ref().is_some_and(|v| v.staged.is_some()) {
                s.reboot_wanted = true;
            }
            s.version = version;
            s.log.extend(log_lines);
            let len = s.log.len();
            if len > 20 {
                s.log.drain(..len - 20);
            }
            log::info!("uppdatering: {}", s.last_result);
        });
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

        for s in &self.seats {
            *s.desktop.lock().unwrap() = s
                .lobby_id
                .as_ref()
                .map(|id| format!("WoofSeat-{}_{id}", s.cfg.name));
        }
        let rules = self.seat_rules();
        for info in input::scan() {
            if self.devices.contains_key(&info.path) {
                continue;
            }
            let Some(idx) = input::assign(&info, &rules) else {
                continue;
            };
            let seat = &self.seats[idx];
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
            };
            let pad_ctx = info.gamepad.then(|| pad::PadCtx {
                desktop: seat.desktop.clone(),
                stop: stop.clone(),
                service_stop: self.stop.clone(),
                activity: activity.clone(),
            });
            let (path, done2, global_stop, stop2) = (
                info.path.clone(),
                done.clone(),
                self.stop.clone(),
                stop.clone(),
            );
            std::thread::spawn(move || {
                if let Some(ctx) = pad_ctx {
                    if let Err(e) = pad::attach(&path, ctx) {
                        log::info!("{} släppt: {e:#}", path.display());
                    }
                    done2.store(true, Ordering::SeqCst);
                    return;
                }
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
                        "plats '{seat}': Ctrl+Alt+Del två gånger, startar om skrivbordet"
                    ));
                    self.stop_seat(i);
                    self.seats[i].restarts = 0;
                    self.start_seat(i);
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

    /// Hämtar och lägger in testpaketet i en egen systemd-enhet, så att det kan starta om
    /// woof-seatd utan att avbrytas.
    fn start_testpaket(&mut self) -> Result<()> {
        let script = run_dir().join("testpaket.sh");
        std::fs::write(&script, TESTPAKET_SCRIPT).context("kunde inte skriva testpaket.sh")?;
        let unit = format!("woof-testpaket-{}", input::now_ms() / 1000);
        let ok = Command::new("systemd-run")
            .args(["--quiet", "--collect", "--unit", &unit, "/bin/bash"])
            .arg(&script)
            .status()
            .context("kunde inte starta systemd-run")?
            .success();
        if !ok {
            anyhow::bail!("testpaketet kunde inte startas");
        }
        self.note("hämtar testpaketet (gäller till nästa omstart)");
        Ok(())
    }

    /// Slår på/av SSH och skriver root:s publika nycklar. sshd tillåter bara nyckel för
    /// root (Fedoras standard), så inget lösenord behövs eller fungerar.
    fn apply_ssh(&mut self, enabled: bool, keys: &str) -> Result<()> {
        let keys: Vec<&str> = keys
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        for k in &keys {
            anyhow::ensure!(
                k.starts_with("ssh-") || k.starts_with("ecdsa-") || k.starts_with("sk-"),
                "ser inte ut som en publik SSH-nyckel: {}",
                k.chars().take(30).collect::<String>()
            );
        }
        anyhow::ensure!(
            !enabled || !keys.is_empty(),
            "lägg in minst en publik nyckel först"
        );
        let dir = ssh_dir();
        std::fs::create_dir_all(&dir).context("kunde inte skapa .ssh")?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        let file = dir.join("authorized_keys");
        let mut text = keys.join("\n");
        if !text.is_empty() {
            text.push('\n');
        }
        std::fs::write(&file, text).context("kunde inte skriva authorized_keys")?;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
        let _ = Command::new("restorecon").arg("-R").arg(&dir).status();
        let ok = Command::new("systemctl")
            .args([
                if enabled { "enable" } else { "disable" },
                "--now",
                "sshd.service",
            ])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        anyhow::ensure!(
            ok,
            "kunde inte {} sshd",
            if enabled { "starta" } else { "stoppa" }
        );
        self.note(if enabled {
            format!(
                "SSH påslaget ({} nyckel/nycklar), logga in som root",
                keys.len()
            )
        } else {
            "SSH avstängt".to_string()
        });
        Ok(())
    }

    fn publish_view(&mut self) {
        if audio::available() {
            if let Ok(s) = audio::sinks() {
                self.sinks = s;
            }
        }
        let now = input::now_ms();
        let mut devices: Vec<Value> = self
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
                devices.push(json!({
                    "path": info.path, "name": info.name, "kind": info.kind(), "seat": null,
                    "device_rule": info.device_rule(), "port_rule": info.port_rule(), "active_ms_ago": null,
                }));
            }
        }
        devices.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));

        let seats: Vec<Value> = self
            .cfg
            .seats
            .iter()
            .chain(&self.moonlight_seats)
            .map(|c| {
                let rt = self.seats.iter().find(|s| s.cfg.name == c.name);
                json!({
                    "config": c,
                    "user": c.user(),
                    "moonlight_only": c.name.starts_with(MOONLIGHT_SEAT),
                    "output": rt.and_then(|s| s.output.clone()),
                    "mode": rt.map(|s| json!({
                        "width": s.cfg.width, "height": s.cfg.height, "refresh": s.cfg.refresh,
                    })),
                    "status": rt.map(|s| s.status.clone()).unwrap_or_else(|| "startar".into()),
                    "local_on": rt.map(|s| s.local_on).unwrap_or(false),
                    "screen_on": rt.map(|s| s.screen_on).unwrap_or(false),
                    "moonlight": rt.map(|s| s.moonlight).unwrap_or(0),
                    "running": rt.is_some_and(|s| s.lobby_id.is_some()),
                })
            })
            .collect();
        let apps: Vec<Value> = self
            .wolf
            .moonlight_apps()
            .unwrap_or_default()
            .iter()
            .map(|a| {
                json!({
                    "id": a["id"], "title": a["title"], "image": a["runner"]["image"],
                    "login": wolf::is_login_app(a),
                })
            })
            .collect();
        let mut catalog: Vec<String> = self
            .wolf
            .profiles()
            .unwrap_or_default()
            .iter()
            .filter(|p| p["id"] != wolf::MOONLIGHT_PROFILE)
            .flat_map(|p| p["apps"].as_array().cloned().unwrap_or_default())
            .filter_map(|a| a["title"].as_str().map(str::to_string))
            // Woofs "Skrivbord" är samma skrivbord med svenska och rättningar.
            .filter(|t| t != "Desktop (xfce)")
            .collect();
        catalog.sort();
        catalog.dedup();
        let clients: Vec<Value> = self
            .wolf
            .clients()
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, f)| !f.starts_with("woof-"))
            .map(|(id, folder)| {
                let c = self.cfg.clients.iter().find(|c| c.id == id);
                json!({
                    "id": id, "folder": folder,
                    "name": c.map(|c| &c.name), "user": c.map(|c| &c.user),
                })
            })
            .collect();
        let pending: Vec<Value> = self
            .wolf
            .pending_pairings()
            .unwrap_or_default()
            .into_iter()
            .map(|(secret, ip)| json!({"secret": secret, "ip": ip}))
            .collect();
        let upd = {
            let u = self.updates.lock().unwrap();
            json!({
                "running": u.running, "result": u.last_result, "version": u.version,
                "reboot_wanted": u.reboot_wanted, "log": u.log,
            })
        };

        let own_airplay: Vec<&str> = self
            .cfg
            .seats
            .iter()
            .filter(|s| s.airplay)
            .map(|s| s.name.as_str())
            .collect();
        let view = json!({
            "seats": seats,
            "outputs": self.outputs.iter().map(|o| json!({
                "name": o.name, "desc": o.desc,
                "modes": o.modes.iter().map(|m| json!({
                    "width": m.width, "height": m.height, "hz": m.hz(),
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "sinks": audio::selectable(&self.sinks, &own_airplay),
            "devices": devices,
            "desktop": self.cfg.desktop,
            "memory": self.memory,
            "real_timestamps": self.cfg.wolf.real_timestamps,
            "power": self.cfg.power,
            "updates_cfg": self.cfg.updates,
            "updates": upd,
            "storage": self.cfg.storage,
            "dedup_status": self.dedup_status,
            "network": network_mode(),
            "wol_mac": read_env(&network_env(), "WOOF_WOL_MAC"),
            "woof_version": WOOF_VERSION,
            "ssh": {
                "enabled": Path::new("/etc/systemd/system/multi-user.target.wants/sshd.service").exists(),
                "keys": std::fs::read_to_string(ssh_dir().join("authorized_keys")).unwrap_or_default(),
            },
            "testpaket": std::fs::read_to_string(run_dir().join("testpaket.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok()),
            "moonlight_apps": apps,
            "catalog": catalog,
            "sources": self.sources,
            "desktops": CHOICES,
            "clients": clients,
            "pending_pairings": pending,
            "messages": self.messages,
        });
        self.shared.lock().unwrap().view = view;
    }
}

/// Öppnar en aktivitetshanterare inne i platsens skrivbord (XFCE eller Sway).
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

/// Wolf slutar rita pekaren 5 s efter senaste rörelsen (hårdkodat i gst-wayland-display).
/// En tom rörelse så här ofta håller den synlig ...
const POINTER_KEEPALIVE: Duration = Duration::from_secs(3);
/// ... så här länge efter senaste riktiga inmatning. Sedan får pekaren döljas, så att
/// skrivbordets egen skärmsläckare kan märka att ingen är där.
const POINTER_VISIBLE: Duration = Duration::from_secs(180);

/// En tråd per plats som skickar inmatning till Wolf, och slår ihop musrörelser
/// som hunnit samlas på hög så att musen inte släpar efter.
fn spawn_sender(wolf: WolfClient, session: Arc<Mutex<Option<String>>>, rx: Receiver<Outgoing>) {
    std::thread::spawn(move || {
        let mut last_input: Option<Instant> = None;
        loop {
            let first = match rx.recv_timeout(POINTER_KEEPALIVE) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => {
                    // Tom rörelse (0,0): håller pekaren synlig utan att flytta den.
                    if last_input.is_some_and(|t| t.elapsed() < POINTER_VISIBLE) {
                        if let Some(id) = session.lock().unwrap().clone() {
                            let p = packets::mouse_move_rel(0, 0);
                            let _ = wolf.send_input(&id, &packets::to_hex(&p));
                        }
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            last_input = Some(Instant::now());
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
