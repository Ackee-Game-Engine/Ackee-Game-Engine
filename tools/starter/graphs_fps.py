"""The first-person shooter's graphs: `Player`, `Range` and `Target`, as in
samples/starter_fps_rust/src/lib.rs. Written by generate_graphs.py."""

from __future__ import annotations

from common import CENTER, GOLD, LEFT, RIGHT, WHITE, header, out
from graphlib import Graph, Out

# =================================================================================================
# The first-person shooter
# =================================================================================================

EYE = 0.7


def fps_player():
    g = Graph(header("Walks, jumps, looks and shoots: a ray from the eye, and an effect on what it hits.",
                     "fps", "Player"))
    g.var("move_speed", "f32", 5.0, tooltip="Metres a second")
    g.var("jump_speed", "f32", 6.0)
    g.var("gravity", "f32", 18.0)
    g.var("turn_speed", "f32", 2.0, tooltip="Radians a second the arrow keys and the stick turn the view")
    g.var("mouse_sensitivity", "f32", 0.0025, tooltip="Radians a pixel of mouse movement turns the view")
    g.var("magazine", "i32", 12, tooltip="Rounds a magazine holds")
    g.var("fire_interval", "f32", 0.15, tooltip="Seconds between shots while the trigger is held")
    g.var("reload_seconds", "f32", 1.2)
    g.var("range", "f32", 60.0, tooltip="How far a shot reaches, metres")
    g.var("yaw", "f32", 0.0)
    g.var("pitch", "f32", 0.0)
    g.var("vertical_velocity", "f32", 0.0)
    g.var("grounded", "bool")
    g.var("ammo", "i32", 0)
    g.var("cooldown", "f32", 0.0, tooltip="Seconds until the next shot may be fired")
    g.var("reloading", "f32", 0.0, tooltip="Seconds of the reload left; zero when not reloading")
    g.var("spawn_point", "vec3")
    g.var("initialized", "bool")
    g.temp("camera", "entity")
    g.temp("x", "f32", "This frame's walk, east")
    g.temp("z", "f32", "This frame's walk, south")
    g.temp("length", "f32")
    g.temp("hit", "bool", "Whether this shot hit something")
    g.temp("hit_entity", "entity")
    g.temp("hit_point", "vec3")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    def first():
        g.set("initialized", True)
        g.set("spawn_point", g.native("location"))
        g.set("ammo", g.get("magazine"))
        g.call("set_mouse_capture", captured=True)

    g.if_(g.not_(g.get("initialized")), first)

    # Look: the keys and the stick turn at a speed, the mouse by how far it moved.
    def mouse(axis):
        return g.part(g.native("mouse_delta"), axis, "vec2")

    g.set("yaw", g.f("Subtract",
                     A=g.f("Subtract", A=g.get("yaw"),
                           B=g.f("Multiply", A=g.f("Multiply", A=g.native("axis", name="Turn"), B=g.get("turn_speed")), B=dt)),
                     B=g.f("Multiply", A=mouse("X"), B=g.get("mouse_sensitivity"))),
          comment="Look: the keys and the stick turn at a speed, the mouse by how far it moved")
    g.set("pitch", g.f("Clamp",
                       Value=g.f("Subtract",
                                 A=g.f("Add", A=g.get("pitch"),
                                       B=g.f("Multiply", A=g.f("Multiply", A=g.native("axis", name="LookUp"), B=g.get("turn_speed")), B=dt)),
                                 B=g.f("Multiply", A=mouse("Y"), B=g.get("mouse_sensitivity"))),
                       Min=-1.4, Max=1.4))
    g.call("set_rotation", rotation=g.pure("math.RotationY.quat", Angle=g.get("yaw")))
    g.set("camera", g.native("find_entity", name="Camera"))
    g.if_(g.pure("entity.IsValid", Value=g.get("camera")),
          lambda: g.call("set_local_transform", entity=g.get("camera"), location=[0.0, EYE, 0.0],
                         rotation=g.pure("math.RotationX.quat", Angle=g.get("pitch")), scale=[1.0, 1.0, 1.0]))

    # Walk where the view faces, at most at full speed on a diagonal.
    def sin():
        return g.f("Sin", Value=g.get("yaw"))

    def cos():
        return g.f("Cos", Value=g.get("yaw"))

    def forward():
        return g.native("axis", name="MoveForward")

    def right():
        return g.native("axis", name="MoveRight")

    g.set("x", g.f("Add", A=g.f("Multiply", A=g.f("Negate", Value=sin()), B=forward()),
                   B=g.f("Multiply", A=cos(), B=right())),
          comment="Walk where the view faces, at most at full speed on a diagonal")
    g.set("z", g.f("Subtract", A=g.f("Multiply", A=g.f("Negate", Value=cos()), B=forward()),
                   B=g.f("Multiply", A=sin(), B=right())))
    g.set("length", g.f("Sqrt", Value=g.f("Add", A=g.f("Multiply", A=g.get("x"), B=g.get("x")),
                                         B=g.f("Multiply", A=g.get("z"), B=g.get("z")))))

    def shorten():
        g.set("x", g.f("Divide", A=g.get("x"), B=g.get("length")))
        g.set("z", g.f("Divide", A=g.get("z"), B=g.get("length")))

    g.if_(g.f("Greater", A=g.get("length"), B=1.0), shorten)
    g.set("vertical_velocity", g.f("Subtract", A=g.get("vertical_velocity"),
                                   B=g.f("Multiply", A=g.get("gravity"), B=dt)))

    def jump():
        g.set("vertical_velocity", g.get("jump_speed"))
        g.call("play_sound", path="sounds/jump.wav", volume=0.5)

    g.if_(g.and_(g.get("grounded"), g.native("action_pressed", name="Jump")), jump)

    def stride():
        return g.f("Multiply", A=g.get("move_speed"), B=dt)

    moved = g.call("move_character", desired=g.make3(
        g.f("Multiply", A=g.get("x"), B=stride()),
        g.f("Multiply", A=g.get("vertical_velocity"), B=dt),
        g.f("Multiply", A=g.get("z"), B=stride())), delta_seconds=dt)
    g.set("grounded", Out(moved, "Result"))
    g.if_(g.and_(g.get("grounded"), g.f("Less", A=g.get("vertical_velocity"), B=0.0)),
          lambda: g.set("vertical_velocity", -1.0))

    # The rifle.
    def start_reload():
        g.set("reloading", g.get("reload_seconds"))
        g.call("play_sound", path="sounds/reload.wav", volume=0.6)
        g.add_global("reloads", 1.0)

    def fire():
        g.set("ammo", g.i("Subtract", A=g.get("ammo"), B=1))
        g.set("cooldown", g.get("fire_interval"))
        g.add_global("shots", 1.0)
        g.call("play_sound", path="sounds/shoot.wav", volume=0.6)

        def ray(pin):
            here = g.native("location")
            level = g.f("Cos", Value=g.get("pitch"))
            return g.native("raycast_hit", out=pin,
                            origin=g.make3(g.part(here, "X"), g.f("Add", A=g.part(here, "Y"), B=EYE), g.part(here, "Z")),
                            direction=g.make3(g.f("Multiply", A=g.f("Negate", Value=sin()), B=level),
                                              g.f("Sin", Value=g.get("pitch")),
                                              g.f("Multiply", A=g.f("Negate", Value=cos()), B=level)),
                            max_distance=g.get("range"))

        g.set("hit", ray("hit"))
        g.set("hit_entity", ray("entity"))
        g.set("hit_point", ray("position"))

        def landed():
            g.call("spawn_prefab", path="effects/sparks.ron", position=g.get("hit_point"))

            def on_target():
                g.call("apply_effect", entity=g.get("hit_entity"), effect="fps/shot.effect.ron", predicted=False)
                g.add_global("hits", 1.0)
                g.call("play_sound", path="sounds/hit.wav", volume=0.7)

            g.if_(g.native("has_tag", entity=g.get("hit_entity"), tag="Target"), on_target)

        g.if_(g.get("hit"), landed)

    g.set("cooldown", g.f("Max", A=g.f("Subtract", A=g.get("cooldown"), B=dt), B=0.0),
          comment="The rifle: a reload runs out its time, R reloads early, an empty magazine reloads itself, "
                  "and a held trigger fires every fire_interval")

    def reloading():
        g.set("reloading", g.f("Subtract", A=g.get("reloading"), B=dt))

        def loaded():
            g.set("reloading", 0.0)
            g.set("ammo", g.get("magazine"))

        g.if_(g.f("LessEqual", A=g.get("reloading"), B=0.0), loaded)

    def ready():
        def trigger():
            g.if_(g.and_(g.native("action_down", name="Fire"), g.f("LessEqual", A=g.get("cooldown"), B=0.0)),
                  lambda: g.if_(g.i("Greater", A=g.get("ammo"), B=0), fire, start_reload))

        g.if_(g.and_(g.native("action_pressed", name="Reload"), g.i("Less", A=g.get("ammo"), B=g.get("magazine"))),
              start_reload, trigger)

    g.if_(g.f("Greater", A=g.get("reloading"), B=0.0), reloading, ready)
    g.set_global("ammo", g.pure("convert.i32.f64", Value=g.get("ammo")))
    g.if_(g.f("Greater", A=g.get("reloading"), B=0.0),
          lambda: g.set_global("reloading", 1.0), lambda: g.set_global("reloading", 0.0))

    # Off the edge of the world: back to the start.
    def respawn():
        g.call("set_location", location=g.get("spawn_point"))
        g.set("vertical_velocity", 0.0)

    g.if_(g.f("Less", A=g.part(g.native("location"), "Y"), B=-10.0), respawn,
          comment="Off the edge of the world: back to the start")
    g.write(out("fps"), "Player")


