//! woof-seatd: kör en Wolf-session per fysisk skärm och kopplar valda tangentbord
//! och möss till respektive session.
//!
//!   woof-seatd list              visa skärmar, enheter och Wolf-appar (för att fylla i seats.toml)
//!   woof-seatd run [konfig]      kör (standard: /etc/woof/seats.toml)

mod config;
mod input;
mod keymap;
mod packets;
mod sway;
mod wolf;

use anyhow::{Context, Result};
use config::{Config, SeatConfig};
use input::{Outgoing, Rule};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DEFAULT_CONFIG: &str = "/etc/woof/seats.toml";

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("list") => list(args.get(2).map(String::as_str).unwrap_or(DEFAULT_CONFIG)),
        Some("run") => run(args.get(2).map(String::as_str).unwrap_or(DEFAULT_CONFIG)),
        _ => {
            eprintln!("Användning: woof-seatd list | run [konfigurationsfil]");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        log::error!("{e:#}");
        std::process::exit(1);
    }
}

fn load_config(path: &str) -> Result<Config> {
    let mut cfg = if Path::new(path).exists() {
        Config::load(Path::new(path))?
    } else {
        log::warn!("{path} saknas, använder standard: en plats på första skärmen med alla enheter");
        toml::from_str::<Config>("")?
    };
    if cfg.seats.is_empty() {
        cfg.seats.push(SeatConfig {
            name: "plats1".into(),
            output: "*".into(),
            width: 1920,
            height: 1080,
            refresh: 60,
            app: None,
            devices: vec![],
            default: true,
        });
    }
    Ok(cfg)
}

// ---------------------------------------------------------------------------
// list

