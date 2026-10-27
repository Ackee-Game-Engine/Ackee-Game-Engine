"""The third-person action template's graphs: `Courtyard`, `Enemy`, `Gem` and `Hero`, as in
samples/starter_third_person_rust/src/lib.rs. Written by generate_graphs.py."""

from __future__ import annotations

from common import CENTER, HINT, LEFT, PANEL, RIGHT, WHITE, header, out
from graphlib import Graph, Out

T = "third_person"


def courtyard():
    g = Graph(header("The round, and the heads-up display.", T, "Courtyard"))
    g.var("gems_total", "i32", 6)
    g.var("foes_total", "i32", 3)
    g.var("cleared", "bool")
    g.temp("hero", "entity")
    g.temp("health", "f32")
    g.temp("stamina", "f32")

    g.event("event.Tick")

    def count(name):
        return g.pure("convert.f64.i32", Value=g.glob(name))

    def clear():
        g.set("cleared", True)
        g.set_global("cleared", 1.0)
        g.call("play_sound", path="sounds/horn.wav", volume=0.8)

    g.if_(g.and_(g.and_(g.not_(g.get("cleared")), g.i("GreaterEqual", A=count("gems"), B=g.get("gems_total"))),
                 g.i("GreaterEqual", A=count("kills"), B=g.get("foes_total"))), clear)

    # The heads-up display: the hero's health and stamina, what is left to do.
    g.set("hero", g.native("find_entity", name="Hero"),
          comment="The heads-up display: the hero's health and stamina, what is left to do")

    def found():
        g.set("health", g.native("get_attribute", out="value", entity=g.get("hero"), attribute="health"))
        g.set("stamina", g.native("get_attribute", out="value", entity=g.get("hero"), attribute="stamina"))

    def missing():
        g.set("health", 0.0)
        g.set("stamina", 0.0)

    g.if_(g.pure("entity.IsValid", Value=g.get("hero")), found, missing)

    def screen(axis):
        return g.part(g.native("ui_screen_size"), axis, "vec2")

    def bar(value):
        return g.f("Divide", A=g.f("Multiply", A=288.0, B=value), B=100.0)

    g.call("ui_rect", rect=[20.0, 20.0, 320.0, 76.0], color=PANEL)
    g.call("ui_rect", rect=[36.0, 34.0, 288.0, 18.0], color=[0.25, 0.05, 0.05, 0.9])
    g.call("ui_rect", rect=g.make4(36.0, 34.0, bar(g.get("health")), 18.0), color=[0.85, 0.15, 0.12, 1.0])
    g.call("ui_rect", rect=[36.0, 62.0, 288.0, 12.0], color=[0.15, 0.15, 0.05, 0.9])
    g.call("ui_rect", rect=g.make4(36.0, 62.0, bar(g.get("stamina")), 12.0), color=[0.85, 0.75, 0.2, 1.0])

    def number(value):
        return g.pure("string.From.i32", Value=value)

    g.call("ui_text", position=g.make2(g.f("Add", A=screen("X"), B=-36.0), 24.0), size=34.0,
           text=g.text("GEMS ", number(count("gems")), " / ", number(g.get("gems_total"))),
           color=[0.4, 1.0, 0.6, 1.0], align=RIGHT)
    g.call("ui_text", position=g.make2(g.f("Add", A=screen("X"), B=-36.0), 64.0), size=28.0,
           text=g.text("FOES ", number(count("kills")), " / ", number(g.get("foes_total"))),
           color=WHITE, align=RIGHT)

    def banner():
        def cx():
            return g.f("Multiply", A=screen("X"), B=0.5)

        g.call("ui_rect", rect=g.make4(g.f("Add", A=cx(), B=-300.0), 150.0, 600.0, 110.0), color=[0.0, 0.0, 0.0, 0.6])
        g.call("ui_text", position=g.make2(cx(), 164.0), size=64.0, text="COURTYARD CLEAR", color=WHITE, align=CENTER)

    g.if_(g.get("cleared"), banner)
    g.call("ui_text", position=g.make2(24.0, g.f("Add", A=screen("Y"), B=-44.0)), size=22.0,
           text="WASD run   mouse or arrows turn   click or J swing   Shift dodge   Space jump",
           color=HINT, align=LEFT)
    g.write(out(T), "Courtyard")


