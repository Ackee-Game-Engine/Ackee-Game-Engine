"""Writes the starter templates' graph projects (Phase 91a): samples/starter_*_graph/graphs.

Each graph follows its Rust component (samples/starter_*_rust/src/lib.rs) operation for
operation, so the C++, Rust and graph versions of a template compute the same floats and play a
replay to the same report (the `starter_*` rows of samples/parity.toml check it). Run it after
changing a template's Rust:

    python tools/starter/generate_graphs.py [template ...]

One module per template (`graphs_fps.py` and the rest); `graphlib.py` is the writer.
"""

from __future__ import annotations

import sys

import graphs_fps
import graphs_survival
import graphs_third_person
import graphs_top_down
from common import out

TEMPLATES = {
    "fps": graphs_fps.ALL,
    "third_person": graphs_third_person.ALL,
    "top_down": graphs_top_down.ALL,
    "survival": graphs_survival.ALL,
}


if __name__ == "__main__":
    for template in sys.argv[1:] or list(TEMPLATES):
        for make in TEMPLATES[template]:
            make()
        print(f"wrote {out(template)}")
