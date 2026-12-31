//! The controller and microphone picked on the settings Input page.
//!
//! `controller` holds one pad name; no file means every pad. `speech-source`
//! holds `all`, `auto` or a `PipeWire` node name, and the speech sidecar reads it
//! at each press.

use core::time::Duration;
use std::collections::BTreeMap;
use std::{io, io::Write as _, path::PathBuf};

use tehuti_core::bar_corner::{Corner, Item};
use tehuti_core::dispatch::{
    ControllerChoice, Microphone, MicrophoneChoice, RelayState, SpeechEngine, SpeechLocation,
};
use tehuti_protocol::ButtonName;

fn is_socket_path(path: &str) -> bool {
    with_variables(path).is_some_and(|expanded| expanded.starts_with('/'))
}

fn with_variables(path: &str) -> Option<String> {
    let Some((before, after)) = path.split_once('$') else {
        return Some(path.to_owned());
    };
    let (name, rest) = match after.strip_prefix('{') {
        Some(braced) => braced.split_once('}')?,
        None => after.split_at(
            after
                .find(|letter: char| !letter.is_ascii_alphanumeric() && letter != '_')
                .unwrap_or(after.len()),
        ),
    };
    let value = std::env::var(name).ok().filter(|value| !value.contains('$'))?;
    Some(format!("{before}{value}{}", with_variables(rest)?))
}

fn has_settings(directory: &std::path::Path) -> io::Result<bool> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_file() || kind.is_symlink() || (kind.is_dir() && has_settings(&entry.path())?) {
            return Ok(true);
        }
    }
    Ok(false)
}

const PRESSED: &str = "controller-pressed.json";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum SavedButton {
    Name(ButtonName),
    Code(u16),
}

#[derive(Debug, Clone)]
pub struct Store {
    directory: PathBuf,
}

impl Store {
    #[must_use]
    pub const fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    pub(crate) fn is_new(&self) -> io::Result<bool> {
        has_settings(&self.directory).map(|found| !found)
    }