def enemy():
    g = Graph(header("Chases the hero when it is near enough to see, and bites it when it is in reach.", T, "Enemy"))
    g.var("speed", "f32", 2.6, tooltip="Metres a second")
    g.var("sight", "f32", 14.0, tooltip="How far away it notices the hero, metres")
    g.var("reach", "f32", 1.5, tooltip="How close it must be to bite, metres")
    g.var("bite_interval", "f32", 1.2, tooltip="Seconds between bites")
    g.var("cooldown", "f32", 0.0)
    g.temp("hero", "entity")
    g.temp("dx", "f32")
    g.temp("dz", "f32")
    g.temp("distance", "f32")
    g.temp("chasing", "bool")
    g.temp("step", "f32")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    def dies():
        g.add_global("kills", 1.0)
        g.call("play_sound", path="sounds/enemy_die.wav", volume=0.8)
        g.call("spawn_prefab", path="effects/burst.ron", position=g.native("location"))
        g.call("despawn")

    def lives():
        g.set("cooldown", g.f("Max", A=g.f("Subtract", A=g.get("cooldown"), B=dt), B=0.0))
        g.set("hero", g.native("find_entity", name="Hero"))

        def hunt():
            g.set("dx", g.f("Subtract", A=g.part(g.native("location", entity=g.get("hero")), "X"),
                            B=g.part(g.native("location"), "X")))
            g.set("dz", g.f("Subtract", A=g.part(g.native("location", entity=g.get("hero")), "Z"),
                            B=g.part(g.native("location"), "Z")))
            g.set("distance", g.f("Sqrt", Value=g.f("Add", A=g.f("Multiply", A=g.get("dx"), B=g.get("dx")),
                                                   B=g.f("Multiply", A=g.get("dz"), B=g.get("dz")))))
            g.set("chasing", g.and_(g.f("Less", A=g.get("distance"), B=g.get("sight")),
                                    g.f("Greater", A=g.get("distance"), B=g.get("reach"))))
            g.if_(g.get("chasing"),
                  lambda: g.set("step", g.f("Divide", A=g.f("Multiply", A=g.get("speed"), B=dt), B=g.get("distance"))),
                  lambda: g.set("step", 0.0))
            g.call("move_character", desired=g.make3(g.f("Multiply", A=g.get("dx"), B=g.get("step")),
                                                     g.f("Multiply", A=-2.0, B=dt),
                                                     g.f("Multiply", A=g.get("dz"), B=g.get("step"))),
                   delta_seconds=dt)
            g.if_(g.f("Greater", A=g.get("distance"), B=0.01),
                  lambda: g.call("set_rotation", rotation=g.pure("math.RotationY.quat", Angle=g.f(
                      "Atan2", Y=g.f("Negate", Value=g.get("dx")), X=g.f("Negate", Value=g.get("dz"))))))

            def bite():
                g.set("cooldown", g.get("bite_interval"))
                g.call("apply_effect", entity=g.get("hero"), effect="third_person/bite.effect.ron", predicted=False)
                g.add_global("bites", 1.0)
                g.call("play_sound", path="sounds/hurt.wav", volume=0.7)
                g.call("play_animation", clip="Attack", blend_seconds=0.1, looping=False)

            def otherwise():
                g.if_(g.get("chasing"),
                      lambda: g.call("play_animation", clip="Run", blend_seconds=0.2, looping=True),
                      lambda: g.if_(g.f("LessEqual", A=g.get("cooldown"), B=0.0),
                                    lambda: g.call("play_animation", clip="Idle", blend_seconds=0.3, looping=True)))

            g.if_(g.and_(g.f("LessEqual", A=g.get("distance"), B=g.get("reach")),
                         g.f("LessEqual", A=g.get("cooldown"), B=0.0)), bite, otherwise)

        g.if_(g.pure("entity.IsValid", Value=g.get("hero")), hunt)

    g.if_(g.f("LessEqual", A=g.native("get_attribute", out="value", attribute="health"), B=0.0), dies, lives)
    g.write(out(T), "Enemy")


def gem():
    g = Graph(header("Spins and bobs; the hero collects it by walking into it.", T, "Gem"))
    g.var("spin", "f32", 2.0, tooltip="Radians a second")
    g.var("age", "f32", 0.0)
    g.var("base_height", "f32", 0.0)
    g.var("initialized", "bool")
    g.temp("touched", "bool", "The hero overlaps it this frame")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    def first():
        g.set("initialized", True)
        g.set("base_height", g.part(g.native("location"), "Y"))

    g.if_(g.not_(g.get("initialized")), first)
    g.set("age", g.f("Add", A=g.get("age"), B=dt))
    g.call("set_rotation", rotation=g.pure("math.RotationY.quat", Angle=g.f("Multiply", A=g.get("age"), B=g.get("spin"))))
    g.call("set_location", location=g.make3(
        g.part(g.native("location"), "X"),
        g.f("Add", A=g.get("base_height"), B=g.f("Multiply", A=0.15, B=g.f("Sin", Value=g.f("Multiply", A=g.get("age"), B=3.0)))),
        g.part(g.native("location"), "Z")))
    g.set("touched", False)
    each = g.do("flow.ForEach", {"Array": g.native("overlaps")})
    g.pending = [(each, "LoopBody")]
    g.if_(g.pure("math.Equal.string", A=g.native("entity_name", entity=Out(each, "Element")), B="Hero"),
          lambda: g.set("touched", True))
    g.pending = [(each, "Completed")]

    def collect():
        g.add_global("gems", 1.0)
        g.call("play_sound", path="sounds/pickup.wav", volume=0.8)
        g.call("spawn_prefab", path="effects/sparkle.ron", position=g.native("location"))
        g.call("despawn")

    g.if_(g.get("touched"), collect)
    g.write(out(T), "Gem")


