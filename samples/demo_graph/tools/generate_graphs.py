"""Writes the demo's four components as graphs (samples/demo_graph/graphs).

Each graph follows the Rust component in samples/demo_rust/src/lib.rs operation for operation,
so all three versions compute the same floats and the parity check can require identical
reports and screenshots. Run it after changing this file:

    python samples/demo_graph/tools/generate_graphs.py
"""

from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "graphs"


def literal(value):
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return repr(float(value))
    if isinstance(value, str):
        return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'
    if isinstance(value, (list, tuple)):
        return "[" + ", ".join(literal(v) for v in value) + "]"
    raise TypeError(value)


class Out:
    """A node's output pin."""

    def __init__(self, node, pin):
        self.node = node
        self.pin = pin


class Graph:
    def __init__(self, header):
        self.header = header
        self.variables = []
        self.nodes = []  # (id, key, pins, settings, comment)
        self.links = []  # ((from_id, pin), (to_id, pin))
        self.exec_nodes = []  # ids in execution order, for layout
        self.next_id = 1
        self.pure_of = {}  # pure node id -> consumer id

    # ----- variables -----
    def var(self, name, ty, default=None, flags=(), tooltip=None):
        parts = [f'name: "{name}"', f'type: "{ty}"']
        if default is not None:
            parts.append(f"default: Some({literal(default)})")
        if flags:
            parts.append("flags: [" + ", ".join(flags) + "]")
        if tooltip:
            parts.append(f"tooltip: Some({literal(tooltip)})")
        self.variables.append("(" + ", ".join(parts) + ")")

    # ----- nodes -----
    def node(self, key, inputs=None, settings=None, comment=None, pure=False):
        node_id = self.next_id
        self.next_id += 1
        pins = {}
        for pin, value in (inputs or {}).items():
            if isinstance(value, Out):
                self.links.append(((value.node, value.pin), (node_id, pin)))
                self.pure_of.setdefault(value.node, node_id)
            else:
                pins[pin] = value
        self.nodes.append((node_id, key, pins, settings or {}, comment))
        if not pure:
            self.exec_nodes.append(node_id)
        return node_id

    def pure(self, key, out="Result", **inputs):
        return Out(self.node(key, inputs, pure=True), out)

    def get(self, variable):
        return self.pure(f"self.get.{variable}", out="Value")

    def then(self, a, b, pin="then"):
        self.links.append(((a, pin), (b, "exec")))

    def chain(self, *ids):
        for a, b in zip(ids, ids[1:]):
            if a is not None and b is not None:
                self.then(a, b)

    # ----- output -----
    def layout(self):
        """Execution nodes left to right (a row per event), each with the tree of pure nodes
        feeding it placed below and to its left."""
        pure = {n[0] for n in self.nodes if n[0] not in self.exec_nodes}
        sources = {}
        for (a, _), (b, _) in self.links:
            if a in pure and a not in sources.get(b, []):
                sources.setdefault(b, []).append(a)

        pos = {}
        row_top = 0.0
        row_bottom = 0.0
        x = 0.0
        used = {}

        def place(node, cx, cy):
            for source in sources.get(node, []):
                if source in pos:
                    continue
                px = cx - 240.0
                slot = used.get(round(px / 240.0), 0)
                used[round(px / 240.0)] = slot + 1
                py = cy + 100.0 + slot * 70.0
                pos[source] = (px, py)
                place(source, px, py)

        for node_id in self.exec_nodes:
            key = next(n[1] for n in self.nodes if n[0] == node_id)
            if key.startswith("event.") and pos:
                row_top = row_bottom + 160.0
                x = 0.0
                used = {}
            pos[node_id] = (x, row_top)
            place(node_id, x, row_top)
            row_bottom = max([row_bottom] + [p[1] + 60.0 for p in pos.values()])
            x += 280.0
        for node_id, *_ in self.nodes:
            pos.setdefault(node_id, (0.0, row_bottom + 200.0))
        return pos

    def write(self, name):
        pos = self.layout()
        lines = []
        for comment in self.header:
            lines.append(f"// {comment}" if comment else "//")
        lines.append("(")
        lines.append("    version: 1,")
        lines.append("    kind: Component,")
        lines.append("    variables: [")
        lines.extend(f"        {v}," for v in self.variables)
        lines.append("    ],")
        lines.append("    event_graphs: [")
        lines.append("        (")
        lines.append('            name: "EventGraph",')
        lines.append("            nodes: [")
        for node_id, key, pins, settings, comment in self.nodes:
            x, y = pos[node_id]
            parts = [f"id: {node_id}", f'key: "{key}"', f"pos: ({x:.1f}, {y:.1f})"]
            if pins:
                parts.append(
                    "pins: {" + ", ".join(f'"{k}": {literal(v)}' for k, v in pins.items()) + "}"
                )
            if settings:
                parts.append(
                    "settings: {"
                    + ", ".join(f'"{k}": {literal(v)}' for k, v in settings.items())
                    + "}"
                )
            if comment:
                parts.append(f"comment: Some({literal(comment)})")
            lines.append("                (" + ", ".join(parts) + "),")
        lines.append("            ],")
        lines.append("            links: [")
        for (a, ap), (b, bp) in self.links:
            lines.append(f'                (from: ({a}, "{ap}"), to: ({b}, "{bp}")),')
        lines.append("            ],")
        lines.append("        ),")
        lines.append("    ],")
        lines.append(")")
        OUT.mkdir(parents=True, exist_ok=True)
        (OUT / f"{name}.graph.ron").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


