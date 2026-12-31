use super::{Expectation, Sample, SpeechProcess, SpeechReply, SpeechTrial};
use core::{error::Error, time::Duration};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    io::{self, Write as _},
    os::unix::fs::DirBuilderExt as _,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Instant,
};
use tehuti_core::{
    State,
    dispatch::{SpeechEngine, SpeechLocation},
    speech::{SpeechEffect, SpeechFailure, SpeechInput},
};

#[derive(Default)]
struct Options {
    engines: Vec<SpeechEngine>,
    location: Option<SpeechLocation>,
    samples: Vec<String>,
}

fn options(arguments: &[OsString]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut words = arguments.iter();
    while let Some(flag) = words.next() {
        let value = words
            .next()
            .and_then(|word| word.to_str())
            .filter(|word| !word.is_empty() && !word.starts_with("--"))
            .ok_or_else(|| format!("missing value for {}", flag.to_string_lossy()))?;
        if flag == "--engine" {
            let engine = SpeechEngine::OPTIONS
                .into_iter()
                .find(|engine| engine.name() == value)
                .ok_or_else(|| format!("unknown engine {value}"))?;
            options.engines.push(engine);
        } else if flag == "--location" {
            let location = SpeechLocation::OPTIONS
                .into_iter()
                .find(|location| location.name() == value)
                .ok_or_else(|| format!("unknown location {value}"))?;
            options.location = Some(location);
        } else if flag == "--sample" {
            options.samples.push(value.into());
        } else {
            return Err(format!("unknown option {}", flag.to_string_lossy()));
        }
    }
    if options.engines.is_empty() {
        options.engines.push(SpeechEngine::default());
    }
    Ok(options)
}

pub fn run(arguments: &[OsString]) -> ExitCode {
    let options = match options(arguments) {
        Ok(options) => options,
        Err(message) => {
            let _written = writeln!(io::stderr().lock(), "speech-check: {message}");
            return ExitCode::from(2);
        }
    };
    check(&options).unwrap_or_else(|error| {
        let _written = writeln!(io::stderr().lock(), "speech-check: {error}");
        ExitCode::FAILURE
    })
}

struct PrivateDirectory(PathBuf);

impl PrivateDirectory {
    fn new(options: &Options) -> io::Result<Self> {
        let root = env::temp_dir().join(format!("tehuti-speech-check-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        let directory = Self(root);
        let config = directory.0.join("config/tehuti");
        fs::create_dir_all(&config)?;
        fs::create_dir_all(directory.0.join("state/tehuti"))?;
        let location = options.location.unwrap_or_default();
        fs::write(config.join("speech-location"), location.name())?;
        if location == SpeechLocation::Remote
            && let Some(source) = env::var_os("XDG_CONFIG_HOME")
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        {
            let routes = source.join("tehuti/speech.toml");
            if routes.is_file() {
                let _bytes = fs::copy(routes, config.join("speech.toml"))?;
            }
        }
        Ok(directory)
    }
}

impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            tracing::warn!(%error, "speech-check cleanup failed");
        }
    }
}

#[derive(Deserialize)]
struct Manifest {
    version: u32,
    samples: Vec<Sample>,
}

pub(super) fn load_samples(directory: &Path, selected: &[String]) -> Result<Vec<Sample>, Box<dyn Error>> {
    let mut manifest: Manifest = serde_json::from_slice(&fs::read(directory.join("samples.json"))?)?;
    if manifest.version != 1 {
        return Err(format!("unsupported sample version {}", manifest.version).into());
    }
    for name in selected {
        if !manifest.samples.iter().any(|sample| sample.name == *name) {
            return Err(format!("unknown sample {name}").into());
        }
    }
    manifest
        .samples
        .retain(|sample| selected.is_empty() || selected.contains(&sample.name));
    if manifest.samples.is_empty() {
        return Err("no samples".into());
    }
    for sample in &manifest.samples {
        if sample.name.trim().is_empty()
            || Path::new(&sample.file).file_name() != Some(std::ffi::OsStr::new(&sample.file))
        {
            return Err(format!("invalid sample {}", sample.name).into());
        }
    }
    Ok(manifest.samples)
}

fn known_misses(directory: &Path) -> Result<BTreeMap<String, Vec<String>>, Box<dyn Error>> {
    let bytes = match fs::read(directory.join("known-misses.json")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error.into()),
    };
    Ok(serde_json::from_slice(&bytes)?)
}

fn default_state() -> Result<(State, String), Box<dyn Error>> {
    let contexts = [
        include_str!("../../../../dist/contexts/firefox/context.toml"),
        include_str!("../../../../dist/contexts/kitty/context.toml"),
    ]
    .into_iter()
    .map(tehuti_protocol::parse_context)
    .collect::<Result<Vec<_>, _>>()?;
    let app_id = contexts
        .iter()
        .find(|context| context.app_id() != "*")
        .ok_or("missing default contexts")?
        .app_id()
        .to_owned();
    let prompt = crate::speech_vocabulary::prompt(&contexts, Some(&app_id), "");
    let (mut state, _) = tehuti_core::step(
        State::with_contexts(contexts),
        &tehuti_protocol::Event::Focus {
            app_id: Some(app_id),
            title: String::new(),
        },
    );
    state.set_window_focused(true);
    Ok((state, prompt))
}

pub(super) fn sample_directory(program: &Path) -> Option<PathBuf> {
    let beside = program.parent()?.join("samples");
    if beside.is_dir() {
        return Some(beside);
    }
    Some(env::var_os("TEHUTI_RELEASE_DIRECTORY").map_or(beside, |release| {
        PathBuf::from(release).join("sidecars/speech/samples")
    }))
}

