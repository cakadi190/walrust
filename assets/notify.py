"""Makes Walrust's own sounds: notify.wav for a new message, ring.wav for a call, which is
played over and over, and sent.wav for what was sent."""

import math
import struct
import wave
from pathlib import Path

RATE = 22_050


def note(t, pitch, fade):
    """A struck bar with a hard edge: its higher parts make it hard to overlook."""
    if t < 0:
        return 0.0
    attack = min(1.0, t / 0.003)
    body = math.sin(2 * math.pi * pitch * t)
    edge = math.sin(2 * math.pi * pitch * 2 * t) * 0.45
    shine = math.sin(2 * math.pi * pitch * 3 * t) * 0.3
    return attack * (body + edge + shine) * math.exp(-t * fade)


def save(name, length, notes, loudest):
    """`notes` are when each starts, its pitch in Hz and how fast it dies away."""
    count = int(RATE * length)
    values = []
    for i in range(count):
        t = i / RATE
        value = sum(note(t - start, pitch, fade) for start, pitch, fade in notes)
        # No click where it ends.
        values.append(value * min(1.0, (count - i) / (RATE * 0.02)))
    scale = loudest / max(abs(v) for v in values) * 32767
    with wave.open(str(Path(__file__).with_name(name)), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(RATE)
        out.writeframes(struct.pack(f"<{count}h", *(round(v * scale) for v in values)))


def main():
    # Three sharp notes that jump up.
    save("notify.wav", 0.6, [(0.0, 987.77, 11), (0.09, 1318.51, 11), (0.18, 1975.53, 8)], 0.95)
    # Two bursts of a trill like a telephone, then a pause before it starts again.
    trill = [
        (burst + step * 0.07, (1318.51, 1760.0)[step % 2], 14)
        for burst in (0.0, 0.9)
        for step in range(9)
    ]
    save("ring.wav", 2.8, trill, 0.95)
    # One short step up, quieter than what comes in.
    save("sent.wav", 0.18, [(0.0, 880.0, 30), (0.05, 1318.51, 30)], 0.4)


if __name__ == "__main__":
    main()
