"""Compare active stack timings across worker pools and optional release builds."""

import argparse
from pathlib import Path
import re
from statistics import median
import subprocess
from typing import NamedTuple, Tuple


class Sample(NamedTuple):
    mid: float
    p95: float
    solver: float
    order: float
    digest: str
    events: int
    stages: Tuple[Tuple[float, ...], ...]
    islands: Tuple[Tuple[float, ...], ...]


def parse_islands(output):
    # Older builds only print the overall stage table.
    if not re.search(r"^Ada (?:En yavaş|Kalan) ", output, re.MULTILINE):
        return ()
    rows = []
    for label in ("En yavaş", "Kalan"):
        matches = re.findall(rf"^Ada {label} +(.+)$", output, re.MULTILINE)
        if len(matches) != 1 or len(matches[0].split()) != 4:
            raise ValueError(f"Expected one {label!r} island row with four timings")
        rows.append(tuple(map(float, matches[0].split())))
    return tuple(rows)


def parse_stages(output, frames):
    slow = (frames + 19) // 20
    rows = []
    for label, count in (("En yavaş", slow), ("Kalan", frames - slow)):
        matches = re.findall(rf"^{label} +(.+)$", output, re.MULTILINE)
        if len(matches) != 1:
            raise ValueError(f"Expected one {label!r} stage row, found {len(matches)}")
        fields = matches[0].split()
        if len(fields) != 7 or fields[0] != str(count):
            raise ValueError(f"Expected {count} steps and six timings for {label}: {matches[0]}")
        rows.append(tuple(map(float, fields[1:])))
    return tuple(rows)


def report_stages(samples, pools, paired):
    print("Stage times (ms), median of round means for the slowest 5% and remaining steps")
    if paired:
        print("Delta = median of paired differences (current minus baseline)")
    report_table(samples, pools, "stages",
                 ("Total", "Broadphase", "Narrowphase", "Solver", "Integration", "Other"))
    if any(run.islands for runs in samples.values() for run in runs):
        print("Solver wall time (ms) for builds with island timings")
        report_table(samples, pools, "islands", ("Build islands", "Solve", "Write-back", "Other"))


def report_table(samples, pools, field, columns):
    print("Workers     Build    Group" + "".join(f"{name:>14}" for name in columns))

    def row(pool, label, group, values):
        metrics = map(median, zip(*values))
        print(f"{pool or 'default'!s:>7}  {label:>8}  {group:>7}  "
              + "  ".join(f"{value:12.4f}" for value in metrics))

    for pool in pools:
        for index, group in enumerate(("slowest", "rest")):
            builds = {}
            for label in ("baseline", "current"):
                runs = samples.get((pool, label), [])
                groups = [getattr(run, field) for run in runs]
                if not any(groups):
                    continue
                if not all(groups):
                    raise ValueError(f"Inconsistent {field} reporting from {label}")
                builds[label] = [values[index] for values in groups]
                row(pool, label, group, builds[label])
            if len(builds) == 2:
                current, baseline = builds["current"], builds["baseline"]
                changes = [tuple(round(c - b, 3) for c, b in zip(new, old))
                           for new, old in zip(current, baseline)]
                row(pool, "delta", group, changes)