def f32(g, key, **inputs):
    return g.pure(f"math.{key}.f32", **inputs)


def vec3(g, key, **inputs):
    return g.pure(f"math.{key}.vec3", **inputs)


def text(g, *parts):
    """One string.Format over literal and pin parts, left to right: the literals become the
    format (braces doubled) and each pin a numbered placeholder."""
    fmt, inputs = "", {}
    for part in parts:
        if isinstance(part, str):
            fmt += part.replace("{", "{{").replace("}", "}}")
        else:
            fmt += "{%d}" % len(inputs)
            inputs[f"Arg{len(inputs)}"] = part
    inputs = {"Format": fmt, **inputs}
    node = g.node("string.Format", inputs, settings={"args": len(inputs) - 1}, pure=True)
    return Out(node, "Result")


# ----- PlayerController -------------------------------------------------------------------------

def player_controller():
    g = Graph([
        "Walks relative to the camera, jumps, and respawns after falling off the level.",
        "The graph version of PlayerController in samples/demo_rust/src/lib.rs.",
        "Generated by samples/demo_graph/tools/generate_graphs.py.",
    ])
    g.var("move_speed", "f32", 5.0)
    g.var("jump_speed", "f32", 7.0)
    g.var("gravity", "f32", 20.0)
    g.var("vertical_velocity", "f32", 0.0)
    g.var("grounded", "bool")
    g.var("spawn_point", "vec3")
    g.var("initialized", "bool")
    g.var("direction", "vec3", flags=("transient", "hidden"), tooltip="This frame's walking direction")

    begin = g.node("event.BeginPlay")
    first = g.node("flow.Branch", {"Condition": g.pure("logic.Not", Value=g.get("initialized"))})
    spawn = g.node("self.set.spawn_point", {"Value": g.pure("native.location")})
    done = g.node("self.set.initialized", {"Value": True})
    g.chain(begin, first)
    g.then(first, spawn, "True")
    g.chain(spawn, done)

    tick = g.node("event.Tick", comment="Movement is relative to the camera's orbit angle (published by CameraFollow)")
    dt = Out(tick, "DeltaSeconds")
    yaw_node = g.pure("convert.f64.f32", Value=g.pure("native.global", name="camera_yaw"))
    forward = vec3(g, "Make",
                   X=f32(g, "Negate", Value=f32(g, "Sin", Value=yaw_node)),
                   Y=0.0,
                   Z=f32(g, "Negate", Value=f32(g, "Cos", Value=yaw_node)))
    right = vec3(g, "Make",
                 X=f32(g, "Cos", Value=yaw_node),
                 Y=0.0,
                 Z=f32(g, "Negate", Value=f32(g, "Sin", Value=yaw_node)))
    direction = g.node("self.set.direction", {"Value": vec3(g, "Add",
        A=g.pure("math.Scale.vec3", Value=forward, Scale=g.pure("native.axis", name="MoveForward")),
        B=g.pure("math.Scale.vec3", Value=right, Scale=g.pure("native.axis", name="MoveRight")))})
    # Shortened to length 1 when longer: the same reciprocal scaling as `normalize`.
    limit = g.node("self.set.direction", {"Value": g.pure("math.ClampLength.vec3",
        Value=g.get("direction"), Max=1.0)})
    g.chain(tick, direction, limit)

    fall = g.node("self.set.vertical_velocity", {"Value": f32(g, "Subtract",
        A=g.get("vertical_velocity"), B=f32(g, "Multiply", A=g.get("gravity"), B=dt))})
    g.chain(limit, fall)

    jump_now = g.node("flow.Branch", {"Condition": g.pure("logic.And",
        A=g.get("grounded"), B=g.pure("native.action_pressed", name="Jump"))})
    jump = g.node("self.set.vertical_velocity", {"Value": g.get("jump_speed")})
    jump_sound = g.node("native.play_sound", {"path": "sounds/jump.wav", "volume": 0.6})
    g.chain(fall, jump_now)
    g.then(jump_now, jump, "True")
    g.chain(jump, jump_sound)

    desired = vec3(g, "Add",
                   A=g.pure("math.Scale.vec3", Value=g.get("direction"),
                            Scale=f32(g, "Multiply", A=g.get("move_speed"), B=dt)),
                   B=vec3(g, "Make", X=0.0,
                          Y=f32(g, "Multiply", A=g.get("vertical_velocity"), B=dt), Z=0.0))
    move = g.node("native.move_character", {"desired": desired, "delta_seconds": dt})
    g.then(jump_now, move, "False")
    g.then(jump_sound, move)
    grounded = g.node("self.set.grounded", {"Value": Out(move, "Result")})
    g.chain(move, grounded)
    landed = g.node("flow.Branch", {"Condition": g.pure("logic.And",
        A=g.get("grounded"), B=f32(g, "Less", A=g.get("vertical_velocity"), B=0.0))})
    stick = g.node("self.set.vertical_velocity", {"Value": -1.0})
    g.chain(grounded, landed)
    g.then(landed, stick, "True")

    moving = g.node("flow.Branch", {"Condition": f32(g, "Greater",
        A=vec3(g, "Length", Value=g.get("direction")), B=0.01)})
    g.then(landed, moving, "False")
    g.then(stick, moving)
    parts = g.pure("math.Break.vec3", out="X", Value=g.get("direction"))
    parts_z = g.pure("math.Break.vec3", out="Z", Value=g.get("direction"))
    facing = f32(g, "Atan2", Y=f32(g, "Negate", Value=parts), X=f32(g, "Negate", Value=parts_z))
    face = g.node("native.set_rotation", {"rotation": g.pure("math.RotationY.quat", Angle=facing)})
    g.then(moving, face, "True")

    won = g.node("flow.Branch", {"Condition": g.pure("math.Greater.f64",
        A=g.pure("native.global", name="won"), B=0.5)},
        comment="Animation: wave after winning, walk while moving on the ground, otherwise idle")
    g.then(moving, won, "False")
    g.then(face, won)
    wave = g.node("native.play_animation", {"clip": "Wave", "blend_seconds": 0.3, "looping": True})
    walking = g.node("flow.Branch", {"Condition": g.pure("logic.And", A=g.get("grounded"),
        B=f32(g, "Greater", A=vec3(g, "Length", Value=g.get("direction")), B=0.1))})
    walk = g.node("native.play_animation", {"clip": "Walk", "blend_seconds": 0.15, "looping": True})
    idle = g.node("native.play_animation", {"clip": "Idle", "blend_seconds": 0.25, "looping": True})
    g.then(won, wave, "True")
    g.then(won, walking, "False")
    g.then(walking, walk, "True")
    g.then(walking, idle, "False")

    fallen = g.node("flow.Branch", {"Condition": f32(g, "Less",
        A=g.pure("math.Break.vec3", out="Y", Value=g.pure("native.location")), B=-10.0)})
    for animation in (wave, walk, idle):
        g.then(animation, fallen)
    respawn = g.node("native.set_location", {"location": g.get("spawn_point")})
    still = g.node("self.set.vertical_velocity", {"Value": 0.0})
    count = g.node("native.set_global", {"name": "falls", "value": g.pure("math.Add.f64",
        A=g.pure("native.global", name="falls"), B=1.0)})
    g.then(fallen, respawn, "True")
    g.chain(respawn, still, count)
    g.write("PlayerController")


