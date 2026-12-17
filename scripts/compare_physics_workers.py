"""Compare active stack timings across worker pools using a release build."""

import argparse
from pathlib import Path
import re
from statistics import median
import subprocess


def measure(binary, side, frames, workers):
    command = [binary, str(side), str(frames), "--active"]
    if workers is not None:
        command.extend(["--workers", str(workers)])
    output = subprocess.check_output(command, encoding="utf-8")

    def field(pattern):
        match = re.search(pattern, output, re.MULTILINE)
        if not match:
            raise ValueError(f"Missing profile field {pattern!r} in\n{output}")
        return match[1]

    return (
        float(field(r"^Medyan fizik adımı: ([\d.]+) ms")),
        float(field(r"^Fizik adımı: p95 ([\d.]+) ms")),
        field(r"^Son durum hash: ([0-9a-f]{16})$"),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/release/wide_scene_profile"))
    parser.add_argument("--side", type=int, default=20)
    parser.add_argument("--frames", type=int, default=180)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--workers", type=int, nargs="+", default=[4, 8])
    args = parser.parse_args()
    if min(args.side, args.frames, args.rounds, *args.workers) < 1:
        parser.error("All counts must be positive")
    if len(set(args.workers)) != len(args.workers):
        parser.error("Worker counts must be distinct")

    pools = [None, *args.workers]
    samples = {pool: [] for pool in pools}
    expected = None
    for index in range(args.rounds):
        start = index % len(pools)
        for pool in pools[start:] + pools[:start]:
            mid, p95, digest = measure(args.binary, args.side, args.frames, pool)
            if expected is None:
                expected = digest
            elif digest != expected:
                raise SystemExit(
                    f"Round {index + 1}, workers={pool or 'default'}: "
                    f"expected hash {expected}, got {digest}"
                )
            samples[pool].append((mid, p95))

    print(f"Common hash {expected} | {args.rounds} rounds | {args.frames} steps per run")
    print("Workers    Median (ms)    P95 (ms)")
    for pool, runs in samples.items():
        mids, tails = zip(*runs)
        print(f"{pool or 'default'!s:>7}    {median(mids):11.3f}    {median(tails):8.3f}")


if __name__ == "__main__":
    main()
