"""Compare block-by-block matching results across a reproducible range of seeds."""

import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

READER = Path(__file__).resolve().parents[1] / "python/tests/test_matching_vectors.py"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="path to the built hyperghost CLI")
    parser.add_argument("--seed", type=int, default=0, help="first unsigned 64-bit seed")
    parser.add_argument("--count", type=int, default=10, help="number of consecutive seeds")
    args = parser.parse_args()
    if args.count < 1 or args.seed < 0 or args.seed + args.count > 2**64:
        parser.error("use a positive count and seeds in the unsigned 64-bit range")
    total = 0
    with tempfile.TemporaryDirectory() as temp:
        vectors = Path(temp) / "cases.json"
        trace = Path(temp) / "python.json"
        for seed in range(args.seed, args.seed + args.count):
            command = [str(args.binary.resolve()), "matching", "--seed", str(seed)]
            try:
                with vectors.open("wb") as out:
                    subprocess.run(command + ["--vectors"], stdout=out, check=True)
                with trace.open("wb") as out:
                    subprocess.run([sys.executable, "-I", "-S", READER, "--trace", "--input", vectors],
                                   stdout=out, check=True)
                check = subprocess.run(command + ["--verify-trace", trace], stdout=subprocess.PIPE)
                if check.returncode not in (0, 1):
                    raise ValueError("native trace verification failed")
                report = json.loads(check.stdout)
                if check.returncode:
                    print(json.dumps(report))
                    return 1
                if report["source"] != f"seed-{seed}" or report["matched"] != 64:
                    raise ValueError("incomplete comparison")
                total += report["matched"]
            except (OSError, subprocess.CalledProcessError, ValueError, KeyError) as exc:
                print(f"seed {seed} failed: {exc}", file=sys.stderr)
                return 2
    print(json.dumps({"first_seed": args.seed, "seeds": args.count, "matched": total}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