def fps_range():
    g = Graph(header("The round: a clock that runs down, and the heads-up display.", "fps", "Range"))
    g.var("round_seconds", "f32", 90.0)
    g.var("time_left", "f32", 0.0)
    g.var("started", "bool")
    g.var("over", "bool")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    def start():
        g.set("started", True)
        g.set("time_left", g.get("round_seconds"))

    g.if_(g.not_(g.get("started")), start)

    def run():
        g.set("time_left", g.f("Subtract", A=g.get("time_left"), B=dt))

        def end():
            g.set("time_left", 0.0)
            g.set("over", True)
            g.set_global("round_over", 1.0)
            g.call("play_sound", path="sounds/horn.wav", volume=0.8)

        g.if_(g.f("LessEqual", A=g.get("time_left"), B=0.0), end)

    g.if_(g.not_(g.get("over")), run)
    g.set_global("time_left", g.pure("convert.f32.f64", Value=g.get("time_left")))

    # The heads-up display, in UI units (the screen is 720 tall).
    def screen(axis):
        return g.part(g.native("ui_screen_size"), axis, "vec2")

    def cx():
        return g.f("Multiply", A=screen("X"), B=0.5)

    def cy():
        return g.f("Multiply", A=screen("Y"), B=0.5)

    def plus(value, amount):
        return g.f("Add", A=value, B=amount)

    crosshair = [1.0, 1.0, 1.0, 0.9]
    g.call("ui_rect", comment="The heads-up display, in UI units (the screen is 720 tall)",
           rect=g.make4(plus(cx(), -10.0), plus(cy(), -1.0), 20.0, 2.0), color=crosshair)
    g.call("ui_rect", rect=g.make4(plus(cx(), -1.0), plus(cy(), -10.0), 2.0, 20.0), color=crosshair)
    g.call("ui_rect", rect=[20.0, 20.0, 240.0, 56.0], color=[0.0, 0.0, 0.0, 0.45])
    g.call("ui_text", position=[36.0, 30.0], size=34.0,
           text=g.text("SCORE ", g.pure("string.From.i32", Value=g.pure("convert.f64.i32", Value=g.glob("score")))),
           color=GOLD, align=LEFT)
    g.call("ui_text", position=g.make2(cx(), 24.0), size=40.0,
           text=g.pure("string.From.i32", Value=g.pure("convert.f32.i32", Value=g.f("Ceil", Value=g.get("time_left")))),
           color=WHITE, align=CENTER)
    g.call("ui_text", position=g.make2(plus(screen("X"), -36.0), plus(screen("Y"), -80.0)), size=40.0,
           text=g.text("AMMO ", g.pure("string.From.i32", Value=g.pure("convert.f64.i32", Value=g.glob("ammo")))),
           color=WHITE, align=RIGHT)
    g.if_(g.d("Greater", A=g.glob("reloading"), B=0.5),
          lambda: g.call("ui_text", position=g.make2(cx(), plus(cy(), 40.0)), size=28.0, text="RELOADING",
                         color=GOLD, align=CENTER))

    def banner():
        g.call("ui_rect", rect=g.make4(plus(cx(), -260.0), plus(cy(), -110.0), 520.0, 120.0), color=[0.0, 0.0, 0.0, 0.6])
        g.call("ui_text", position=g.make2(cx(), plus(cy(), -96.0)), size=64.0, text="ROUND OVER",
               color=WHITE, align=CENTER)

    g.if_(g.get("over"), banner)
    g.call("ui_text", position=g.make2(24.0, plus(screen("Y"), -44.0)), size=22.0,
           text="WASD move   mouse or arrows look   click or Ctrl fire   R reload   Space jump",
           color=[1.0, 1.0, 1.0, 0.75], align=LEFT)
    g.write(out("fps"), "Range")


