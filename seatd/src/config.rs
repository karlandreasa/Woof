//! Konfigurationen i /etc/woof/seats.toml.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub wolf: WolfConfig,
    #[serde(default, rename = "seat")]
    pub seats: Vec<SeatConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WolfConfig {
    /// Wolfs API-socket på värden.
    #[serde(default = "default_socket")]
    pub socket: String,
    /// Wolf-appen som startas på en plats om platsen inte anger något annat.
    #[serde(default = "default_app")]
    pub app: String,
    /// Katalog (delad med Wolf-containern) där bildsocketarna skapas.
    #[serde(default = "default_socket_dir")]
    pub socket_dir: String,
    #[serde(default = "default_video_port")]
    pub video_port: u16,
    #[serde(default = "default_audio_port")]
    pub audio_port: u16,
}

impl Default for WolfConfig {
    fn default() -> Self {
        Self {
            socket: default_socket(),
            app: default_app(),
            socket_dir: default_socket_dir(),
            video_port: default_video_port(),
            audio_port: default_audio_port(),
        }
    }
}

fn default_socket() -> String {
    "/run/wolf/wolf.sock".into()
}
fn default_app() -> String {
    "Desktop (xfce)".into()
}
fn default_socket_dir() -> String {
    "/run/woof".into()
}
fn default_video_port() -> u16 {
    48100
}
fn default_audio_port() -> u16 {
    48200
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeatConfig {
    /// Platsens namn, t.ex. "plats1". Bara bokstäver, siffror, - och _.
    pub name: String,
    /// Skärmens namn i Sway (t.ex. "HDMI-A-1", se `woof-seatd list`),
    /// eller "*" för första lediga skärm.
    #[serde(default = "default_output")]
    pub output: String,
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    #[serde(default = "default_refresh")]
    pub refresh: u32,
    /// Wolf-app för just den här platsen (annars [wolf].app).
    pub app: Option<String>,
    /// Regler för vilka enheter som hör till platsen (se seats.toml).
    #[serde(default)]
    pub devices: Vec<String>,
    /// Platsen får alla tangentbord och möss som ingen regel pekar ut.
    #[serde(default)]
    pub default: bool,
}

fn default_output() -> String {
    "*".into()
}
fn default_width() -> u32 {
    1920
}
fn default_height() -> u32 {
    1080
}
fn default_refresh() -> u32 {
    60
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("kunde inte läsa {}", path.display()))?;
        let cfg: Config =
            toml::from_str(&text).with_context(|| format!("fel i {}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<()> {
        let mut names = std::collections::HashSet::new();
        for s in &self.seats {
            anyhow::ensure!(
                !s.name.is_empty()
                    && s.name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
                "ogiltigt platsnamn '{}' (bara a-z, 0-9, - och _)",
                s.name
            );
            anyhow::ensure!(
                names.insert(&s.name),
                "platsnamnet '{}' finns två gånger",
                s.name
            );
            for rule in &s.devices {
                crate::input::Rule::parse(rule).with_context(|| {
                    format!("plats '{}': ogiltig enhetsregel '{}'", s.name, rule)
                })?;
            }
        }
        anyhow::ensure!(
            self.seats.iter().filter(|s| s.default).count() <= 1,
            "högst en plats får ha default = true"
        );
        Ok(())
    }
}
