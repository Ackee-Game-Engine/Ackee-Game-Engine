"""The top-down template's graphs: `Arena`, `Bolt`, `Drone` and `Ranger`, as in
samples/starter_top_down_rust/src/lib.rs. Written by generate_graphs.py."""

from __future__ import annotations

from common import CENTER, GOLD, HINT, LEFT, PANEL, RIGHT, WHITE, header, out
from graphlib import Graph, Out

T = "top_down"

GATES = [(0.0, 0.9, -13.5), (13.5, 0.9, 0.0), (0.0, 0.9, 13.5), (-13.5, 0.9, 0.0)]


def arena():
    g = Graph(header("The waves, and the heads-up display.", T, "Arena"))
    g.var("spawn_interval", "f32", 0.8, tooltip="Seconds between one drone and the next in a wave")
    g.var("rest_seconds", "f32", 2.5, tooltip="Seconds between the last drone of a wave going and the next wave")
    g.var("wave", "i32", 0)
    g.var("to_spawn", "i32", 0, tooltip="Drones of this wave still to come in")
    g.var("spawn_timer", "f32", 0.0)
    g.var("rest", "f32", 1.0, tooltip="Seconds until the next wave, once the arena is empty")
    g.var("gate", "i32", 0, tooltip="The gate the last drone came in at")
    g.var("over", "bool")
    g.temp("ranger", "entity")
    g.temp("health", "f32")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")
    g.set("ranger", g.native("find_entity", name="Ranger"))
    g.if_(g.pure("entity.IsValid", Value=g.get("ranger")),
          lambda: g.set("health", g.native("get_attribute", out="value", entity=g.get("ranger"), attribute="health")),
          lambda: g.set("health", 0.0))

    def running():
        def overrun():
            g.set("over", True)
            g.set_global("game_over", 1.0)
            g.call("play_sound", path="sounds/horn.wav", volume=0.8)

        def spawning():
            g.set("spawn_timer", g.f("Subtract", A=g.get("spawn_timer"), B=dt))

            def spawn():
                g.set("spawn_timer", g.get("spawn_interval"))
                g.set("to_spawn", g.i("Subtract", A=g.get("to_spawn"), B=1))
                g.set("gate", g.i("Modulo", A=g.i("Add", A=g.get("gate"), B=1), B=4))

                def at_gate(index):
                    if index == len(GATES) - 1:
                        g.call("spawn_prefab", path="top_down/drone.ron", position=list(GATES[index]))
                        return
                    g.if_(g.i("Equal", A=g.get("gate"), B=index),
                          lambda: g.call("spawn_prefab", path="top_down/drone.ron", position=list(GATES[index])),
                          lambda: at_gate(index + 1))

                at_gate(0)
                g.add_global("alive", 1.0)

            g.if_(g.f("LessEqual", A=g.get("spawn_timer"), B=0.0), spawn)

        def resting():
            g.set("rest", g.f("Subtract", A=g.get("rest"), B=dt))

            def next_wave():
                g.set("rest", g.get("rest_seconds"))
                g.set("wave", g.i("Add", A=g.get("wave"), B=1))
                g.set("to_spawn", g.i("Add", A=2, B=g.i("Multiply", A=g.get("wave"), B=2)))
                g.set("spawn_timer", 0.0)
                g.set_global("wave", g.pure("convert.i32.f64", Value=g.get("wave")))
                g.call("play_sound", path="sounds/horn.wav", volume=0.5)

            g.if_(g.f("LessEqual", A=g.get("rest"), B=0.0), next_wave)

        g.if_(g.f("LessEqual", A=g.get("health"), B=0.0), overrun,
              lambda: g.if_(g.i("Greater", A=g.get("to_spawn"), B=0), spawning,
                            lambda: g.if_(g.d("LessEqual", A=g.glob("alive"), B=0.0), resting)))

    g.if_(g.not_(g.get("over")), running,
          lambda: g.if_(g.native("action_pressed", name="Restart"), lambda: g.call("reload_scene")))

    def screen(axis):
        return g.part(g.native("ui_screen_size"), axis, "vec2")

    def cx():
        return g.f("Multiply", A=screen("X"), B=0.5)

    g.call("ui_rect", rect=[20.0, 20.0, 320.0, 56.0], color=PANEL, comment="The heads-up display")
    g.call("ui_rect", rect=[36.0, 38.0, 288.0, 20.0], color=[0.25, 0.05, 0.05, 0.9])
    g.call("ui_rect", rect=g.make4(36.0, 38.0, g.f("Divide", A=g.f("Multiply", A=288.0, B=g.get("health")), B=100.0), 20.0),
           color=[0.85, 0.15, 0.12, 1.0])
    g.call("ui_text", position=g.make2(cx(), 24.0), size=40.0,
           text=g.text("WAVE ", g.pure("string.From.i32", Value=g.get("wave"))), color=WHITE, align=CENTER)
    g.call("ui_text", position=g.make2(g.f("Add", A=screen("X"), B=-36.0), 24.0), size=34.0,
           text=g.text("SCORE ", g.pure("string.From.i32", Value=g.pure("convert.f64.i32", Value=g.glob("score")))),
           color=GOLD, align=RIGHT)

    def banner():
        g.call("ui_rect", rect=g.make4(g.f("Add", A=cx(), B=-260.0), 200.0, 520.0, 150.0), color=[0.0, 0.0, 0.0, 0.6])
        g.call("ui_text", position=g.make2(cx(), 214.0), size=64.0, text="OVERRUN", color=WHITE, align=CENTER)
        g.call("ui_text", position=g.make2(cx(), 296.0), size=28.0, text="press R to try again",
               color=[1.0, 1.0, 1.0, 0.8], align=CENTER)

    g.if_(g.get("over"), banner)
    g.call("ui_text", position=g.make2(24.0, g.f("Add", A=screen("Y"), B=-44.0)), size=22.0,
           text="WASD move   arrows aim and fire   click or Space fire ahead", color=HINT, align=LEFT)
    g.write(out(T), "Arena")