def fps_target():
    g = Graph(header("A target that sways from side to side, goes down when its health runs out, scores, "
                     "and stands up again respawn_seconds later.", "fps", "Target"))
    g.var("sway", "f32", 0.0, tooltip="How far either side of where it stands it sways, metres")
    g.var("sway_speed", "f32", 1.0, tooltip="Radians a second")
    g.var("points", "i32", 10)
    g.var("respawn_seconds", "f32", 3.0)
    g.var("home", "vec3")
    g.var("age", "f32", 0.0, tooltip="Seconds it has been standing, which is where it is in its sway")
    g.var("down", "f32", 0.0, tooltip="Seconds until it stands up again; zero while it stands")
    g.var("initialized", "bool")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    def first():
        g.set("initialized", True)
        g.set("home", g.native("location"))

    g.if_(g.not_(g.get("initialized")), first)

    def lying():
        g.set("down", g.f("Subtract", A=g.get("down"), B=dt))

        def stand():
            g.set("down", 0.0)
            g.call("set_attribute_base", attribute="health", value=100.0)

        g.if_(g.f("LessEqual", A=g.get("down"), B=0.0), stand)

    def standing():
        g.set("age", g.f("Add", A=g.get("age"), B=dt))

        def fall():
            g.set("down", g.get("respawn_seconds"))
            g.add_global("score", g.pure("convert.i32.f64", Value=g.get("points")))
            g.add_global("targets_down", 1.0)
            g.call("play_sound", path="sounds/break.wav", volume=0.8)
            g.call("spawn_prefab", path="effects/dust.ron", position=g.native("location"))

        g.if_(g.f("LessEqual", A=g.native("get_attribute", out="value", attribute="health"), B=0.0), fall)

    g.if_(g.f("Greater", A=g.get("down"), B=0.0), lying, standing)
    home = g.get("home")
    # 1.6 metres down while it lies, as 1.6 times one or nothing.
    lies = g.pure("convert.i32.f32", Value=g.pure("convert.bool.i32", Value=g.f("Greater", A=g.get("down"), B=0.0)))
    sunk = g.f("Multiply", A=lies, B=1.6)
    g.call("set_location", location=g.make3(
        g.f("Add", A=g.part(home, "X"), B=g.f("Multiply", A=g.get("sway"),
                                              B=g.f("Sin", Value=g.f("Multiply", A=g.get("age"), B=g.get("sway_speed"))))),
        g.f("Subtract", A=g.part(home, "Y"), B=sunk),
        g.part(home, "Z")))
    g.write(out("fps"), "Target")


ALL = (fps_player, fps_range, fps_target)
