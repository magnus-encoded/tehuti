# Speech samples

[samples.json](samples.json) lists the 16 kHz mono PCM recordings, reference
transcripts and expected results. Each name identifies one WAV file.

| Recordings | Source | Licence |
| --- | --- | --- |
| English commands, including the three `-noisy` versions | Piper `en_US-ljspeech-medium`, trained on [LJ Speech](https://keithito.com/LJ-Speech-Dataset/). The noisy versions add white noise. | Public domain (LJ Speech) |
| `en-word-stop-0`, `en-word-yes-0`, `en-word-no-0`, `room-00`, `room-07`, `room-13` | Pete Warden, [Speech Commands v0.02](https://arxiv.org/abs/1804.03209), test set | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |
| `en-sentence-0`, `no-sentence-0`, `no-sentence-1`, `no-sentence-5` | Conneau et al., [FLEURS](https://arxiv.org/abs/2205.12446), English and Norwegian test sets | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |
| `silence`, `noise` | Generated digital silence and noise | [Repository licence for sidecars](../../../LICENSE) (MPL-2.0) |
