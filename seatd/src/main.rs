//! woof-seatd: kör en Wolf-session per fysisk skärm och kopplar valda tangentbord,
//! möss och handkontroller till respektive session. Har ett webbgränssnitt.
//!
//!   woof-seatd list              visa skärmar, enheter och Wolf-appar
//!   woof-seatd run [konfig]      kör (standard: /etc/woof/seats.toml)
//!   woof-seatd wolf-env [konfig] miljövariabler för Wolf (tangentbord), används av woof-prepare

mod airplay;
mod audio;
mod config;
mod daemon;
mod input;
mod keymap;
mod login;
mod memory;
mod mic;
mod packets;
mod pad;
mod priority;
mod seatnet;
mod secret;
mod sound;
mod sway;
mod system;
mod web;
mod wolf;

use anyhow::{Context, Result};
use config::Config;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const DEFAULT_CONFIG: &str = "/etc/woof/seats.toml";

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().collect();
    let cfg_path = args.get(2).map(String::as_str).unwrap_or(DEFAULT_CONFIG);
    let result = match args.get(1).map(String::as_str) {
        Some("list") => list(cfg_path),
        Some("run") => run(cfg_path),
        Some("wolf-env") => wolf_env(cfg_path),
        _ => {
            eprintln!("Användning: woof-seatd list | run | wolf-env [konfigurationsfil]");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        log::error!("{e:#}");
        std::process::exit(1);
    }
}

fn wolf_env(cfg_path: &str) -> Result<()> {
    // Wolfs compositor bestämmer tangentbordslayouten för skrivbord som körs direkt på den (XFCE).
    let cfg = Config::load(Path::new(cfg_path)).unwrap_or_default();
    for e in cfg.locale_env() {
        if e.starts_with("XKB_") {
            println!("{e}");
        }
    }
    Ok(())
}

fn list(cfg_path: &str) -> Result<()> {
    println!("== Skärmar ==");
    match sway::Sway::connect() {
        Ok(s) => {
            for o in s.outputs()? {
                println!("  {:<12} {}", o.name, o.desc);
            }
        }
        Err(e) => println!("  (Sway körs inte: {e:#})"),
    }

    println!("\n== Tangentbord, möss och handkontroller ==");
    for d in input::scan() {
        println!("  {}  [{}] {}", d.path.display(), d.kind(), d.name);
        println!("      {}", d.device_rule());
        if let Some(p) = d.port_rule() {
            println!("      {p}");
        }
    }

    println!("\n== Ljudutgångar ==");
    match audio::sinks() {
        Ok(sinks) => {
            for s in sinks {
                println!("  {:<60} {}", s.name, s.description);
            }
        }
        Err(e) => println!("  ({e:#})"),
    }

    println!("\n== Wolf-appar ==");
    let cfg = Config::load(Path::new(cfg_path))?;
    let w = wolf::WolfClient::new(&cfg.wolf.socket);
    match w.profiles() {
        Ok(profiles) => {
            for p in profiles {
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

fn run(cfg_path: &str) -> Result<()> {
    let path = Path::new(cfg_path);
    let old = std::fs::read_to_string(path).ok();
    let cfg = Config::load(path)?;
    // Ny fil, eller en från innan det fanns användare (den gamla sparas bredvid).
    if !old.as_deref().is_some_and(config::has_users) {
        if old.is_some() {
            std::fs::copy(path, path.with_extension("toml.fore-anvandare"))
                .context("kunde inte spara den gamla konfigurationen")?;
        }
        cfg.save(path)
            .context("kunde inte skriva konfigurationsfilen")?;
    }
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst))
            .context("signalhanterare")?;
    }
    let shared = Arc::new(Mutex::new(daemon::Shared {
        cfg,
        cfg_path: cfg_path.into(),
        cfg_version: 0,
        view: serde_json::json!({
            "seats": [], "outputs": [], "sinks": [], "devices": [], "moonlight_apps": [],
            "catalog": [], "messages": ["väntar på Wolf och Sway…"], "network": "",
            "desktop": config::DesktopConfig::default(), "power": config::PowerConfig::default(),
            "updates_cfg": config::UpdateConfig::default(), "storage": config::StorageConfig::default(),
            "updates": {}, "clients": [], "pending_pairings": [], "dedup_status": "",
        }),
        commands: vec![],
        login: Default::default(),
        sizes: Default::default(),
    }));
    if let Err(e) = web::spawn(shared.clone()) {
        log::error!("webbgränssnittet kunde inte starta: {e:#}");
    }
    daemon::Daemon::new(shared, stop.clone())?.run()
}
