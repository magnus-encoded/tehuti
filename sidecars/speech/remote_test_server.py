import argparse
import json
import signal
import socketserver
import time

import device
import speech
import tinyasr


MAX_REQUEST = 1 + speech.MAX_LINE + 1 + speech.MAX_AUDIO_SECONDS * 32000
MODES = ("real", "refuse", "busy", "late", "cut-short", "oversized")
LATE_SECONDS = speech.REMOTE_FINAL_SECONDS + 1


def local_decoder(language):
    choice = speech.select_engine()
    if isinstance(choice.model, tinyasr.Model) and language in tinyasr.NORDIC.split("-"):
        choice.model.preload(background=False)
    return speech.Speech(choice.model, remotes=dict, recorder=None, compute_type=choice.compute_type)


class Request(socketserver.StreamRequestHandler):
    def handle(self):
        self.connection.settimeout(speech.REMOTE_FINAL_SECONDS)
        try:
            data = self.rfile.read(MAX_REQUEST + 1)
            answer = self.server.answer(data)
        except Exception as error:
            answer = json.dumps({"error": str(error)}).encode()
        try:
            self.wfile.write(answer)
        except (BrokenPipeError, ConnectionResetError):
            pass


class RemoteServer(socketserver.ThreadingUnixStreamServer):
    daemon_threads = True

    def __init__(self, path, *, mode="real", language=speech.DEFAULT_LANGUAGE,
                 decoder=None, delay=LATE_SECONDS):
        self.mode = mode
        self.language = language
        if mode == "real" and decoder is None:
            decoder = local_decoder(language)
        self.decoder = decoder
        self.delay = delay
        super().__init__(str(path), Request)

    def server_activate(self):
        if self.mode != "refuse":
            super().server_activate()

    def answer(self, data):
        kind, prompt_and_audio = data[:1], data[1:]
        prompt, separator, audio = prompt_and_audio.partition(b"\0")
        if kind not in (b"G", b"J") or not separator or len(prompt) > speech.MAX_LINE:
            raise ValueError("invalid request")
        if len(audio) > speech.MAX_AUDIO_SECONDS * 32000 or len(audio) % 2:
            raise ValueError("invalid audio")
        if self.mode == "busy":
            return b'{"busy":true}'
        if self.mode == "cut-short":
            return b'{"text":"incomplete'
        if self.mode == "oversized":
            return b'{"text":"' + b'x' * speech.MAX_REMOTE_REPLY + b'"}'
        if self.mode == "late":
            time.sleep(self.delay)
            return b'{"text":"late reply"}'
        take = speech.Take(0, prompt.decode("utf-8"), self.language)
        text = self.decoder.transcribe_take(take, audio, final=kind == b"G")
        return json.dumps({"text": text}).encode()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--socket", required=True)
    parser.add_argument("--language", default=speech.DEFAULT_LANGUAGE)
    parser.add_argument("--mode", choices=MODES, default="real")
    parser.add_argument("--delay", type=float, default=LATE_SECONDS)
    options = parser.parse_args()
    if options.mode == "real":
        device.reexec_with_cuda_libraries()
    with RemoteServer(options.socket, mode=options.mode, language=options.language,
                      delay=options.delay) as server:
        print('{"ready":true}', flush=True)
        if options.mode == "refuse":
            signal.pause()
        else:
            server.serve_forever()


if __name__ == "__main__":
    main()