# ----- CameraFollow -----------------------------------------------------------------------------

def camera_follow():
    g = Graph([
        "Orbits the player at a distance and height, smoothing its movement.",
        "The graph version of CameraFollow in samples/demo_rust/src/lib.rs.",
        "Generated by samples/demo_graph/tools/generate_graphs.py.",
    ])
    g.var("distance", "f32", 8.0)
    g.var("height", "f32", 4.0)
    g.var("orbit_degrees_per_second", "f32", 90.0)
    g.var("smoothing", "f32", 6.0)
    g.var("yaw", "f32", 0.0)
    g.var("initialized", "bool")
    g.var("player", "entity", flags=("transient", "hidden"))
    g.var("target", "vec3", flags=("transient", "hidden"), tooltip="The player's position this frame")
    g.var("position", "vec3", flags=("transient", "hidden"), tooltip="Where the camera goes this frame")

    tick = g.node("event.Tick")
    dt = Out(tick, "DeltaSeconds")
    find = g.node("self.set.player", {"Value": g.pure("native.find_entity", name="Player")})
    found = g.node("flow.Branch", {"Condition": g.pure("entity.IsValid", Value=g.get("player"))})
    target = g.node("self.set.target", {"Value": g.pure("native.location", entity=g.get("player"))})
    orbit = g.node("self.set.yaw", {"Value": f32(g, "Add", A=g.get("yaw"), B=f32(g, "Multiply",
        A=f32(g, "Multiply", A=g.pure("native.axis", name="CameraOrbit"),
              B=f32(g, "ToRadians", Value=g.get("orbit_degrees_per_second"))),
        B=dt))})
    g.chain(tick, find, found)
    g.then(found, target, "True")
    g.chain(target, orbit)

    def desired():
        return vec3(g, "Add", A=g.get("target"), B=vec3(g, "Make",
            X=f32(g, "Multiply", A=f32(g, "Sin", Value=g.get("yaw")), B=g.get("distance")),
            Y=g.get("height"),
            Z=f32(g, "Multiply", A=f32(g, "Cos", Value=g.get("yaw")), B=g.get("distance"))))

    ready = g.node("flow.Branch", {"Condition": g.get("initialized")})
    current = g.pure("native.location")
    smooth = g.node("self.set.position", {"Value": vec3(g, "Add", A=current, B=g.pure("math.Scale.vec3",
        Value=vec3(g, "Subtract", A=desired(), B=g.pure("native.location")),
        Scale=f32(g, "Min", A=f32(g, "Multiply", A=g.get("smoothing"), B=dt), B=1.0)))})
    start = g.node("self.set.initialized", {"Value": True})
    snap = g.node("self.set.position", {"Value": desired()})
    g.chain(orbit, ready)
    g.then(ready, smooth, "True")
    g.then(ready, start, "False")
    g.chain(start, snap)

    place = g.node("native.set_location", {"location": g.get("position")})
    g.then(smooth, place)
    g.then(snap, place)
    aim = g.node("native.set_rotation", {"rotation": g.pure("math.LookAt.quat",
        Eye=g.get("position"),
        Target=vec3(g, "Add", A=g.get("target"), B=vec3(g, "Make", X=0.0, Y=1.0, Z=0.0)))})
    publish = g.node("native.set_global", {"name": "camera_yaw", "value": g.get("yaw")})
    g.chain(place, aim, publish)
    g.write("CameraFollow")