fn list(config_path: &str) -> Result<()> {
    println!("== Skärmar (namn att använda som output = \"...\") ==");
    match sway::Sway::connect() {
        Ok(s) => {
            for (name, desc) in s.outputs()? {
                println!("  {name:<12} {desc}");
            }
        }
        Err(e) => println!("  (Sway körs inte: {e:#})"),
    }

    println!("\n== Tangentbord och möss ==");
    for d in input::scan() {
        let kind = match (d.keyboard, d.mouse) {
            (true, true) => "tangentbord+mus",
            (true, false) => "tangentbord",
            _ => "mus",
        };
        println!("  {}  [{kind}] {}", d.path.display(), d.name);
        println!(
            "      usb:{:04x}:{:04x}{}",
            d.vendor,
            d.product,
            if d.uniq.is_empty() {
                String::new()
            } else {
                format!(":{}", d.uniq)
            }
        );
        for n in &d.by_id {
            println!("      by-id:{n}");
        }
        for n in &d.by_path {
            println!("      by-path:{n}");
        }
    }

    println!("\n== Wolf-appar ==");
    let cfg = load_config(config_path)?;
    let wolf = wolf::WolfClient::new(&cfg.wolf.socket);
    match wolf.get("/api/v1/profiles") {
        Ok(v) => {
            for p in v["profiles"].as_array().cloned().unwrap_or_default() {
                for a in p["apps"].as_array().cloned().unwrap_or_default() {
                    println!(
                        "  {:<28} (profil: {})",
                        a["title"].as_str().unwrap_or("?"),
                        p["id"].as_str().unwrap_or("?")
                    );
                }
            }
        }
        Err(e) => println!("  (Wolf svarar inte: {e:#})"),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// run

struct Seat {
    cfg: SeatConfig,
    rules: Vec<Rule>,
    output: String,
    workspace: String,
    video_socket: String,
    session: Arc<Mutex<Option<String>>>,
    tx: Sender<Outgoing>,
    restarts: u32,
    last_viewer_launch: Instant,
}

fn run(config_path: &str) -> Result<()> {
    let cfg = load_config(config_path)?;
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst))
            .context("signalhanterare")?;
    }

    let wolf = wolf::WolfClient::new(&cfg.wolf.socket);
    log::info!("väntar på Wolf ({})", cfg.wolf.socket);
    while !wolf.is_up() {
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    log::info!("väntar på Sway");
    let sway = loop {
        match sway::Sway::connect() {
            Ok(s) => break s,
            Err(e) => log::debug!("{e:#}"),
        }
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(2));
    };

    std::fs::create_dir_all(&cfg.wolf.socket_dir).ok();
    let outputs: Vec<String> = sway.outputs()?.into_iter().map(|(n, _)| n).collect();
    log::info!("skärmar: {outputs:?}");

    // Koppla platser till skärmar: först de som anger en skärm, sedan "*" i tur och ordning.
    let mut used: HashSet<String> = HashSet::new();
    let mut seats: Vec<Seat> = Vec::new();
    let mut ordered: Vec<&SeatConfig> = cfg.seats.iter().filter(|s| s.output != "*").collect();
    ordered.extend(cfg.seats.iter().filter(|s| s.output == "*"));
    for sc in ordered {
        let output = if sc.output == "*" {
            match outputs.iter().find(|o| !used.contains(*o)) {
                Some(o) => o.clone(),
                None => {
                    log::warn!("plats '{}': ingen ledig skärm kvar, hoppar över", sc.name);
                    continue;
                }
            }
        } else if outputs.contains(&sc.output) {
            sc.output.clone()
        } else {
            log::warn!(
                "plats '{}': skärmen '{}' är inte ansluten, hoppar över",
                sc.name,
                sc.output
            );
            continue;
        };
        used.insert(output.clone());

        let session = Arc::new(Mutex::new(None));
        let (tx, rx) = channel();
        spawn_sender(wolf.clone(), session.clone(), rx);
        seats.push(Seat {
            rules: sc
                .devices
                .iter()
                .map(|r| Rule::parse(r))
                .collect::<Result<_>>()?,
            output,
            workspace: format!("woof-{}", sc.name),
            video_socket: format!("{}/{}.sock", cfg.wolf.socket_dir, sc.name),
            session,
            tx,
            restarts: 0,
            last_viewer_launch: Instant::now(),
            cfg: sc.clone(),
        });
    }
    anyhow::ensure!(!seats.is_empty(), "ingen plats kunde kopplas till en skärm");

    for seat in &mut seats {
        if let Err(e) = start_seat(&cfg, &wolf, &sway, seat) {
            log::error!("plats '{}': {e:#}", seat.cfg.name);
        }
    }

    // Övervakning: nya enheter, döda visare och avslutade sessioner.
    let active: Arc<Mutex<HashSet<PathBuf>>> = Arc::new(Mutex::new(HashSet::new()));
    let seat_rules: Vec<(Vec<Rule>, bool)> = seats
        .iter()
        .map(|s| (s.rules.clone(), s.cfg.default))
        .collect();
    let mut last_session_check = Instant::now();

    while !stop.load(Ordering::SeqCst) {
        for dev in input::scan() {
            if active.lock().unwrap().contains(&dev.path) {
                continue;
            }
            let Some(idx) = input::assign(&dev, &seat_rules) else {
                continue;
            };
            let seat = &seats[idx];
            log::info!(
                "{} ({}) -> plats '{}'",
                dev.name,
                dev.path.display(),
                seat.cfg.name
            );
            active.lock().unwrap().insert(dev.path.clone());
            let (tx, active, stop, path) = (
                seat.tx.clone(),
                active.clone(),
                stop.clone(),
                dev.path.clone(),
            );
            std::thread::spawn(move || {
                if let Err(e) = input::forward_device(&path, tx, &stop) {
                    log::info!("{} släppt: {e:#}", path.display());
                }
                active.lock().unwrap().remove(&path);
            });
        }

        let check_sessions = last_session_check.elapsed() > Duration::from_secs(5);
        if check_sessions {
            last_session_check = Instant::now();
        }
        let running: Option<HashSet<String>> = if check_sessions {
            running_sessions(&wolf).ok()
        } else {
            None
        };

        for seat in &mut seats {
            let current = seat.session.lock().unwrap().clone();
            let alive = match (&current, &running) {
                (None, _) => false,
                (Some(id), Some(ids)) => ids.contains(id),
                (Some(_), None) => true,
            };
            if !alive && (current.is_some() || check_sessions) {
                if seat.restarts >= 5 {
                    continue;
                }
                seat.restarts += 1;
                log::warn!(
                    "plats '{}': sessionen körs inte, startar om (försök {})",
                    seat.cfg.name,
                    seat.restarts
                );
                if let Err(e) = start_seat(&cfg, &wolf, &sway, seat) {
                    log::error!("plats '{}': {e:#}", seat.cfg.name);
                }
                continue;
            }
            if current.is_some()
                && seat.last_viewer_launch.elapsed() > Duration::from_secs(10)
                && Path::new(&seat.video_socket).exists()
                && !sway.workspace_has_window(&seat.workspace).unwrap_or(true)
            {
                log::info!("plats '{}': startar visaren igen", seat.cfg.name);
                seat.last_viewer_launch = Instant::now();
                if let Err(e) =
                    sway.launch_viewer(&seat.workspace, &seat.output, &seat.video_socket)
                {
                    log::error!("plats '{}': {e:#}", seat.cfg.name);
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }

    log::info!("avslutar, stoppar sessioner");
    for seat in &seats {
        if let Some(id) = seat.session.lock().unwrap().take() {
            let _ = wolf.stop_session(&id);
        }
    }
    Ok(())
}

fn running_sessions(wolf: &wolf::WolfClient) -> Result<HashSet<String>> {
    let v = wolf.get("/api/v1/sessions")?;
    Ok(v["sessions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|s| s["client_id"].as_str().map(str::to_string))
        .collect())
}

fn start_seat(
    cfg: &Config,
    wolf: &wolf::WolfClient,
    sway: &sway::Sway,
    seat: &mut Seat,
) -> Result<()> {
    if let Some(old) = seat.session.lock().unwrap().take() {
        let _ = wolf.stop_session(&old);
    }
    let app_title = seat.cfg.app.clone().unwrap_or_else(|| cfg.wolf.app.clone());
    let app_id = wolf.app_id(&app_title)?;
    let _ = std::fs::remove_file(&seat.video_socket);

    log::info!(
        "plats '{}': startar '{app_title}' {}x{}@{} på {}",
        seat.cfg.name,
        seat.cfg.width,
        seat.cfg.height,
        seat.cfg.refresh,
        seat.output
    );
    let id = wolf::start_local_session(
        wolf,
        &wolf::LocalSessionSpec {
            app_id: &app_id,
            width: seat.cfg.width,
            height: seat.cfg.height,
            refresh: seat.cfg.refresh,
            video_socket: &seat.video_socket,
            video_port: cfg.wolf.video_port,
            audio_port: cfg.wolf.audio_port,
            secret: wolf::random_secret(),
        },
    )?;
    log::info!("plats '{}': session {id}", seat.cfg.name);
    *seat.session.lock().unwrap() = Some(id);

    // Vänta på att Wolf skapar bildsocketen och gör den läsbar för visaren (Sway-användaren).
    let deadline = Instant::now() + Duration::from_secs(60);
    while !Path::new(&seat.video_socket).exists() {
        anyhow::ensure!(
            Instant::now() < deadline,
            "Wolf skapade aldrig {} (titta i journalctl -u wolf)",
            seat.video_socket
        );
        std::thread::sleep(Duration::from_millis(250));
    }
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&seat.video_socket, std::fs::Permissions::from_mode(0o666)).ok();

    seat.last_viewer_launch = Instant::now();
    sway.launch_viewer(&seat.workspace, &seat.output, &seat.video_socket)
}

/// En tråd per plats som skickar inmatning till Wolf, och slår ihop musrörelser
/// som hunnit samlas på hög så att musen inte släpar efter.
fn spawn_sender(
    wolf: wolf::WolfClient,
    session: Arc<Mutex<Option<String>>>,
    rx: Receiver<Outgoing>,
) {
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut batch = vec![first];
            while let Ok(more) = rx.try_recv() {
                batch.push(more);
            }
            let mut packets: Vec<Vec<u8>> = Vec::new();
            let (mut dx, mut dy) = (0i32, 0i32);
            for msg in batch {
                match msg {
                    Outgoing::MouseMove(x, y) => {
                        dx += x;
                        dy += y;
                    }
                    Outgoing::Packet(p) => {
                        push_move(&mut packets, &mut dx, &mut dy);
                        packets.push(p);
                    }
                }
            }
            push_move(&mut packets, &mut dx, &mut dy);

            let Some(id) = session.lock().unwrap().clone() else {
                continue;
            };
            for p in packets {
                if let Err(e) = wolf.send_input(&id, &packets::to_hex(&p)) {
                    log::debug!("inmatning till session {id} misslyckades: {e:#}");
                }
            }
        }
    });
}

fn push_move(packets: &mut Vec<Vec<u8>>, dx: &mut i32, dy: &mut i32) {
    if *dx != 0 || *dy != 0 {
        packets.push(packets::mouse_move_rel(
            input::clamp16(*dx),
            input::clamp16(*dy),
        ));
        *dx = 0;
        *dy = 0;
    }
}