    pub(crate) fn mark_first_run(state: &std::path::Path) -> io::Result<bool> {
        std::fs::create_dir_all(state)?;
        match std::fs::File::create_new(state.join("speech-guide")) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// # Errors
    /// Returns an error when neither config directory nor home is available.
    pub fn from_env() -> io::Result<Self> {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|root| Self::new(root.join("tehuti")))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "config directory unavailable"))
    }

    /// # Errors
    /// Returns file read errors other than a missing file.
    pub fn controller(&self) -> io::Result<ControllerChoice> {
        Ok(self
            .line("controller")?
            .map_or(ControllerChoice::Auto, ControllerChoice::Named))
    }

    /// # Errors
    /// Returns config directory, file write and atomic replacement errors.
    pub fn set_controller(&self, choice: &ControllerChoice) -> io::Result<()> {
        match choice {
            ControllerChoice::Auto => match std::fs::remove_file(self.directory.join("controller")) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                Ok(()) | Err(_) => Ok(()),
            },
            ControllerChoice::Named(name) => self.replace("controller", name),
        }
    }

    /// # Errors
    /// Returns file read errors other than a missing file.
    pub fn update_channel(&self) -> io::Result<Option<tehuti_core::update::Channel>> {
        let Some(line) = self.line("update-channel")? else {
            return Ok(None);
        };
        let channel = tehuti_core::update::Channel::parse(&line);
        if channel.is_none() {
            tracing::warn!(value = %line, "saved update channel is neither latest nor prerelease; ignoring it");
        }
        Ok(channel)
    }

    /// # Errors
    /// Returns config directory, file write and atomic replacement errors.
    pub fn set_update_channel(&self, channel: tehuti_core::update::Channel) -> io::Result<()> {
        self.replace("update-channel", channel.name())
    }

    /// # Errors
    /// Returns file read errors other than a missing file.
    pub fn microphone(&self) -> io::Result<MicrophoneChoice> {
        Ok(match self.line("speech-source")?.as_deref() {
            None | Some("all") => MicrophoneChoice::All,
            Some("auto") => MicrophoneChoice::Auto,
            Some(name) => MicrophoneChoice::Named(name.to_owned()),
        })
    }

    /// # Errors
    /// Returns config directory, file write and atomic replacement errors.
    pub fn set_microphone(&self, choice: &MicrophoneChoice) -> io::Result<()> {
        self.replace(
            "speech-source",
            match choice {
                MicrophoneChoice::All => "all",
                MicrophoneChoice::Auto => "auto",
                MicrophoneChoice::Named(name) => name,
            },
        )
    }

    pub(crate) fn speech_engine(&self) -> SpeechEngine {
        match std::fs::read_to_string(self.directory.join("speech-engine")) {
            Ok(value) => match value.trim() {
                "whisper" => SpeechEngine::Whisper,
                "tinyasr" => SpeechEngine::TinyAsr,
                unknown => {
                    tracing::warn!(unknown, "unknown speech engine, using Whisper");
                    SpeechEngine::Whisper
                }
            },
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(%error, "speech engine unreadable, using Whisper");
                }
                SpeechEngine::Whisper
            }
        }
    }

    pub(crate) fn set_speech_engine(&self, engine: SpeechEngine) -> io::Result<()> {
        self.replace("speech-engine", engine.name())
    }

    pub(crate) fn speech_location(&self) -> SpeechLocation {
        match std::fs::read_to_string(self.directory.join("speech-location")) {
            Ok(value) => match value.trim() {
                "local" => SpeechLocation::Local,
                "remote" => SpeechLocation::Remote,
                unknown => {
                    tracing::warn!(unknown, "unknown speech location, using remote");
                    SpeechLocation::Remote
                }
            },
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(%error, "speech location unreadable, using remote");
                }
                SpeechLocation::Remote
            }
        }
    }

    pub(crate) fn set_speech_location(&self, location: SpeechLocation) -> io::Result<()> {
        self.replace("speech-location", location.name())
    }

    pub(crate) fn remote_languages(&self) -> Vec<String> {
        let Ok(text) = std::fs::read_to_string(self.directory.join("speech.toml")) else {
            return Vec::new();
        };
        let Ok(table) = text.parse::<toml::Table>() else {
            return Vec::new();
        };
        table
            .get("remote")
            .and_then(toml::Value::as_table)
            .map_or_default(|remote| {
                remote
                    .iter()
                    .filter(|(language, path)| {
                        path.as_str().is_some_and(is_socket_path)
                            && (2..=8).contains(&language.len())
                            && language.bytes().all(|byte| byte.is_ascii_lowercase())
                    })
                    .map(|(language, _)| language.clone())
                    .collect()
            })
    }

    /// # Errors
    /// Returns read errors or invalid saved data.
    pub fn disabled_controllers(&self) -> io::Result<Vec<String>> {
        let Some(source) = self.line("controllers-disabled.json")? else {
            return Ok(Vec::new());
        };
        serde_json::from_str(&source).map_err(io::Error::other)
    }

    /// # Errors
    /// Returns serialization, file write and replacement errors.
    pub fn set_disabled_controllers(&self, names: &[String]) -> io::Result<()> {
        self.replace(
            "controllers-disabled.json",
            &serde_json::to_string(names).map_err(io::Error::other)?,
        )
    }

    /// Microphone node names the user turned off.
    ///
    /// # Errors
    /// Returns read errors or invalid saved data.
    pub fn disabled_microphones(&self) -> io::Result<Vec<String>> {
        let Some(source) = self.line("microphones-disabled.json")? else {
            return Ok(Vec::new());
        };
        serde_json::from_str(&source).map_err(io::Error::other)
    }

    /// # Errors
    /// Returns serialization, file write and replacement errors.
    pub fn set_disabled_microphones(&self, names: &[String]) -> io::Result<()> {
        self.replace(
            "microphones-disabled.json",
            &serde_json::to_string(names).map_err(io::Error::other)?,
        )
    }

    /// # Errors
    /// Returns read errors or invalid controller binding data.
    pub fn controller_bindings(
        &self,
    ) -> io::Result<std::collections::BTreeMap<String, tehuti_protocol::ButtonName>> {
        let Some(source) = self.line("controller-talk.json")? else {
            return Ok(std::collections::BTreeMap::new());
        };
        let bindings: std::collections::BTreeMap<String, tehuti_protocol::ButtonName> =
            serde_json::from_str(&source).map_err(io::Error::other)?;
        if bindings.values().any(|button| {
            !matches!(
                button,
                tehuti_protocol::ButtonName::Record | tehuti_protocol::ButtonName::Start
            )
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "controller talk must be Record or Start",
            ));
        }
        Ok(bindings)
    }

    /// # Errors
    /// Returns serialization, file write and replacement errors.
    pub fn set_controller_bindings(
        &self,
        bindings: &std::collections::BTreeMap<String, tehuti_protocol::ButtonName>,
    ) -> io::Result<()> {
        self.replace(
            "controller-talk.json",
            &serde_json::to_string(bindings).map_err(io::Error::other)?,
        )
    }

    pub(crate) fn pressed_buttons(&self) -> io::Result<BTreeMap<String, ButtonName>> {
        let Some(source) = self.line(PRESSED)? else {
            return Ok(BTreeMap::new());
        };
        let saved: BTreeMap<String, SavedButton> = serde_json::from_str(&source).map_err(io::Error::other)?;
        saved
            .into_iter()
            .map(|(key, value)| {
                let button = match value {
                    SavedButton::Name(name) => name,
                    SavedButton::Code(code) => crate::controller::unnamed_button(code).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "invalid pad button code")
                    })?,
                };
                if !tehuti_core::dispatch::can_learn(button) {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "reserved pad button"));
                }
                Ok((key, button))
            })
            .collect()
    }

    pub(crate) fn set_pressed_buttons(&self, buttons: &BTreeMap<String, ButtonName>) -> io::Result<()> {
        let saved: BTreeMap<_, _> = buttons
            .iter()
            .map(|(key, button)| {
                (
                    key,
                    if let ButtonName::PadCode(code) = button {
                        SavedButton::Code(*code)
                    } else {
                        SavedButton::Name(*button)
                    },
                )
            })
            .collect();
        self.replace(PRESSED, &serde_json::to_string(&saved).map_err(io::Error::other)?)
    }

    /// The saved stick deadzones by pad id, in thousandths of full travel.
    /// # Errors
    /// Returns read errors or a deadzone of half the travel or more.
    pub fn controller_deadzones(&self) -> io::Result<std::collections::BTreeMap<String, u16>> {
        let Some(source) = self.line("controller-deadzone.json")? else {
            return Ok(std::collections::BTreeMap::new());
        };
        let deadzones: std::collections::BTreeMap<String, u16> =
            serde_json::from_str(&source).map_err(io::Error::other)?;
        if deadzones.values().any(|deadzone| *deadzone >= 500) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "controller deadzone must be under half the travel",
            ));
        }
        Ok(deadzones)
    }

    /// # Errors
    /// Returns serialization, file write and replacement errors.
    pub fn set_controller_deadzones(
        &self,
        deadzones: &std::collections::BTreeMap<String, u16>,
    ) -> io::Result<()> {
        self.replace(
            "controller-deadzone.json",
            &serde_json::to_string(deadzones).map_err(io::Error::other)?,
        )
    }

    /// The saved stick rest offsets by pad id, in thousandths of half travel.
    /// # Errors
    /// Returns read errors or an offset beyond half the travel.
    pub fn controller_recentres(&self) -> io::Result<std::collections::BTreeMap<String, [i16; 4]>> {
        let Some(source) = self.line("controller-recentre.json")? else {
            return Ok(std::collections::BTreeMap::new());
        };
        let rests: std::collections::BTreeMap<String, [i16; 4]> =
            serde_json::from_str(&source).map_err(io::Error::other)?;
        if rests.values().flatten().any(|offset| offset.abs() > 500) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "controller rest must stay within half the travel",
            ));
        }
        Ok(rests)
    }

    /// # Errors
    /// Returns serialization, file write and replacement errors.
    pub fn set_controller_recentres(
        &self,
        rests: &std::collections::BTreeMap<String, [i16; 4]>,
    ) -> io::Result<()> {
        self.replace(
            "controller-recentre.json",
            &serde_json::to_string(rests).map_err(io::Error::other)?,
        )
    }

    pub(crate) fn bar_corner(&self) -> io::Result<Corner> {
        let source = match crate::contexts::read_context(&self.directory.join("bar-corner.json")) {
            Ok(source) => source,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Corner::default()),
            Err(error) => return Err(error),
        };
        let names: Vec<String> = serde_json::from_str(&source).map_err(io::Error::other)?;
        Ok(names
            .into_iter()
            .filter_map(|name| Item::ALL.into_iter().find(|item| item.name() == name))
            .collect())
    }

    pub(crate) fn set_bar_corner(&self, corner: &Corner) -> io::Result<()> {
        let names: Vec<_> = corner.items().iter().map(|item| item.name()).collect();
        self.replace(
            "bar-corner.json",
            &serde_json::to_string(&names).map_err(io::Error::other)?,
        )
    }

    fn line(&self, name: &str) -> io::Result<Option<String>> {
        match std::fs::read_to_string(self.directory.join(name)) {
            Ok(value) => Ok(value
                .lines()
                .next()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn replace(&self, name: &str, value: &str) -> io::Result<()> {
        if value.contains('\n') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "choice spans lines"));
        }
        std::fs::create_dir_all(&self.directory)?;
        let path = self.directory.join(name);
        let temporary = path.with_extension("tmp");
        let mut file = std::fs::File::create(&temporary)?;
        writeln!(file, "{value}")?;
        file.sync_all()?;
        std::fs::rename(temporary, path)
    }
}