def measure(binary, side, frames, workers, persisting, slow_steps=False):
    command = [binary, str(side), str(frames), "--active"]
    if workers is not None:
        command.extend(["--workers", str(workers)])
    if persisting:
        command.append("--persisting")
    output = subprocess.check_output(command, encoding="utf-8")

    def field(pattern):
        match = re.search(pattern, output, re.MULTILINE)
        if not match:
            raise ValueError(f"Missing profile field {pattern!r} in\n{output}")
        return match[1]

    pools = re.findall(r"^Fizik havuzu: (.*)$", output, re.MULTILINE)
    expected = [] if workers is None else [f"{workers} iş parçacığı"]
    if pools != expected:
        raise ValueError(
            f"Unexpected worker pool from {binary}: expected {workers or 'default'}, "
            f"got {pools or 'default'}"
        )

    mode = field(r"^Sürekli temas bildirimi: (true|false) ")
    if (mode == "true") != persisting:
        raise ValueError(f"Unexpected contact reporting mode from {binary}: {mode}")
    return Sample(
        float(field(r"^Medyan fizik adımı: ([\d.]+) ms")),
        float(field(r"^Fizik adımı: p95 ([\d.]+) ms")),
        float(field(r"^Çözücü ([\d.]+) ms")),
        float(field(r"^Ada süreleri toplamı: sıralama ([\d.]+) ms")),
        field(r"^Son durum hash: ([0-9a-f]{16})$"),
        int(field(r"toplam çarpışma olayı: (\d+)$")),
        parse_stages(output, frames) if slow_steps else (),
        parse_islands(output) if slow_steps else (),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/release/wide_scene_profile"))
    parser.add_argument("--baseline", type=Path, help="Alternate this build with --binary")
    parser.add_argument("--persisting", action="store_true", help="Report ongoing contacts")
    parser.add_argument("--slow-steps", action="store_true",
                        help="Compare stage times for the slowest 5%% and remaining steps")
    parser.add_argument("--side", type=int, default=20)
    parser.add_argument("--frames", type=int, default=180)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--workers", type=int, nargs="*", default=[4, 8],
                        help="Additional pools after default. Leave empty for default only.")
    args = parser.parse_args()
    if min(args.side, args.frames, args.rounds, *args.workers) < 1:
        parser.error("All counts must be positive")
    if len(set(args.workers)) != len(args.workers):
        parser.error("Worker counts must be distinct")

    if args.slow_steps and args.frames < 20:
        parser.error("--slow-steps requires at least 20 measured frames")

    pools = [None, *args.workers]
    builds = [("current", args.binary)]
    if args.baseline:
        builds.insert(0, ("baseline", args.baseline))
    samples = {(pool, label): [] for pool in pools for label, _ in builds}
    expected = None
    for index in range(args.rounds):
        start = index % len(pools)
        for pool in pools[start:] + pools[:start]:
            for label, binary in builds:
                run = measure(binary, args.side, args.frames, pool, args.persisting, args.slow_steps)
                result = (run.digest, run.events)
                if expected is None:
                    expected = result
                elif result != expected:
                    raise SystemExit(
                        f"Round {index + 1}, {label}, workers={pool or 'default'}: "
                        f"expected hash and event count {expected}, got {result}"
                    )
                samples[pool, label].append(run)
        builds.reverse()

    digest, events = expected
    print(f"Common hash {digest} | {events} events | {args.rounds} rounds | {args.frames} steps per run")
    print("Workers     Build   Median (ms)   P95 (ms)   Solver (ms)   Island order sum (ms)")
    for (pool, label), runs in samples.items():
        metrics = [median(getattr(run, key) for run in runs)
                   for key in ("mid", "p95", "solver", "order")]
        print(f"{pool or 'default'!s:>7}  {label:>8}  "
              + "{:11.3f}  {:9.3f}  {:12.3f}  {:21.3f}".format(*metrics))

    if args.baseline:
        print("Paired step medians (current minus baseline, ms)")
        print("Workers   Median delta   Faster rounds   Deltas in round order")
        for pool in pools:
            pairs = zip(samples[pool, "baseline"], samples[pool, "current"])
            deltas = [round(new.mid - old.mid, 3) for old, new in pairs]
            faster = sum(delta < 0 for delta in deltas)
            rounds = " ".join(f"{delta:+.3f}" for delta in deltas)
            print(f"{pool or 'default'!s:>7}  {median(deltas):+13.4f}   "
                  f"{faster:>6}/{args.rounds:<7} {rounds}")

    if args.slow_steps:
        report_stages(samples, pools, args.baseline is not None)


if __name__ == "__main__":
    main()