# ----- Pickup -----------------------------------------------------------------------------------

def pickup():
    g = Graph([
        "Spins and bobs; adds to the score and disappears when the player touches it.",
        "The graph version of Pickup in samples/demo_rust/src/lib.rs.",
        "Generated by samples/demo_graph/tools/generate_graphs.py.",
    ])
    g.var("value", "f32", 1.0)
    g.var("spin_degrees_per_second", "f32", 120.0)
    g.var("bob_height", "f32", 0.2)
    g.var("bob_speed", "f32", 3.0)
    g.var("base_height", "f32", 0.0)
    g.var("age", "f32", 0.0)
    g.var("initialized", "bool")
    g.var("touched", "bool", flags=("transient", "hidden"), tooltip="The player overlaps it this frame")

    tick = g.node("event.Tick")
    dt = Out(tick, "DeltaSeconds")
    first = g.node("flow.Branch", {"Condition": g.pure("logic.Not", Value=g.get("initialized"))})
    base = g.node("self.set.base_height", {"Value": g.pure("math.Break.vec3", out="Y",
        Value=g.pure("native.location"))})
    done = g.node("self.set.initialized", {"Value": True})
    age = g.node("self.set.age", {"Value": f32(g, "Add", A=g.get("age"), B=dt)})
    g.chain(tick, first)
    g.then(first, base, "True")
    g.then(first, age, "False")
    g.chain(base, done, age)

    spin = g.node("native.set_rotation", {"rotation": g.pure("math.RotationY.quat",
        Angle=f32(g, "ToRadians", Value=f32(g, "Multiply",
            A=g.get("spin_degrees_per_second"), B=g.get("age"))))})
    bob = g.node("native.set_location", {"location": vec3(g, "Make",
        X=g.pure("math.Break.vec3", out="X", Value=g.pure("native.location")),
        Y=f32(g, "Add", A=g.get("base_height"), B=f32(g, "Multiply", A=g.get("bob_height"),
            B=f32(g, "Sin", Value=f32(g, "Multiply", A=g.get("age"), B=g.get("bob_speed"))))),
        Z=g.pure("math.Break.vec3", out="Z", Value=g.pure("native.location")))})
    g.chain(age, spin, bob)

    reset = g.node("self.set.touched", {"Value": False})
    each = g.node("flow.ForEach", {"Array": g.pure("native.overlaps")})
    is_player = g.node("flow.Branch", {"Condition": g.pure("math.Equal.string",
        A=g.pure("native.entity_name", entity=Out(each, "Element")), B="Player")})
    touch = g.node("self.set.touched", {"Value": True})
    g.chain(bob, reset, each)
    g.then(each, is_player, "LoopBody")
    g.then(is_player, touch, "True")

    touched = g.node("flow.Branch", {"Condition": g.get("touched")})
    score = g.node("native.set_global", {"name": "score", "value": g.pure("math.Add.f64",
        A=g.pure("native.global", name="score"), B=g.get("value"))})
    sound = g.node("native.play_sound", {"path": "sounds/pickup.wav", "volume": 0.8})
    sparkle = g.node("native.spawn_prefab", {"path": "prefabs/sparkle.ron",
                                             "position": g.pure("native.location")})
    gone = g.node("native.despawn")
    g.then(each, touched, "Completed")
    g.then(touched, score, "True")
    g.chain(score, sound, sparkle, gone)
    g.write("Pickup")