/// Capture sources in a `pw-dump` listing, as the speech sidecar finds them: no monitors.
#[must_use]
pub fn capture_sources(listing: &serde_json::Value) -> Vec<Microphone> {
    let mut microphones: Vec<Microphone> = Vec::new();
    for node in listing.as_array().into_iter().flatten() {
        if node.get("type").and_then(serde_json::Value::as_str) != Some("PipeWire:Interface:Node") {
            continue;
        }
        let Some(properties) = node.pointer("/info/props") else {
            continue;
        };
        let text = |key: &str| properties.get(key).and_then(serde_json::Value::as_str);
        let Some(name) = text("node.name").filter(|name| !name.is_empty()) else {
            continue;
        };
        if text("media.class") != Some("Audio/Source")
            || text("device.class") == Some("monitor")
            || name.ends_with(".monitor")
            || microphones.iter().any(|microphone| microphone.name == name)
        {
            continue;
        }
        let description = text("node.description")
            .or_else(|| text("node.nick"))
            .unwrap_or(name);
        let relay = [Some(name), Some(description), text("application.name")]
            .into_iter()
            .flatten()
            .any(|word| {
                word.to_lowercase()
                    .replace([' ', '-', '_'], "")
                    .contains("audiorelay")
            })
            .then(|| {
                if node.pointer("/info/state").and_then(serde_json::Value::as_str) == Some("running") {
                    RelayState::Connected
                } else {
                    RelayState::Waiting
                }
            });
        microphones.push(Microphone {
            name: name.to_owned(),
            description: description.to_owned(),
            relay,
        });
    }
    microphones
}

