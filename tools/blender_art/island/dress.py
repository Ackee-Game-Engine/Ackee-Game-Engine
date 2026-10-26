"""Stands the island's Blender art on its ground and writes it into the scene.

    python tools/blender_art/island/dress.py

Rewrites the part of `samples/terrain_assets/level.ron` between the two "Dressing" marker lines:
the jetty, the driftwood, rocks on the beach and over the hills, cliffs on the cap's steep slopes,
and the lighthouse with its keeper's ruined cottage at the top. Positions come from `ground.py`
(the terrain generator's own arithmetic) and a hash, so running it again writes the same text.

Gameplay is left alone, on purpose. The walk the parity run replays, the long walk inland the
engine's test makes, and the slope the boulders roll down are kept clear of anything solid, so
the reports of both languages are the ones the island gave before it was dressed; the dressing's
entities have no names, so they are not in the report either. What is solid elsewhere has a
collider from its own mesh: a convex hull for a rock, the triangles for the jetty, the tower and
the ruin.
"""

from __future__ import annotations

import math
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent / "villa"))

import ground  # noqa: E402
import lib  # noqa: E402

LEVEL = HERE.parents[2] / "samples" / "terrain_assets" / "level.ron"
BEGIN = "        // ----- Dressing (written by tools/blender_art/island/dress.py; edits are lost) -----"
END = "        // ----- End of the dressing -----"

# Kept clear of anything solid (x0, x1, z0, z1): the parity replay's walk and the boulders'
# slope above the beach, and the line the long walk inland takes to the cap.
CLEAR = [(-90.0, 90.0, 740.0, 960.0), (-30.0, 30.0, 150.0, 960.0)]


def clear(x: float, z: float, margin: float) -> bool:
    return not any(x0 - margin < x < x1 + margin and z0 - margin < z < z1 + margin
                   for (x0, x1, z0, z1) in CLEAR)


def num(v: float) -> str:
    text = f"{v:.3f}".rstrip("0").rstrip(".")
    if text in ("-0", ""):
        text = "0"
    return text if "." in text else text + ".0"


def vec(x: float, y: float, z: float) -> str:
    return f"({num(x)}, {num(y)}, {num(z)})"


def entity(model: str, material: str, pos: tuple[float, float, float], yaw: float,
           scale: float = 1.0, collider: str | None = None) -> str:
    fields = [
        f"transform: (translation: {vec(*pos)}, rotation: (0.0, {num(yaw)}, 0.0)"
        + (f", scale: {vec(scale, scale, scale)})" if abs(scale - 1.0) > 1e-6 else ")"),
        f'mesh: Some(Gltf("models/{model}.glb"))',
        f'material: Some((asset: Some("materials/{material}.material.ron")))',
    ]
    if collider == "hull":
        fields.append(f'collider: Some((shape: ConvexHull(mesh: "models/{model}.glb")))')
    elif collider == "mesh":
        fields.append(f'collider: Some((shape: TriMesh(mesh: "models/{model}.glb")))')
    return "        (" + ", ".join(fields) + "),"


def downhill_yaw(x: float, z: float) -> float:
    """The yaw (degrees, the engine's: anticlockwise from above, 0 facing +Z) that turns a
    model's +Z to face down the slope."""
    gx, gz = ground.gradient_at(x, z)
    return math.degrees(math.atan2(-gx, -gz))


def jetty(lines: list[str]) -> None:
    # West along the beach from the walk, where the sand runs into the water: the shore end on
    # the dry sand, the deck a metre and a half over the sea, running straight down the slope.
    x = -150.0
    z = next(z / 2 for z in range(1600, 2000) if ground.height_at(x, z / 2) < 12.9)
    yaw = downhill_yaw(x, z + 20.0)
    lines.append("        // The jetty, off the beach west of the walk.")
    lines.append(entity("jetty", "wood", (x, 13.55, z), yaw, collider="mesh"))


def driftwood(lines: list[str]) -> None:
    # On the sand by the waterline, where the sea leaves it; no colliders (the walker steps
    # over a log, and a boulder rolling into one would change the run).
    lines.append("        // Driftwood along the tide line.")
    for k, (x, variant) in enumerate([(14.0, 0), (-21.0, 1), (38.0, 1), (-63.0, 0), (72.0, 0),
                                      (-118.0, 1)]):
        z = next(z / 4 for z in range(3200, 4000) if ground.height_at(x, z / 4) < 12.4)
        z -= 1.5 + 2.0 * lib.hash01(601, k)
        y = ground.ground_min(x, z, 1.2) - 0.12
        yaw = 360.0 * lib.hash01(603, k)
        lines.append(entity(f"driftwood_{variant}", "wood", (x, y, z), yaw))