def hero():
    g = Graph(header("Runs where it faces, turns with the mouse, jumps, dodges and swings a sword.", T, "Hero"))
    g.var("move_speed", "f32", 5.0, tooltip="Metres a second")
    g.var("dodge_speed", "f32", 13.0, tooltip="Metres a second during a dodge")
    g.var("dodge_seconds", "f32", 0.25)
    g.var("dodge_stamina", "f32", 30.0, tooltip="Stamina a dodge needs")
    g.var("jump_speed", "f32", 6.0)
    g.var("gravity", "f32", 18.0)
    g.var("turn_speed", "f32", 2.5, tooltip="Radians a second the arrow keys and the stick turn")
    g.var("mouse_sensitivity", "f32", 0.0025)
    g.var("attack_interval", "f32", 0.45, tooltip="Seconds between swings")
    g.var("yaw", "f32", 0.0)
    g.var("vertical_velocity", "f32", 0.0)
    g.var("grounded", "bool")
    g.var("dodging", "f32", 0.0, tooltip="Seconds of the dodge left")
    g.var("attack_cooldown", "f32", 0.0, tooltip="Seconds until the next swing")
    g.var("spawn_point", "vec3")
    g.var("initialized", "bool")
    g.temp("x", "f32")
    g.temp("z", "f32")
    g.temp("speed", "f32")
    g.temp("length", "f32")
    g.temp("fallen", "bool")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    def first():
        g.set("initialized", True)
        g.set("spawn_point", g.native("location"))
        g.call("set_mouse_capture", captured=True)
        g.call("apply_effect", effect="third_person/stamina_regen.effect.ron", predicted=False)

    g.if_(g.not_(g.get("initialized")), first)

    def mouse_x():
        return g.part(g.native("mouse_delta"), "X", "vec2")

    g.set("yaw", g.f("Subtract",
                     A=g.f("Subtract", A=g.get("yaw"),
                           B=g.f("Multiply", A=g.f("Multiply", A=g.native("axis", name="Turn"), B=g.get("turn_speed")), B=dt)),
                     B=g.f("Multiply", A=mouse_x(), B=g.get("mouse_sensitivity"))),
          comment="Turn: the keys and the stick at a speed, the mouse by how far it moved; the camera rig follows behind")
    g.call("set_rotation", rotation=g.pure("math.RotationY.quat", Angle=g.get("yaw")))

    def sin():
        return g.f("Sin", Value=g.get("yaw"))

    def cos():
        return g.f("Cos", Value=g.get("yaw"))

    def dodge():
        g.call("apply_effect", effect="third_person/dodge_cost.effect.ron", predicted=False)
        g.set("dodging", g.get("dodge_seconds"))
        g.add_global("dodges", 1.0)
        g.call("play_sound", path="sounds/swing.wav", volume=0.5)

    g.if_(g.and_(g.and_(g.native("action_pressed", name="Dodge"), g.f("LessEqual", A=g.get("dodging"), B=0.0)),
                 g.f("GreaterEqual", A=g.native("get_attribute", out="value", attribute="stamina"), B=g.get("dodge_stamina"))),
          dodge, comment="Run where it faces; a dodge is a burst straight ahead, paid for in stamina")

    def dodging():
        g.set("dodging", g.f("Subtract", A=g.get("dodging"), B=dt))
        g.set("x", g.f("Negate", Value=sin()))
        g.set("z", g.f("Negate", Value=cos()))
        g.set("speed", g.get("dodge_speed"))

    def running():
        def forward():
            return g.native("axis", name="MoveForward")

        def right():
            return g.native("axis", name="MoveRight")

        g.set("x", g.f("Add", A=g.f("Multiply", A=g.f("Negate", Value=sin()), B=forward()),
                       B=g.f("Multiply", A=cos(), B=right())))
        g.set("z", g.f("Subtract", A=g.f("Multiply", A=g.f("Negate", Value=cos()), B=forward()),
                       B=g.f("Multiply", A=sin(), B=right())))
        g.set("speed", g.get("move_speed"))

    g.if_(g.f("Greater", A=g.get("dodging"), B=0.0), dodging, running)
    g.set("length", g.f("Sqrt", Value=g.f("Add", A=g.f("Multiply", A=g.get("x"), B=g.get("x")),
                                         B=g.f("Multiply", A=g.get("z"), B=g.get("z")))))

    def shorten():
        g.set("x", g.f("Divide", A=g.get("x"), B=g.get("length")))
        g.set("z", g.f("Divide", A=g.get("z"), B=g.get("length")))

    g.if_(g.f("Greater", A=g.get("length"), B=1.0), shorten)
    g.set("vertical_velocity", g.f("Subtract", A=g.get("vertical_velocity"), B=g.f("Multiply", A=g.get("gravity"), B=dt)))

    def jump():
        g.set("vertical_velocity", g.get("jump_speed"))
        g.call("play_sound", path="sounds/jump.wav", volume=0.5)

    g.if_(g.and_(g.get("grounded"), g.native("action_pressed", name="Jump")), jump)

    def stride():
        return g.f("Multiply", A=g.get("speed"), B=dt)

    moved = g.call("move_character", desired=g.make3(
        g.f("Multiply", A=g.get("x"), B=stride()),
        g.f("Multiply", A=g.get("vertical_velocity"), B=dt),
        g.f("Multiply", A=g.get("z"), B=stride())), delta_seconds=dt)
    g.set("grounded", Out(moved, "Result"))
    g.if_(g.and_(g.get("grounded"), g.f("Less", A=g.get("vertical_velocity"), B=0.0)),
          lambda: g.set("vertical_velocity", -1.0))

    g.set("attack_cooldown", g.f("Max", A=g.f("Subtract", A=g.get("attack_cooldown"), B=dt), B=0.0),
          comment="The sword: everything tagged Enemy in a sphere in front takes the cut")

    def swing():
        g.set("attack_cooldown", g.get("attack_interval"))
        g.add_global("swings", 1.0)
        g.call("play_sound", path="sounds/swing.wav", volume=0.7)
        g.call("play_animation", clip="Attack", blend_seconds=0.08, looping=False)
        centre = g.make3(g.f("Subtract", A=g.part(g.native("location"), "X"), B=g.f("Multiply", A=sin(), B=1.1)),
                         g.part(g.native("location"), "Y"),
                         g.f("Subtract", A=g.part(g.native("location"), "Z"), B=g.f("Multiply", A=cos(), B=1.1)))
        each = g.do("flow.ForEach", {"Array": g.native("overlap_sphere", center=centre, radius=1.1, mask=0)})
        g.pending = [(each, "LoopBody")]
        other = Out(each, "Element")

        def cut():
            g.call("apply_effect", entity=other, effect="third_person/slash.effect.ron", predicted=False)
            g.add_global("hits", 1.0)
            g.call("play_sound", path="sounds/hit.wav", volume=0.7)

        g.if_(g.native("has_tag", entity=other, tag="Enemy"), cut)
        g.pending = [(each, "Completed")]

    def animate():
        g.if_(g.f("Greater", A=g.get("length"), B=0.1),
              lambda: g.call("play_animation", clip="Run", blend_seconds=0.2, looping=True),
              lambda: g.call("play_animation", clip="Idle", blend_seconds=0.2, looping=True))

    g.if_(g.and_(g.native("action_pressed", name="Attack"), g.f("LessEqual", A=g.get("attack_cooldown"), B=0.0)),
          swing,
          lambda: g.if_(g.f("Less", A=g.get("attack_cooldown"), B=g.f("Subtract", A=g.get("attack_interval"), B=0.35)),
                        animate))

    g.set("fallen", g.f("Less", A=g.part(g.native("location"), "Y"), B=-10.0),
          comment="Out of health, or off the edge of the world: back to the start, healed")

    def respawn():
        g.call("set_location", location=g.get("spawn_point"))
        g.set("vertical_velocity", 0.0)
        g.call("set_attribute_base", attribute="health", value=100.0)
        g.add_global("deaths", 1.0)

    g.if_(g.pure("logic.Or", A=g.get("fallen"),
                 B=g.f("LessEqual", A=g.native("get_attribute", out="value", attribute="health"), B=0.0)), respawn)
    g.write(out(T), "Hero")


ALL = (courtyard, enemy, gem, hero)
