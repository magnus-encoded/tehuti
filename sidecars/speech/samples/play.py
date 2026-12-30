import sys
import time
import wave


def play(path, output):
    with wave.open(path, "rb") as clip:
        if (clip.getframerate(), clip.getnchannels(), clip.getsampwidth()) != (16000, 1, 2):
            raise ValueError("expected 16 kHz mono 16-bit PCM")
        started = time.monotonic()
        while frames := clip.readframes(320):
            due = started + clip.tell() / clip.getframerate()
            time.sleep(max(0, due - time.monotonic()))
            output.write(frames)
            output.flush()


if __name__ == "__main__":
    play(sys.argv[1], sys.stdout.buffer)
