use super::{Sample, SpeechEffect, SpeechInput, SpeechProcess, SpeechReply, SpeechTrial, Testing, check};
use core::time::Duration;
use std::path::Path;
use tehuti_core::{SpeechPreview, dispatch::TestSpeech};

impl Testing {
    pub(crate) fn load(&mut self, process: Option<&SpeechProcess>) {
        let directory = process
            .and_then(|process| process.command.first())
            .and_then(|command| check::sample_directory(Path::new(command)))
            .filter(|directory| directory.is_dir())
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sidecars/speech/samples"));
        self.samples = Some(
            check::load_samples(&directory, &[])
                .inspect_err(|error| tracing::warn!(%error, "speech samples unavailable"))
                .unwrap_or_default()
                .into_iter()
                .map(|sample| {
                    let duration = check::playback_duration(&directory.join(&sample.file));
                    (sample, duration)
                })
                .collect(),
        );
    }

    fn selected(&self, page: &TestSpeech) -> Option<&(Sample, Duration)> {
        let name = page.sample()?;
        self.samples
            .as_ref()?
            .iter()
            .find(|(sample, _)| sample.name == name)
    }

    pub(crate) fn send(
        &self,
        process: Option<&mut SpeechProcess>,
        page: &TestSpeech,
        command: &SpeechEffect,
        prompt: &str,
    ) -> Option<Duration> {
        let sample = self.selected(page);
        let playback = sample.filter(|_| page.playing());
        if page.playing() && playback.is_none() {
            return None;
        }
        if let Some(process) = process {
            if matches!(command, SpeechEffect::Start { .. }) {
                process.retry();
            }
            process
                .send_capture(
                    command,
                    prompt,
                    sample.map(|(sample, _)| sample.language.as_str()),
                    &[],
                    playback.map(|(played, _)| played.name.as_str()),
                )
                .inspect_err(|error| tracing::warn!(%error, "speech test failed"))
                .ok()?;
        }
        Some(playback.map_or(Duration::ZERO, |(_, duration)| *duration))
    }

    pub(crate) fn remember_run(&mut self, page: &TestSpeech, reply: &SpeechReply) {
        if let SpeechInput::Transcript { session, .. } | SpeechInput::Failed { session, .. } = reply.input
            && page.session() == Some(session)
        {
            self.run = reply.run.clone().map(|run| (session, run));
        }
    }

    pub(crate) fn prepare(&mut self, page: Option<&TestSpeech>) {
        if page.is_some() && self.samples.is_none() {
            self.load(None);
        }
        if page.is_none_or(|page| page.result.is_none()) {
            self.trial = None;
            if page.is_none_or(|page| page.session().is_none()) {
                self.run = None;
            }
        }
    }

    pub(crate) fn judge(
        &self,
        context: &impl tehuti_core::SpeechContext,
        page: &TestSpeech,
        input: &SpeechInput,
    ) -> SpeechTrial {
        let run = self.run.as_ref().and_then(|(session, run)| {
            matches!(input, SpeechInput::Transcript {session: heard, ..} | SpeechInput::Failed {session: heard, ..} if heard == session).then(|| run.clone())
        });
        let reply = SpeechReply {
            input: input.clone(),
            run,
        };
        SpeechTrial::new(context, self.selected(page).map(|(sample, _)| sample), &reply)
    }

    pub(crate) fn screen(&self, page: &TestSpeech, talk: String) -> SpeechScreen {
        SpeechScreen {
            selected: page.selected,
            talk,
            guide: page.guide,
            busy: page.session().is_some(),
            interim: page.interim.clone(),
            expected: self
                .selected(page)
                .map_or_else(String::new, |(sample, _)| sample.text.clone()),
            trial: self.trial.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpeechScreen {
    pub selected: usize,
    pub talk: String,
    pub guide: Option<tehuti_core::dispatch::GuideStep>,
    pub busy: bool,
    pub interim: String,
    pub expected: String,
    pub trial: Option<SpeechTrial>,
}

impl SpeechTrial {
    #[must_use]
    pub(crate) fn action_label(&self) -> String {
        match &self.preview {
            SpeechPreview::Runs(command) => command.label.clone(),
            SpeechPreview::Plugin(name) => format!("Plugin · {name}"),
            SpeechPreview::Types => "Type text".into(),
            SpeechPreview::Nothing => "Nothing".into(),
        }
    }

    #[must_use]
    pub(crate) fn time_label(&self) -> String {
        self.run
            .as_ref()
            .map_or_else(|| "-".into(), |run| format!("{} ms", run.decode_ms))
    }
}