/// Lists capture sources off the event loop; an empty list when `pw-dump` fails or hangs.
#[must_use]
pub fn list_microphones() -> std::sync::mpsc::Receiver<Vec<Microphone>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("microphones".into())
        .spawn(move || {
            let _sent = sender.send(run_pw_dump().unwrap_or_else(|error| {
                tracing::warn!(%error, "microphone listing failed");
                Vec::new()
            }));
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "microphone listing thread failed");
    }
    receiver
}

pub(crate) fn run_pw_dump() -> io::Result<Vec<Microphone>> {
    let mut child = crate::child_process::command("pw-dump")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing stdout"))?;
    let (sender, receiver) = std::sync::mpsc::channel();
    let _reader = std::thread::Builder::new()
        .spawn(move || {
            let _sent = sender.send(io::read_to_string(stdout));
        })
        .inspect_err(|_error| {
            let _killed = child.kill();
            let _reaped = child.wait();
        })?;
    let started = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(io::Error::other(status.to_string()));
            }
            break;
        }
        if started.elapsed() >= Duration::from_secs(3) {
            let _killed = child.kill();
            let _reaped = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "timed out"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = receiver
        .recv_timeout(Duration::from_secs(4).saturating_sub(started.elapsed()))
        .map_err(io::Error::other)??;
    let listing: serde_json::Value = serde_json::from_str(&output).map_err(io::Error::other)?;
    if !listing.is_array() {
        return Err(io::Error::other("expected a list of nodes"));
    }
    Ok(capture_sources(&listing))
}