# ----- ScoreManager -----------------------------------------------------------------------------

def score_manager():
    g = Graph([
        "Shows the score, detects the win, and handles quick save / quick load.",
        "The graph version of ScoreManager in samples/demo_rust/src/lib.rs.",
        "Generated by samples/demo_graph/tools/generate_graphs.py.",
    ])
    g.var("total", "f32", 6.0)
    g.var("shown_score", "f32", -1.0)
    g.var("won", "bool")
    g.var("score", "f32", flags=("transient", "hidden"), tooltip="The score global this frame")

    # The opening: the sun dims and comes back (Phase 42).
    begin = g.node("event.BeginPlay")
    opening = g.node("native.play_sequence", {"path": "cutscenes/opening.sequence.ron"})
    g.chain(begin, opening)

    tick = g.node("event.Tick")
    score = g.node("self.set.score", {"Value": g.pure("convert.f64.f32",
        Value=g.pure("native.global", name="score"))})
    winning = g.node("flow.Branch", {"Condition": g.pure("logic.And",
        A=f32(g, "GreaterEqual", A=g.get("score"), B=g.get("total")),
        B=g.pure("logic.Not", Value=g.get("won")))})
    won = g.node("self.set.won", {"Value": True})
    publish = g.node("native.set_global", {"name": "won", "value": 1.0})
    fanfare = g.node("native.play_sound", {"path": "sounds/win.wav", "volume": 1.0})
    log = g.node("native.log", {"message": text(g, "All ",
        g.pure("string.From.f32", Value=g.get("total")), " pickups collected!")})
    g.chain(tick, score, winning)
    g.then(winning, won, "True")
    g.chain(won, publish, fanfare, log)

    changed = g.node("flow.Branch", {"Condition": f32(g, "NotEqual",
        A=g.get("score"), B=g.get("shown_score"))})
    g.then(winning, changed, "False")
    g.then(log, changed)
    shown = g.node("self.set.shown_score", {"Value": g.get("score")})
    which = g.node("flow.Branch", {"Condition": g.get("won")})
    status_won = g.node("native.set_status", {"text": text(g, "You collected all ",
        g.pure("string.From.f32", Value=g.get("total")), "!  (F9: load quicksave)")})
    status_score = g.node("native.set_status", {"text": text(g, "Score: ",
        g.pure("string.From.f32", Value=g.get("score")), " / ",
        g.pure("string.From.f32", Value=g.get("total")), "   (F5 save, F9 load)")})
    g.then(changed, shown, "True")
    g.chain(shown, which)
    g.then(which, status_won, "True")
    g.then(which, status_score, "False")

    panel = g.node("native.ui_rect", {"rect": [20.0, 20.0, 370.0, 64.0],
                                      "color": [0.0, 0.0, 0.0, 0.45]},
                   comment="Heads-up display")
    g.then(changed, panel, "False")
    g.then(status_won, panel)
    g.then(status_score, panel)
    counter = g.node("native.ui_text", {"position": [40.0, 32.0], "size": 40.0,
        "text": text(g, "PICKUPS ",
                     g.pure("string.From.i32", Value=g.pure("convert.f32.i32", Value=g.get("score"))),
                     " / ",
                     g.pure("string.From.i32", Value=g.pure("convert.f32.i32", Value=g.get("total")))),
        "color": [1.0, 0.85, 0.3, 1.0], "align": 0})
    banner_now = g.node("flow.Branch", {"Condition": g.get("won")})
    screen_x = g.pure("math.Break.vec2", out="X", Value=g.pure("native.ui_screen_size"))
    banner = g.node("native.ui_text", {
        "position": g.pure("math.Make.vec2", X=f32(g, "Multiply", A=screen_x, B=0.5), Y=120.0),
        "size": 80.0, "text": "YOU WIN!", "color": [1.0, 1.0, 1.0, 1.0], "align": 1})
    help_x = f32(g, "Subtract", A=g.pure("math.Break.vec2", out="X",
                                            Value=g.pure("native.ui_screen_size")), B=24.0)
    help_y = f32(g, "Subtract", A=g.pure("math.Break.vec2", out="Y",
                                            Value=g.pure("native.ui_screen_size")), B=44.0)
    help_line = g.node("native.ui_text", {
        "position": g.pure("math.Make.vec2", X=help_x, Y=help_y), "size": 22.0,
        "text": "WASD move   Space jump   Q/E camera   F5/F9 save/load",
        "color": [1.0, 1.0, 1.0, 0.75], "align": 2})
    g.chain(panel, counter, banner_now)
    g.then(banner_now, banner, "True")
    g.then(banner_now, help_line, "False")
    g.then(banner, help_line)

    save_now = g.node("flow.Branch", {"Condition": g.pure("native.action_pressed", name="Save")})
    save = g.node("native.save_game", {"slot": "quicksave"})
    load_now = g.node("flow.Branch", {"Condition": g.pure("native.action_pressed", name="Load")})
    load = g.node("native.load_game", {"slot": "quicksave"})
    g.chain(help_line, save_now)
    g.then(save_now, save, "True")
    g.then(save_now, load_now, "False")
    g.then(save, load_now)
    g.then(load_now, load, "True")
    g.write("ScoreManager")


if __name__ == "__main__":
    player_controller()
    camera_follow()
    pickup()
    score_manager()
    print(f"wrote {OUT}")