def bolt():
    g = Graph(header("Flies the way the ranger aimed, hurts the first enemy it touches, and stops at anything "
                     "solid or when its life runs out.", T, "Bolt"))
    g.var("speed", "f32", 18.0, tooltip="Metres a second")
    g.var("life", "f32", 1.2, tooltip="Seconds it flies before it fizzles out")
    g.var("dir_x", "f32", 0.0)
    g.var("dir_z", "f32", 0.0)
    g.var("started", "bool")
    g.temp("hit", "bool")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    def first():
        g.set("started", True, comment="Which way to fly: where the ranger aims (it publishes its aim every frame)")
        g.set("dir_x", g.pure("convert.f64.f32", Value=g.glob("aim_x")))
        g.set("dir_z", g.pure("convert.f64.f32", Value=g.glob("aim_z")))

    g.if_(g.not_(g.get("started")), first)
    g.set("life", g.f("Subtract", A=g.get("life"), B=dt))

    def step():
        return g.f("Multiply", A=g.get("speed"), B=dt)

    g.call("set_location", location=g.make3(
        g.f("Add", A=g.part(g.native("location"), "X"), B=g.f("Multiply", A=g.get("dir_x"), B=step())),
        g.part(g.native("location"), "Y"),
        g.f("Add", A=g.part(g.native("location"), "Z"), B=g.f("Multiply", A=g.get("dir_z"), B=step()))))
    g.set("hit", False)
    each = g.do("flow.ForEach", {"Array": g.native("overlaps")})
    g.pending = [(each, "LoopBody")]
    other = Out(each, "Element")

    def strike():
        g.call("apply_effect", entity=other, effect="top_down/bolt.effect.ron", predicted=False)
        g.add_global("hits", 1.0)
        g.set("hit", True)

    g.if_(g.and_(g.native("has_tag", entity=other, tag="Enemy"), g.not_(g.get("hit"))), strike,
          lambda: g.if_(g.native("has_tag", entity=other, tag="Solid"), lambda: g.set("hit", True)))
    g.pending = [(each, "Completed")]

    def burst():
        g.call("spawn_prefab", path="effects/sparks.ron", position=g.native("location"))
        g.call("despawn")

    g.if_(g.get("hit"), burst,
          lambda: g.if_(g.f("LessEqual", A=g.get("life"), B=0.0), lambda: g.call("despawn")))
    g.write(out(T), "Bolt")