fn check(options: &Options) -> Result<ExitCode, Box<dyn Error>> {
    let program = env::var_os("TEHUTI_SPEECH_SIDECAR").ok_or("set TEHUTI_SPEECH_SIDECAR")?;
    let directory = sample_directory(Path::new(&program)).ok_or("missing speech program")?;
    let samples = load_samples(&directory, &options.samples)?;
    let listed = known_misses(&directory)?;
    let (state, prompt) = default_state()?;
    let private = PrivateDirectory::new(options)?;
    let remote = crate::input_choice_store::Store::new(private.0.join("config/tehuti")).remote_languages();
    let mut process = SpeechProcess::new(vec![program]);
    process.private_root = Some(private.0.clone());
    let mut summary = Summary::default();
    let mut output = io::stdout().lock();
    let takes = options
        .engines
        .iter()
        .flat_map(|engine| samples.iter().map(move |sample| (*engine, sample)));
    for (session, (engine, sample)) in (0_u64..).zip(takes) {
        process.set_engine(engine);
        let duration = playback_duration(&directory.join(&sample.file));
        let reply = if process.gave_up() {
            SpeechReply::unavailable()
        } else {
            play(&mut process, session, sample, &prompt, duration)
        };
        let location = options.location.unwrap_or_else(|| {
            if remote.contains(&sample.language) {
                SpeechLocation::Remote
            } else {
                SpeechLocation::Local
            }
        });
        let mut trial = SpeechTrial::new(&state, Some(sample), &reply);
        if !silence_needed_no_engine(&trial, &reply) {
            check_route(&mut trial, engine, location);
        }
        let known = !matches!(sample.expect, Expectation::Nothing)
            && listed
                .get(expected_engine(engine, location))
                .is_some_and(|names| names.contains(&sample.name));
        summary.record(&trial, &sample.name, known);
        let row = Row {
            sample: &sample.name,
            known_miss: known,
            trial,
        };
        writeln!(output, "{}", serde_json::to_string(&row)?)?;
    }
    let result = if summary.unexpected == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    };
    writeln!(
        output,
        "{}",
        serde_json::json!({"summary": summary, "commit": env!("TEHUTI_GIT_HASH")})
    )?;
    Ok(result)
}

pub(super) fn playback_duration(path: &Path) -> Duration {
    let bytes = path.metadata().map_or(0, |metadata| metadata.len());
    Duration::from_millis(bytes / 32)
        .min(Duration::from_secs(60))
        .saturating_add(Duration::from_millis(100))
}

fn play(
    process: &mut SpeechProcess,
    session: u64,
    sample: &Sample,
    prompt: &str,
    duration: Duration,
) -> SpeechReply {
    let began = Instant::now();
    let mut started = None;
    let mut stopped = false;
    let interval = Duration::from_millis(10);
    while began.elapsed() < Duration::from_secs(180) {
        for reply in process.poll_replies(interval) {
            if reply.input == SpeechInput::Unavailable
                || matches!(reply.input,
                SpeechInput::Transcript { session: replied, .. } | SpeechInput::Failed { session: replied, .. } if replied == session)
            {
                return reply;
            }
        }
        if process.is_ready() && started.is_none() {
            if process
                .send_capture(
                    &SpeechEffect::Start { session },
                    prompt,
                    Some(&sample.language),
                    &[],
                    Some(&sample.name),
                )
                .is_err()
            {
                return SpeechReply::unavailable();
            }
            started = Some(Instant::now());
        }
        if !stopped && started.is_some_and(|start| start.elapsed() >= duration) {
            if process
                .send(&SpeechEffect::Stop {
                    session,
                    transcribe: true,
                })
                .is_err()
            {
                return SpeechReply::unavailable();
            }
            stopped = true;
        }
        std::thread::sleep(interval);
    }
    SpeechReply::unavailable()
}

const fn silence_needed_no_engine(trial: &SpeechTrial, reply: &SpeechReply) -> bool {
    matches!(trial.expected, Some(Expectation::Nothing))
        && trial.run.is_none()
        && matches!(
            reply.input,
            SpeechInput::Failed {
                reason: SpeechFailure::Silent,
                ..
            }
        )
}

const fn expected_engine(engine: SpeechEngine, location: SpeechLocation) -> &'static str {
    match location {
        SpeechLocation::Remote => "remote",
        SpeechLocation::Local => engine.name(),
    }
}

fn check_route(trial: &mut SpeechTrial, engine: SpeechEngine, location: SpeechLocation) {
    let expected = expected_engine(engine, location);
    let location = location.name();
    if let Some(run) = &trial.run {
        if run.engine == expected && run.location == location && !run.fallback {
            return;
        }
        trial.error = Some(format!(
            "expected engine {expected} at location {location}, ran engine {} at location {} (fallback {})",
            run.engine, run.location, run.fallback
        ));
    } else if trial.error.is_none() {
        trial.error = Some(format!(
            "missing run details for engine {expected} at location {location}"
        ));
    }
    trial.passed = false;
}

#[derive(Serialize)]
struct Row<'sample> {
    sample: &'sample str,
    known_miss: bool,
    #[serde(flatten)]
    trial: SpeechTrial,
}

#[derive(Default, Serialize)]
struct Summary {
    total: usize,
    passed: usize,
    unexpected: usize,
    known_misses: Vec<String>,
    unexpected_passes: Vec<String>,
}

impl Summary {
    fn record(&mut self, trial: &SpeechTrial, name: &str, known: bool) {
        self.total = self.total.saturating_add(1);
        if trial.passed {
            self.passed = self.passed.saturating_add(1);
            if known {
                self.unexpected_passes.push(name.into());
            }
        } else if known && trial.error.is_none() {
            self.known_misses.push(name.into());
        } else {
            self.unexpected = self.unexpected.saturating_add(1);
        }
    }
}