#[cfg(test)]
mod tests {
    use super::{Store, capture_sources};
    use tehuti_core::dispatch::{ControllerChoice, Microphone, MicrophoneChoice, RelayState};

    #[test]
    fn choices_survive_reopening_and_auto_controller_removes_its_file() -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::new(directory.path().join("tehuti"));
        assert_eq!(store.controller()?, ControllerChoice::Auto);
        assert_eq!(store.microphone()?, MicrophoneChoice::All);
        let pad = ControllerChoice::Named("Wireless Controller".into());
        store.set_controller(&pad)?;
        store.set_microphone(&MicrophoneChoice::Named("alsa_input.analog".into()))?;
        let reopened = Store::new(directory.path().join("tehuti"));
        assert_eq!(reopened.controller()?, pad);
        assert_eq!(
            reopened.microphone()?,
            MicrophoneChoice::Named("alsa_input.analog".into())
        );
        reopened.set_microphone(&MicrophoneChoice::Auto)?;
        assert_eq!(
            std::fs::read_to_string(directory.path().join("tehuti/speech-source"))?,
            "auto\n"
        );
        reopened.set_controller(&ControllerChoice::Auto)?;
        reopened.set_controller(&ControllerChoice::Auto)?;
        assert!(!directory.path().join("tehuti/controller").exists());
        assert_eq!(reopened.controller()?, ControllerChoice::Auto);
        Ok(())
    }

    #[test]
    fn off_microphones_survive_reopening() -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::new(directory.path().to_path_buf());
        assert_eq!(store.disabled_microphones()?, Vec::<String>::new());
        store.set_disabled_microphones(&["alsa_input.analog".to_owned()])?;
        assert_eq!(
            Store::new(directory.path().to_path_buf()).disabled_microphones()?,
            vec!["alsa_input.analog".to_owned()]
        );
        Ok(())
    }

    #[test]
    fn controller_bindings_survive_reopening_and_reject_invalid_buttons() -> std::io::Result<()> {
        use tehuti_protocol::ButtonName;
        let directory = tempfile::tempdir()?;
        let store = Store::new(directory.path().to_path_buf());
        let bindings = std::collections::BTreeMap::from([
            ("Elite".into(), ButtonName::Start),
            ("Share pad".into(), ButtonName::Record),
        ]);
        store.set_controller_bindings(&bindings)?;
        let reopened = Store::new(directory.path().to_path_buf());
        assert_eq!(reopened.controller_bindings()?, bindings);
        std::fs::write(
            directory.path().join("controller-talk.json"),
            r#"{"Pad":"guide"}"#,
        )?;
        assert!(reopened.controller_bindings().is_err());
        Ok(())
    }

    #[test]
    fn controller_deadzones_survive_reopening_and_reject_absurd_values() -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::new(directory.path().to_path_buf());
        assert!(store.controller_deadzones()?.is_empty());
        let deadzones =
            std::collections::BTreeMap::from([("Elite".to_owned(), 250), ("Plain".to_owned(), 0)]);
        store.set_controller_deadzones(&deadzones)?;
        let reopened = Store::new(directory.path().to_path_buf());
        assert_eq!(reopened.controller_deadzones()?, deadzones);
        std::fs::write(
            directory.path().join("controller-deadzone.json"),
            r#"{"Pad":900}"#,
        )?;
        assert!(reopened.controller_deadzones().is_err());
        Ok(())
    }

    #[test]
    fn controller_rests_survive_reopening_and_reject_absurd_values() -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::new(directory.path().to_path_buf());
        assert!(store.controller_recentres()?.is_empty());
        let rests = std::collections::BTreeMap::from([("Elite".to_owned(), [-104, 238, 0, 12])]);
        store.set_controller_recentres(&rests)?;
        assert_eq!(
            Store::new(directory.path().to_path_buf()).controller_recentres()?,
            rests
        );
        std::fs::write(
            directory.path().join("controller-recentre.json"),
            r#"{"Pad":[900,0,0,0]}"#,
        )?;
        assert!(store.controller_recentres().is_err());
        Ok(())
    }

    #[test]
    fn pw_dump_listing_keeps_named_capture_devices_once() {
        let listing = serde_json::json!([
            {"type": "PipeWire:Interface:Node", "info": {"props": {
                "node.name": "alsa_input.pci-0000_00_1b.0.analog-stereo",
                "node.description": "Built-in Audio Analog Stereo",
                "media.class": "Audio/Source"}}},
            {"type": "PipeWire:Interface:Node", "info": {"props": {
                "node.name": "alsa_output.analog-stereo.monitor", "media.class": "Audio/Source"}}},
            {"type": "PipeWire:Interface:Node", "info": {"props": {
                "node.name": "renamed", "device.class": "monitor", "media.class": "Audio/Source"}}},
            {"type": "PipeWire:Interface:Node", "info": {"props": {
                "node.name": "alsa_output.analog-stereo", "media.class": "Audio/Sink"}}},
            {"type": "PipeWire:Interface:Node", "info": {"props": {
                "node.name": "bluez_input.headset", "media.class": "Audio/Source"}}},
            {"type": "PipeWire:Interface:Node", "info": {"props": {
                "node.name": "bluez_input.headset", "media.class": "Audio/Source"}}},
            {"type": "PipeWire:Interface:Device"}
        ]);
        assert_eq!(
            capture_sources(&listing),
            vec![
                Microphone {
                    name: "alsa_input.pci-0000_00_1b.0.analog-stereo".into(),
                    description: "Built-in Audio Analog Stereo".into(),
                    relay: None,
                },
                Microphone {
                    name: "bluez_input.headset".into(),
                    description: "bluez_input.headset".into(),
                    relay: None,
                },
            ]
        );
    }

    #[test]
    fn audiorelay_sources_carry_their_connection() {
        let listing = serde_json::json!([
            {"type": "PipeWire:Interface:Node", "info": {"state": "running", "props": {
                "node.name": "audiorelay-virtual-mic-a",
                "node.description": "Phone One",
                "media.class": "Audio/Source"}}},
            {"type": "PipeWire:Interface:Node", "info": {"state": "idle", "props": {
                "node.name": "input.b", "application.name": "Audio Relay",
                "media.class": "Audio/Source"}}},
            {"type": "PipeWire:Interface:Node", "info": {"state": "running", "props": {
                "node.name": "alsa_input.desk", "media.class": "Audio/Source"}}}
        ]);
        let relays: Vec<_> = capture_sources(&listing)
            .into_iter()
            .map(|mic| mic.relay)
            .collect();
        assert_eq!(
            relays,
            vec![Some(RelayState::Connected), Some(RelayState::Waiting), None]
        );
    }

    #[test]
    fn without_audiorelay_no_source_is_marked() {
        let listing = serde_json::json!([
            {"type": "PipeWire:Interface:Node", "info": {"state": "running", "props": {
                "node.name": "alsa_input.desk", "media.class": "Audio/Source"}}}
        ]);
        assert!(capture_sources(&listing).iter().all(|mic| mic.relay.is_none()));
    }
}