def drone():
    g = Graph(header("Homes in on the ranger and hurts it by touch.", T, "Drone"))
    g.var("speed", "f32", 3.0, tooltip="Metres a second")
    g.var("touch_interval", "f32", 0.8, tooltip="Seconds between touches")
    g.var("points", "i32", 10)
    g.var("cooldown", "f32", 0.0)
    g.temp("ranger", "entity")
    g.temp("dx", "f32")
    g.temp("dz", "f32")
    g.temp("distance", "f32")
    g.temp("step", "f32")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    def dies():
        g.add_global("kills", 1.0)
        g.add_global("score", g.pure("convert.i32.f64", Value=g.get("points")))
        g.add_global("alive", -1.0)
        g.call("play_sound", path="sounds/enemy_die.wav", volume=0.7)
        g.call("spawn_prefab", path="effects/burst.ron", position=g.native("location"))
        g.call("despawn")

    def lives():
        g.set("cooldown", g.f("Max", A=g.f("Subtract", A=g.get("cooldown"), B=dt), B=0.0))
        g.set("ranger", g.native("find_entity", name="Ranger"))

        def hunt():
            g.set("dx", g.f("Subtract", A=g.part(g.native("location", entity=g.get("ranger")), "X"),
                            B=g.part(g.native("location"), "X")))
            g.set("dz", g.f("Subtract", A=g.part(g.native("location", entity=g.get("ranger")), "Z"),
                            B=g.part(g.native("location"), "Z")))
            g.set("distance", g.f("Sqrt", Value=g.f("Add", A=g.f("Multiply", A=g.get("dx"), B=g.get("dx")),
                                                   B=g.f("Multiply", A=g.get("dz"), B=g.get("dz")))))
            g.if_(g.f("Greater", A=g.get("distance"), B=0.9),
                  lambda: g.set("step", g.f("Divide", A=g.f("Multiply", A=g.get("speed"), B=dt), B=g.get("distance"))),
                  lambda: g.set("step", 0.0))
            g.call("move_character", desired=g.make3(g.f("Multiply", A=g.get("dx"), B=g.get("step")),
                                                     g.f("Multiply", A=-2.0, B=dt),
                                                     g.f("Multiply", A=g.get("dz"), B=g.get("step"))),
                   delta_seconds=dt)
            g.if_(g.f("Greater", A=g.get("distance"), B=0.01),
                  lambda: g.call("set_rotation", rotation=g.pure("math.RotationY.quat", Angle=g.f(
                      "Atan2", Y=g.f("Negate", Value=g.get("dx")), X=g.f("Negate", Value=g.get("dz"))))))

            def touch():
                g.set("cooldown", g.get("touch_interval"))
                g.call("apply_effect", entity=g.get("ranger"), effect="top_down/touch.effect.ron", predicted=False)
                g.add_global("hurts", 1.0)
                g.call("play_sound", path="sounds/hurt.wav", volume=0.7)

            g.if_(g.and_(g.and_(g.f("LessEqual", A=g.get("distance"), B=1.1),
                                g.f("LessEqual", A=g.get("cooldown"), B=0.0)),
                         g.d("Less", A=g.glob("game_over"), B=0.5)), touch)

        g.if_(g.pure("entity.IsValid", Value=g.get("ranger")), hunt)

    g.if_(g.f("LessEqual", A=g.native("get_attribute", out="value", attribute="health"), B=0.0), dies, lives)
    g.write(out(T), "Drone")


