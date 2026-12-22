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
        return find_sink(sinks, configured);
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

/// Högtalare i nätverket (AirPlay). Kan väljas för en plats men väljs aldrig automatiskt:
/// platsen skulle då kunna höras i ett annat rum.
fn is_network(name: &str) -> bool {
    name.starts_with("raop_")
}

/// Värdens tysta utgång (60-woof-tyst.conf). Standardutgång när inget ljudkort finns, så att
/// ingen AirPlay-högtalare blir det.
const SILENT: &str = "woof_tyst";

/// AirPlay-högtalarens namn utan IP-adress och port, som kan ändras:
/// "raop_sink.Kök.local.192.168.1.5.7000" -> "raop_sink.Kök.local".
fn stable_name(name: &str) -> &str {
    match name.find(".local.") {
        Some(i) if is_network(name) => &name[..i + ".local".len()],
        _ => name,
    }
}

/// Utgången med det sparade namnet, om den finns just nu.
pub fn find_sink(sinks: &[Sink], configured: &str) -> Option<String> {
    sinks
        .iter()
        .find(|s| s.name == configured || stable_name(&s.name) == stable_name(configured))
        .map(|s| s.name.clone())
}

/// Utgångarna som visas i webbgränssnittet. AirPlay-högtalare märks och står sist.
/// `own`: platser med egen AirPlay-mottagare. De göms, annars kan en plats spela till sig själv.
pub fn selectable(sinks: &[Sink], own: &[&str]) -> Vec<Sink> {
    let (network, local): (Vec<&Sink>, Vec<&Sink>) = sinks
        .iter()
        .filter(|s| s.name != SILENT)
        .partition(|s| is_network(&s.name));
    let mut list: Vec<Sink> = local.into_iter().cloned().collect();
    for s in network {
        if own.contains(&s.description.as_str()) {
            continue;
        }
        let name = stable_name(&s.name);
        let label = match s.description.as_str() {
            "" | "(null)" => name
                .trim_start_matches("raop_sink.")
                .trim_end_matches(".local"),
            d => d,
        };
        list.push(Sink {
            name: name.to_string(),
            description: format!("AirPlay: {label}"),
        });
    }
    list
}

pub fn default_sink() -> Option<String> {
    pactl(&["get-default-sink"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != SILENT && !is_network(s))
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

    fn sink(name: &str, description: &str) -> Sink {
        Sink {
            name: name.into(),
            description: description.into(),
        }
    }

    #[test]
    fn airplay_valjs_aldrig_av_sig_sjalv() {
        let sinks = vec![
            sink(SILENT, "Tyst"),
            sink("raop_sink.Kok.local.192.168.1.5.7000", "DELL U2720Q"),
        ];
        // Inte ens när den är enda utgången och heter som skärmen.
        assert_eq!(pick_sink(&sinks, "", "Dell Inc. DELL U2720Q", None), None);
        // Vald: hittas även när högtalaren fått en ny adress.
        for saved in [
            "raop_sink.Kok.local",
            "raop_sink.Kok.local.192.168.1.99.7000",
        ] {
            assert_eq!(
                pick_sink(&sinks, saved, "", None),
                Some("raop_sink.Kok.local.192.168.1.5.7000".into())
            );
        }
        assert_eq!(pick_sink(&sinks, "raop_sink.Ko.local", "", None), None);
    }

    #[test]
    fn valbara_utgangar() {
        let sinks = vec![
            sink("raop_sink.Kok.local.192.168.1.5.7000", "Kök"),
            sink("raop_sink.Sonos-1.local.192.168.1.6.7000", "(null)"),
            sink("raop_sink.abc.local.192.168.1.7.7000", "plats1"),
            sink(SILENT, "Tyst"),
            sink("alsa_output.hdmi", "HDMI"),
        ];
        let got: Vec<(String, String)> = selectable(&sinks, &["plats1"])
            .into_iter()
            .map(|s| (s.name, s.description))
            .collect();
        let want = [
            ("alsa_output.hdmi", "HDMI"),
            ("raop_sink.Kok.local", "AirPlay: Kök"),
            ("raop_sink.Sonos-1.local", "AirPlay: Sonos-1"),
        ];
        assert_eq!(got, want.map(|(n, d)| (n.to_string(), d.to_string())));
    }
}