def rocks(lines: list[str]) -> None:
    """Rocks over the island: on a jittered 70 m lattice, kept where the ground suits them
    (sand at the shore, the hills, the dirt of the slopes), clear of the walks."""
    lines.append("        // Rocks on the beaches and over the hills.")
    models = ["rock_a", "rock_b", "rock_c", "rock_flat"]
    count = 0
    for gz in range(-11, 12):
        for gx in range(-11, 12):
            h = lib.hash01(611, gx, gz)
            if h > 0.08:
                continue
            x = gx * 70.0 + 50.0 * (lib.hash01(613, gx, gz) - 0.5)
            z = gz * 70.0 + 50.0 * (lib.hash01(617, gx, gz) - 0.5)
            height = ground.height_at(x, z)
            if height < ground.SEA_LEVEL + 0.4 or ground.slope_at(x, z) > 30.0:
                continue
            if not clear(x, z, 6.0):
                continue
            model = models[int(lib.hash01(619, gx, gz) * 4) % 4]
            scale = 0.7 + 0.9 * lib.hash01(623, gx, gz)
            y = ground.ground_min(x, z, 1.4 * scale) - 0.25 * scale
            yaw = 360.0 * lib.hash01(627, gx, gz)
            lines.append(entity(model, "rock", (x, y, z), yaw, scale, "hull"))
            count += 1
            # A smaller stone or two beside the bigger ones.
            if scale > 1.1:
                for j in range(2):
                    a = math.tau * lib.hash01(631, gx, gz, j)
                    sx, sz = x + 3.2 * scale * math.cos(a), z + 3.2 * scale * math.sin(a)
                    if not clear(sx, sz, 4.0) or ground.height_at(sx, sz) < ground.SEA_LEVEL + 0.4:
                        continue
                    s2 = 0.45 + 0.3 * lib.hash01(637, gx, gz, j)
                    sy = ground.ground_min(sx, sz, 1.0 * s2) - 0.2 * s2
                    lines.append(entity("rock_b", "rock", (sx, sy, sz), 360.0 * lib.hash01(641, gx, gz, j),
                                        s2, "hull"))
                    count += 1
    print(f"{count} rocks")


def cliffs(lines: list[str]) -> list[tuple[float, float]]:
    """Cliffs where the cap's slopes are steepest: the steepest point of each 60 m cell above
    sixty metres, at least 45 m from the last, set into the slope along its contour."""
    lines.append("        // Cliffs set into the cap's steep slopes.")
    placed: list[tuple[float, float]] = []
    candidates = []
    for gz in range(-10, 11):
        for gx in range(-10, 11):
            best = None
            for k in range(9):
                x = gx * 60.0 + 20.0 * (k % 3 - 1)
                z = gz * 60.0 + 20.0 * (k // 3 - 1)
                s = ground.slope_at(x, z)
                if ground.height_at(x, z) > 45.0 and s > 24.0 and (best is None or s > best[0]):
                    best = (s, x, z)
            if best is not None and clear(best[1], best[2], 12.0):
                candidates.append(best)
    candidates.sort(key=lambda c: (-c[0], c[1], c[2]))
    for k, (_, x, z) in enumerate(candidates):
        if any(math.hypot(x - px, z - pz) < 45.0 for (px, pz) in placed):
            continue
        model = "cliff_a" if len(placed) % 2 == 0 else "cliff_b"
        scale = 0.9 + 0.5 * lib.hash01(651, len(placed))
        # The cliff's long side (its X) along the contour: its +Z faces down the slope.
        yaw = downhill_yaw(x, z)
        y = ground.ground_min(x, z, 6.0 * scale) - 2.5 * scale
        lines.append(entity(model, "rock", (x, y, z), yaw, scale, "hull"))
        placed.append((x, z))
        if len(placed) >= 14:
            break
    print(f"{len(placed)} cliffs")
    return placed


def lighthouse(lines: list[str]) -> None:
    """The lighthouse on the cap's highest flat ground east of the walk's line, its door
    facing south; the cottage's ruin beside it."""
    best = None
    for gz in range(-12, 13):
        for gx in range(-12, 13):
            x, z = 40.0 + gx * 5.0, gz * 5.0
            if ground.slope_at(x, z) > 14.0:
                continue
            h = ground.ground_min(x, z, 3.0)
            if best is None or h > best[0]:
                best = (h, x, z)
    h, x, z = best
    lines.append("        // The lighthouse on the cap, and its keeper's cottage, roofless.")
    pos = (x, h - 1.2, z)
    for part, mat in (("lighthouse_tower", "whitewash"), ("lighthouse_iron", "iron"),
                      ("lighthouse_glass", "glass")):
        lines.append(entity(part, mat, pos, 0.0, collider="mesh" if part == "lighthouse_tower" else None))
    rx, rz = x - 4.0, z + 12.0
    lines.append(entity("ruin", "masonry", (rx, ground.ground_min(rx, rz, 4.5) - 0.3, rz), 8.0,
                        collider="mesh"))
    print(f"lighthouse at ({x:.1f}, {h:.1f}, {z:.1f})")


def main() -> None:
    lines = [BEGIN]
    jetty(lines)
    driftwood(lines)
    rocks(lines)
    cliffs(lines)
    lighthouse(lines)
    lines.append(END)
    text = LEVEL.read_text(encoding="utf-8")
    if BEGIN in text:
        head, rest = text.split(BEGIN, 1)
        _, tail = rest.split(END + "\n", 1)
    else:
        marker = "    ],\n)"
        head, tail = text.rsplit(marker, 1)
        tail = marker + tail
        head += "\n"
    LEVEL.write_text(head + "\n".join(lines) + "\n" + tail, encoding="utf-8", newline="\n")
    print(f"wrote {len(lines) - 2} lines of dressing into {LEVEL}")


if __name__ == "__main__":
    main()
