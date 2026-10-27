"""Writing component graphs from Python, as structured code.

The starter templates' graph projects (Phase 91a) are written by `generate_graphs.py` from
this: each graph follows its Rust component (`samples/starter_*_rust`) operation for operation,
so the three languages compute the same floats and play a replay to the same report. The
`Graph` class is the demo's (`samples/demo_graph/tools/generate_graphs.py`) with structured
control flow on top: `do` appends an execution node after whatever ran last, and `if_` builds a
branch whose two arms join again afterwards, so a graph reads like the code it mirrors.
"""

from __future__ import annotations

from pathlib import Path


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
        # The execution outputs the next `do` continues from.
        self.pending = []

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

    def temp(self, name, ty, tooltip=None):
        """A transient, hidden variable: a value held between two nodes of one tick."""
        self.var(name, ty, flags=("transient", "hidden"), tooltip=tooltip)

    # ----- nodes -----
    def node(self, key, inputs=None, settings=None, comment=None, pure=False):
        node_id = self.next_id
        self.next_id += 1
        pins = {}
        for pin, value in (inputs or {}).items():
            if isinstance(value, Out):
                self.links.append(((value.node, value.pin), (node_id, pin)))
            else:
                pins[pin] = value
        self.nodes.append((node_id, key, pins, settings or {}, comment))
        if not pure:
            self.exec_nodes.append(node_id)
        return node_id

    def pure(self, key, /, out="Result", **inputs):
        return Out(self.node(key, inputs, pure=True), out)

    def get(self, variable):
        return self.pure(f"self.get.{variable}", out="Value")

    # ----- structured execution -----
    def event(self, key, comment=None):
        node = self.node(key, comment=comment)
        self.pending = [(node, "then")]
        return node

    def do(self, key, inputs=None, settings=None, comment=None):
        node = self.node(key, inputs, settings, comment)
        for a, pin in self.pending:
            self.links.append(((a, pin), (node, "exec")))
        self.pending = [(node, "then")]
        return node

    def set(self, variable, value, comment=None):
        return self.do(f"self.set.{variable}", {"Value": value}, comment=comment)

    def if_(self, condition, then=None, otherwise=None, comment=None):
        branch = self.do("flow.Branch", {"Condition": condition}, comment=comment)
        self.pending = [(branch, "True")]
        if then:
            then()
        tails = self.pending
        self.pending = [(branch, "False")]
        if otherwise:
            otherwise()
        self.pending = tails + self.pending
        return branch

    # ----- common nodes -----
    def f(self, op, **inputs):
        return self.pure(f"math.{op}.f32", **inputs)

    def i(self, op, **inputs):
        return self.pure(f"math.{op}.i32", **inputs)

    def d(self, op, **inputs):
        return self.pure(f"math.{op}.f64", **inputs)

    def v3(self, op, out="Result", **inputs):
        return self.pure(f"math.{op}.vec3", out=out, **inputs)

    def make3(self, x, y, z):
        return self.v3("Make", X=x, Y=y, Z=z)

    def part(self, vector, axis, ty="vec3"):
        return self.pure(f"math.Break.{ty}", out=axis, Value=vector)

    def make4(self, x, y, z, w):
        return self.pure("math.Make.vec4", X=x, Y=y, Z=z, W=w)

    def make2(self, x, y):
        return self.pure("math.Make.vec2", X=x, Y=y)

    def native(self, key, /, out="Result", **pins):
        return self.pure(f"native.{key}", out=out, **pins)

    def call(self, key, /, comment=None, **pins):
        return self.do(f"native.{key}", pins, comment=comment)

    def glob(self, name):
        return self.native("global", name=name)

    def set_global(self, name, value):
        return self.call("set_global", name=name, value=value)

    def add_global(self, name, amount):
        return self.set_global(name, self.d("Add", A=self.glob(name), B=amount))

    def not_(self, value):
        return self.pure("logic.Not", Value=value)

    def and_(self, a, b):
        return self.pure("logic.And", A=a, B=b)

    def text(self, *parts):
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
        node = self.node("string.Format", inputs, settings={"args": len(inputs) - 1}, pure=True)
        return Out(node, "Result")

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

    def write(self, out_dir: Path, name: str):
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
        out_dir.mkdir(parents=True, exist_ok=True)
        (out_dir / f"{name}.graph.ron").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
