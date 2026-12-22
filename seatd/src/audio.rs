//! Ljudutgångar på värden (PipeWire via dess Pulse-gränssnitt). Värdens PipeWire körs
//! av skärmanvändaren "woof" och lyssnar även på /run/woof/pulse/native, så att både
//! woof-seatd och Wolf-containern når den.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::process::Command;

pub const PULSE_SERVER: &str = "unix:/run/woof/pulse/native";

#[derive(Debug, Clone, Serialize)]
pub struct Sink {
    pub name: String,
    pub description: String,
}

pub fn pactl(args: &[&str]) -> Result<String> {
    let out = Command::new("pactl")
        .env("PULSE_SERVER", PULSE_SERVER)
        .args(args)
        .output()
        .context("kunde inte köra pactl")?;
    if !out.status.success() {
        bail!(
            "pactl {:?}: {}",
            args,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn available() -> bool {
    pactl(&["info"]).is_ok()
}

pub fn sinks() -> Result<Vec<Sink>> {
    list("sinks")
}

/// Mikrofoner och andra ingångar (inte utgångarnas egna "monitorer").
pub fn sources() -> Result<Vec<Sink>> {
    Ok(list("sources")?
        .into_iter()
        .filter(|s| !s.name.ends_with(".monitor"))
        .collect())
}

fn list(kind: &str) -> Result<Vec<Sink>> {
    let v: Value = serde_json::from_str(&pactl(&["-f", "json", "list", kind])?)?;
    Ok(v.as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|s| Sink {
            name: s["name"].as_str().unwrap_or("").to_string(),
            description: s["description"].as_str().unwrap_or("").to_string(),
        })
        .filter(|s| !s.name.is_empty())
        .collect())
}

/// Sätter alla ljudkort med HDMI/DP-utgångar i "pro-audio"-läge, där varje utgång blir
/// en egen ljudutgång som kan användas samtidigt.
pub fn set_hdmi_pro_audio(enable: bool) -> Result<()> {
    let v: Value = serde_json::from_str(&pactl(&["-f", "json", "list", "cards"])?)?;
    for card in v.as_array().cloned().unwrap_or_default() {
        let name = card["name"].as_str().unwrap_or("");
        let text = card.to_string().to_lowercase();
        if !(text.contains("hdmi") || text.contains("displayport")) {
            continue;
        }
        let profiles = card["profiles"].as_object().cloned().unwrap_or_default();
        let target = if enable {
            "pro-audio".to_string()
        } else {
            // Bästa vanliga profil: den med högst prioritet som inte är pro-audio/off.
            profiles
                .iter()
                .filter(|(k, _)| k.as_str() != "pro-audio" && k.as_str() != "off")
                .filter(|(_, p)| p["available"].as_bool().unwrap_or(true))
                .max_by_key(|(_, p)| p["priority"].as_i64().unwrap_or(0))
                .map(|(k, _)| k.clone())
                .unwrap_or_default()
        };
        if target.is_empty() || !profiles.contains_key(&target) {
            continue;
        }
        if card["active_profile"].as_str() != Some(target.as_str()) {
            log::info!("ljudkort {name}: profil {target}");
            if let Err(e) = pactl(&["set-card-profile", name, &target]) {
                log::warn!("{e:#}");
            }
        }
    }
    Ok(())
}

/// Väljer ljudutgång för en plats: angiven utgång om den finns, annars den utgång vars
/// beskrivning nämner skärmens modell (HDMI/DP-ljud), annars `fallback`.
pub fn pick_sink(
    sinks: &[Sink],
    configured: &str,
    monitor_desc: &str,
    fallback: Option<&str>,
) -> Option<String> {
    if !configured.is_empty() {
        return sinks
            .iter()
            .find(|s| s.name == configured)
            .map(|s| s.name.clone());
    }
    let words: Vec<String> = monitor_desc
        .split_whitespace()
        .filter(|w| w.len() >= 4)
        .map(|w| w.to_lowercase())
        .collect();
    if let Some(s) = sinks.iter().filter(|s| !is_network(&s.name)).find(|s| {
        let d = s.description.to_lowercase();
        words.iter().any(|w| d.contains(w.as_str()))
    }) {
        return Some(s.name.clone());
    }
    fallback.map(str::to_string)
}

/// Högtalare i nätverket (AirPlay). Väljs aldrig automatiskt: de blir standardutgång när
/// skärmens HDMI/DP-ljud försvinner, och då skulle platsen höras i ett annat rum.
fn is_network(name: &str) -> bool {
    name.starts_with("raop_")
}

pub fn default_sink() -> Option<String> {
    pactl(&["get-default-sink"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !is_network(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_by_monitor_model() {
        let sinks = vec![
            Sink {
                name: "a".into(),
                description: "Inbyggt ljud Analog stereo".into(),
            },
            Sink {
                name: "b".into(),
                description: "GA106 HDMI / DisplayPort 2 Output (DELL U2720Q)".into(),
            },
        ];
        assert_eq!(
            pick_sink(&sinks, "", "Dell Inc. DELL U2720Q ABC123", None),
            Some("b".into())
        );
        assert_eq!(
            pick_sink(&sinks, "a", "Dell U2720Q", None),
            Some("a".into())
        );
        assert_eq!(
            pick_sink(&sinks, "", "LG 27GL", Some("a")),
            Some("a".into())
        );
        assert_eq!(pick_sink(&sinks, "finns-inte", "", Some("a")), None);
    }
}