def ranger():
    g = Graph(header("Moves with WASD or the left stick; aims with the arrow keys or the right stick and fires "
                     "while aiming, or fires the way it faces with the button.", T, "Ranger"))
    g.var("move_speed", "f32", 6.0, tooltip="Metres a second")
    g.var("fire_interval", "f32", 0.18, tooltip="Seconds between bolts")
    g.var("aim_x", "f32", 0.0, tooltip="Which way it aims: a unit vector on the ground")
    g.var("aim_z", "f32", -1.0)
    g.var("cooldown", "f32", 0.0)
    g.temp("x", "f32")
    g.temp("z", "f32")
    g.temp("length", "f32")
    g.temp("ax", "f32")
    g.temp("az", "f32")
    g.temp("aim", "f32")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    def play():
        g.set("x", g.native("axis", name="MoveRight"), comment="Move on the ground, at most at full speed on a diagonal")
        g.set("z", g.f("Negate", Value=g.native("axis", name="MoveForward")))
        g.set("length", g.f("Sqrt", Value=g.f("Add", A=g.f("Multiply", A=g.get("x"), B=g.get("x")),
                                             B=g.f("Multiply", A=g.get("z"), B=g.get("z")))))

        def shorten():
            g.set("x", g.f("Divide", A=g.get("x"), B=g.get("length")))
            g.set("z", g.f("Divide", A=g.get("z"), B=g.get("length")))

        g.if_(g.f("Greater", A=g.get("length"), B=1.0), shorten)

        def stride():
            return g.f("Multiply", A=g.get("move_speed"), B=dt)

        g.call("move_character", desired=g.make3(g.f("Multiply", A=g.get("x"), B=stride()),
                                                 g.f("Multiply", A=-2.0, B=dt),
                                                 g.f("Multiply", A=g.get("z"), B=stride())), delta_seconds=dt)
        g.if_(g.f("Greater", A=g.get("length"), B=0.1),
              lambda: g.call("play_animation", clip="Run", blend_seconds=0.2, looping=True),
              lambda: g.call("play_animation", clip="Idle", blend_seconds=0.2, looping=True))

        g.set("ax", g.native("axis", name="AimRight"), comment="Aim where the right hand points; with nothing there, where it walks")
        g.set("az", g.f("Negate", Value=g.native("axis", name="AimForward")))
        g.set("aim", g.f("Sqrt", Value=g.f("Add", A=g.f("Multiply", A=g.get("ax"), B=g.get("ax")),
                                          B=g.f("Multiply", A=g.get("az"), B=g.get("az")))))

        def aiming():
            g.set("aim_x", g.f("Divide", A=g.get("ax"), B=g.get("aim")))
            g.set("aim_z", g.f("Divide", A=g.get("az"), B=g.get("aim")))

        def walking():
            g.set("aim_x", g.f("Divide", A=g.get("x"), B=g.get("length")))
            g.set("aim_z", g.f("Divide", A=g.get("z"), B=g.get("length")))

        g.if_(g.f("Greater", A=g.get("aim"), B=0.3), aiming,
              lambda: g.if_(g.f("Greater", A=g.get("length"), B=0.1), walking))
        g.call("set_rotation", rotation=g.pure("math.RotationY.quat", Angle=g.f(
            "Atan2", Y=g.f("Negate", Value=g.get("aim_x")), X=g.f("Negate", Value=g.get("aim_z")))))
        g.set_global("aim_x", g.pure("convert.f32.f64", Value=g.get("aim_x")))
        g.set_global("aim_z", g.pure("convert.f32.f64", Value=g.get("aim_z")))

        g.set("cooldown", g.f("Max", A=g.f("Subtract", A=g.get("cooldown"), B=dt), B=0.0),
              comment="Fire while aiming, or while the button is held")

        def fire():
            g.set("cooldown", g.get("fire_interval"))
            g.call("spawn_prefab", path="top_down/bolt.ron", position=g.make3(
                g.f("Add", A=g.part(g.native("location"), "X"), B=g.f("Multiply", A=g.get("aim_x"), B=0.8)),
                g.f("Add", A=g.part(g.native("location"), "Y"), B=0.2),
                g.f("Add", A=g.part(g.native("location"), "Z"), B=g.f("Multiply", A=g.get("aim_z"), B=0.8))))
            g.add_global("shots", 1.0)
            g.call("play_sound", path="sounds/shoot.wav", volume=0.5)

        g.if_(g.and_(g.pure("logic.Or", A=g.f("Greater", A=g.get("aim"), B=0.3), B=g.native("action_down", name="Fire")),
                     g.f("LessEqual", A=g.get("cooldown"), B=0.0)), fire)

    g.if_(g.d("Greater", A=g.glob("game_over"), B=0.5), None, play)
    g.write(out(T), "Ranger")


ALL = (arena, bolt, drone, ranger)
