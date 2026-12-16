"""Builds noisy dictation clips for comparing the energy rules with Silero VAD.

    python3 scripts/vad-clips.py <output folder> [seed]

Speech comes from the voices that macOS `say` has. The noise is made here, from a seed (7
unless given): a fan, traffic, mains hum, typing and a cafe of voices talking over each other,
each at 15 dB and 5 dB below the speech. There are also quiet speech clips and clips of noise
alone. Writes 16 kHz mono PCM16 WAVs and manifest.json, which the opt-in test
`VoiceActivityMeasurementTests` in Packages/FairspokenSpeech reads. Needs numpy.
"""
import json
import os
import subprocess
import sys
import tempfile
import wave

import numpy as np

OUT = sys.argv[1]
os.makedirs(OUT, exist_ok=True)
RATE = 16000
rng = np.random.default_rng(int(sys.argv[2]) if len(sys.argv) > 2 else 7)


def say(text, voice):
    with tempfile.TemporaryDirectory() as d:
        path = os.path.join(d, "s.wav")
        subprocess.run(["/usr/bin/say", "-v", voice, "--file-format=WAVE", "--data-format=LEI16@16000", "-o", path, text], check=True)
        with wave.open(path) as w:
            data = np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float32) / 32768
    # Trim the synthesiser's own leading and trailing silence so pauses are ours.
    idx = np.nonzero(np.abs(data) > 0.003)[0]
    return data[idx[0]: idx[-1] + 1] if len(idx) else data


def write(name, x):
    x = np.clip(x, -1, 1)
    with wave.open(os.path.join(OUT, name), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes((x * 32767).astype(np.int16).tobytes())


def coloured(n, exponent):
    """Noise with power falling as 1/f^exponent (0 white, 1 pink, 2 brown)."""
    spectrum = rng.normal(size=n // 2 + 1) + 1j * rng.normal(size=n // 2 + 1)
    f = np.fft.rfftfreq(n, 1 / RATE)
    f[0] = f[1]
    spectrum /= f ** (exponent / 2)
    x = np.fft.irfft(spectrum, n)
    return x / np.sqrt(np.mean(x ** 2))


def hum(n):
    t = np.arange(n) / RATE
    x = sum(np.sin(2 * np.pi * 50 * k * t + rng.uniform(0, 6.28)) / k for k in range(1, 8))
    x = x + 0.3 * coloured(n, 0)
    return x / np.sqrt(np.mean(x ** 2))


def keyboard(n):
    x = 0.05 * coloured(n, 1)
    pos = 0
    while pos < n - 800:
        pos += int(rng.uniform(0.08, 0.35) * RATE)
        if pos >= n - 800:
            break
        click = rng.normal(size=600) * np.exp(-np.arange(600) / 60)
        x[pos:pos + 600] += click * rng.uniform(0.6, 1.0)
    return x / np.sqrt(np.mean(x ** 2))


BABBLE_LINES = [
    "We should get the coffee machine fixed before Friday, it has been broken all week.",
    "Did you see the match last night, the second half was something else entirely.",
    "I will call the bank again tomorrow and ask about the mortgage letter.",
    "The kids have a half day on Wednesday so I need to leave early.",
]


def babble(n):
    """A cafe: four voices talking over each other, reversed so no words can be understood."""
    voices = ["Karen", "Rishi", "Tessa", "Samantha"]
    x = np.zeros(n, dtype=np.float32)
    for v, line in zip(voices, BABBLE_LINES):
        s = say(line + " " + line, v)[::-1]
        reps = int(np.ceil(n / len(s))) + 1
        s = np.tile(s, reps)
        start = int(rng.uniform(0, len(s) - n))
        x += s[start:start + n]
    x += 0.2 * coloured(n, 1)
    return x / np.sqrt(np.mean(x ** 2))


NOISES = {"fan": lambda n: coloured(n, 1), "traffic": lambda n: coloured(n, 2), "hum": hum,
          "keyboard": keyboard, "cafe": babble}

SCRIPTS = {
    "short": ["Please book a follow up appointment in two weeks."],
    "medium": ["The patient reports mild shortness of breath on exertion.",
               "No chest pain.",
               "Blood pressure today was one thirty two over eighty four."],
    "long": ["Dear Doctor Byrne, thank you for seeing this gentleman in your clinic.",
             "He is a fifty eight year old man with a three month history of lower back pain.",
             "It is worse in the morning and eases as the day goes on.",
             "He has tried paracetamol and ibuprofen with limited benefit.",
             "There is no weakness, numbness or change in bladder or bowel habit.",
             "I would be grateful for your opinion on further imaging."],
}
VOICES = {"short": "Daniel", "medium": "Moira", "long": "Samantha"}


def compose(name):
    parts, regions, text = [], [], []
    lead = np.zeros(int(1.2 * RATE), dtype=np.float32)
    parts.append(lead)
    pos = len(lead)
    for i, sentence in enumerate(SCRIPTS[name]):
        s = say(sentence, VOICES[name])
        regions.append([pos, pos + len(s)])
        parts.append(s)
        pos += len(s)
        text.append(sentence)
        if i < len(SCRIPTS[name]) - 1:
            gap = np.zeros(int(rng.uniform(0.35, 0.7) * RATE), dtype=np.float32)
            parts.append(gap)
            pos += len(gap)
    parts.append(np.zeros(int(1.5 * RATE), dtype=np.float32))
    return np.concatenate(parts), regions, " ".join(text)


manifest = []
speech = {name: compose(name) for name in SCRIPTS}
for name, (clean, regions, text) in speech.items():
    active = np.concatenate([clean[a:b] for a, b in regions])
    speech_rms = np.sqrt(np.mean(active ** 2))
    write(f"{name}-clean.wav", clean)
    for noise_name, make in NOISES.items():
        for snr in (15, 5):
            noise = make(len(clean)) * speech_rms / (10 ** (snr / 20))
            clip = f"{name}-{noise_name}-{snr}dB.wav"
            write(clip, clean + noise)
            manifest.append({"file": clip, "clean": f"{name}-clean.wav", "text": text, "speech": regions,
                             "noise": noise_name, "snr": snr})
    # Quiet speech (a soft voice far from the microphone) in a quiet room.
    for level in (38, 48):
        quiet = clean * (10 ** (-level / 20)) / speech_rms
        quiet += coloured(len(clean), 1) * 10 ** (-66 / 20)
        write(f"{name}-quiet-{level}dBFS.wav", quiet)
        manifest.append({"file": f"{name}-quiet-{level}dBFS.wav", "clean": f"{name}-clean.wav", "text": text, "speech": regions,
                         "noise": f"quiet room, speech at -{level} dBFS", "snr": None})

# Noise alone, at the level of the 15 dB and 5 dB mixes of the medium clip.
_, regions, _ = speech["medium"]
active = np.concatenate([speech["medium"][0][a:b] for a, b in regions])
speech_rms = np.sqrt(np.mean(active ** 2))
for noise_name, make in NOISES.items():
    for snr in (15, 5):
        noise = make(4 * RATE) * speech_rms / (10 ** (snr / 20))
        clip = f"noise-only-{noise_name}-{snr}dB.wav"
        write(clip, noise)
        manifest.append({"file": clip, "clean": None, "text": "", "speech": [], "noise": noise_name, "snr": snr})

with open(os.path.join(OUT, "manifest.json"), "w") as f:
    json.dump(manifest, f, indent=1)
print(len(manifest), "clips")
