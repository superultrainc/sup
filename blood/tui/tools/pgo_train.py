#!/usr/bin/env python3
"""The training run for a profile-guided build: every cellshot scenario over the demo data.

    python3 -I pgo_train.py BINARY RAW_DIR

Each run quits by key, since only a normal exit writes its profile. Demo data only.
"""
import os, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import cellshot

QUIT = [("x%d" % i, cellshot.ESC) for i in range(3)] + [("q%d" % i, "q") for i in range(3)]


def main():
    binary, raw = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    for name, steps in cellshot.SCENARIOS.items():
        env = {"LLVM_PROFILE_FILE": raw + "/" + name + "-%p.profraw"}
        cellshot.run(binary, 130, 44, steps + QUIT, env)
    print("%d profiles" % len([f for f in os.listdir(raw) if f.endswith(".profraw")]))


if __name__ == "__main__":
    main()
