"""The co-op survival template's graphs: `Campfire`, `Director`, `Shade`, `Survivor` and `Tree`, as in
samples/starter_survival_rust/src/lib.rs. Written by generate_graphs.py."""

from __future__ import annotations

from common import CENTER, HINT, LEFT, PANEL, RIGHT, WHITE, header, out
from graphlib import Graph, Out

T = "survival"

SPOTS = [(15.0, 0.95, 0.0), (7.5, 0.95, -13.0), (-7.5, 0.95, -13.0),
         (-15.0, 0.95, 0.0), (-7.5, 0.95, 13.0), (7.5, 0.95, 13.0)]


def campfire():
    g = Graph(header("Burns: its fuel runs down (the effect survival/burn.effect.ron), and when it is gone "
                     "the night has won.", T, "Campfire"))
    g.var("lit", "bool")
    g.temp("fuel", "f32")

    g.event("event.Tick")

    def light():
        g.set("lit", True)
        g.call("apply_effect", effect="survival/burn.effect.ron", predicted=False)

    g.if_(g.not_(g.get("lit")), light)
    g.set("fuel", g.native("get_attribute", out="value", attribute="fuel"))
    g.set_global("fuel", g.pure("convert.f32.f64", Value=g.get("fuel")))

    def out_():
        g.set_global("fire_out", 1.0)
        g.call("play_sound", path="sounds/horn.wav", volume=0.8)

    g.if_(g.and_(g.f("LessEqual", A=g.get("fuel"), B=0.0), g.d("Less", A=g.glob("fire_out"), B=0.5)), out_)
    g.write(out(T), "Campfire")


def director():
    g = Graph(header("The day and the night, the shades, the second player, and the heads-up display.", T, "Director"))
    g.var("day_seconds", "f32", 10.0)
    g.var("night_seconds", "f32", 20.0)
    g.var("nights_to_win", "i32", 3, tooltip="Nights to live through to win")
    g.var("spawn_interval", "f32", 1.5, tooltip="Seconds between one shade and the next at night")
    g.var("clock", "f32", 0.0, tooltip="Seconds into the day or the night")
    g.var("night", "i32", 0)
    g.var("is_night", "bool")
    g.var("to_spawn", "i32", 0)
    g.var("spawn_timer", "f32", 0.0)
    g.var("spot", "i32", 0, tooltip="The place the last shade came from")
    g.var("joined", "bool", tooltip="Whether the second survivor has come in")
    g.var("started", "bool")
    g.temp("over", "bool")
    g.temp("left", "f32")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    def start():
        g.set("started", True)
        g.call("players_set_joining", on=True)

    g.if_(g.not_(g.get("started")), start)

    def join():
        g.set("joined", True)
        g.call("spawn_prefab", path="survival/survivor_two.ron", position=[2.0, 0.95, 3.0])

    g.if_(g.and_(g.not_(g.get("joined")), g.i("GreaterEqual", A=g.native("player_count"), B=2)), join,
          comment="A second pad that joins brings the second survivor in, beside the fire")
    g.set("over", g.pure("logic.Or", A=g.d("Greater", A=g.glob("fire_out"), B=0.5),
                         B=g.d("Greater", A=g.glob("won"), B=0.5)))

    def running():
        g.set("clock", g.f("Add", A=g.get("clock"), B=dt))

        def dusk():
            g.set("is_night", True)
            g.set("clock", 0.0)
            g.set("night", g.i("Add", A=g.get("night"), B=1))
            g.set("to_spawn", g.i("Add", A=2, B=g.i("Multiply", A=g.get("night"), B=2)))
            g.set("spawn_timer", 0.0)
            g.set_global("night", g.pure("convert.i32.f64", Value=g.get("night")))
            g.set_global("is_night", 1.0)
            g.call("play_sound", path="sounds/horn.wav", volume=0.6)

        def dawn():
            g.set("is_night", False)
            g.set("clock", 0.0)
            g.set_global("is_night", 0.0)

            def win():
                g.set_global("won", 1.0)
                g.call("play_sound", path="sounds/horn.wav", volume=0.9)

            g.if_(g.i("GreaterEqual", A=g.get("night"), B=g.get("nights_to_win")), win)

        g.if_(g.and_(g.not_(g.get("is_night")), g.f("GreaterEqual", A=g.get("clock"), B=g.get("day_seconds"))), dusk,
              lambda: g.if_(g.and_(g.get("is_night"), g.f("GreaterEqual", A=g.get("clock"), B=g.get("night_seconds"))),
                            dawn))

        def spawning():
            g.set("spawn_timer", g.f("Subtract", A=g.get("spawn_timer"), B=dt))

            def spawn():
                g.set("spawn_timer", g.get("spawn_interval"))
                g.set("to_spawn", g.i("Subtract", A=g.get("to_spawn"), B=1))
                g.set("spot", g.i("Modulo", A=g.i("Add", A=g.get("spot"), B=1), B=6))

                def at_spot(index):
                    if index == len(SPOTS) - 1:
                        g.call("spawn_prefab", path="survival/shade.ron", position=list(SPOTS[index]))
                        return
                    g.if_(g.i("Equal", A=g.get("spot"), B=index),
                          lambda: g.call("spawn_prefab", path="survival/shade.ron", position=list(SPOTS[index])),
                          lambda: at_spot(index + 1))

                at_spot(0)

            g.if_(g.f("LessEqual", A=g.get("spawn_timer"), B=0.0), spawn)

        g.if_(g.and_(g.get("is_night"), g.i("Greater", A=g.get("to_spawn"), B=0)), spawning)

    g.if_(g.not_(g.get("over")), running)

    # The heads-up display.
    def screen(axis):
        return g.part(g.native("ui_screen_size"), axis, "vec2")

    g.if_(g.get("is_night"),
          lambda: g.call("ui_rect", rect=g.make4(0.0, 0.0, screen("X"), screen("Y")), color=[0.02, 0.03, 0.1, 0.35]),
          comment="The heads-up display. At night the screen is darker, but for the fire's glow")
    g.call("ui_rect", rect=[20.0, 20.0, 320.0, 84.0], color=PANEL)
    g.call("ui_text", position=[36.0, 26.0], size=24.0, text="FIRE", color=[1.0, 0.7, 0.3, 1.0], align=LEFT)
    g.call("ui_rect", rect=[110.0, 32.0, 214.0, 16.0], color=[0.25, 0.1, 0.02, 0.9])
    fuel = g.pure("convert.f64.f32", Value=g.glob("fuel"))
    g.call("ui_rect", rect=g.make4(110.0, 32.0, g.f("Divide", A=g.f("Multiply", A=214.0, B=fuel), B=100.0), 16.0),
           color=[1.0, 0.55, 0.15, 1.0])

    def count(name):
        return g.pure("string.From.i32", Value=g.pure("convert.f64.i32", Value=g.glob(name)))

    g.call("ui_text", position=[36.0, 62.0], size=28.0, text=g.text("WOOD ", count("wood_0"), "   ", count("wood_1")),
           color=WHITE, align=LEFT)

    def when(word, number, seconds):
        g.set("left", g.f("Subtract", A=g.get(seconds), B=g.get("clock")))
        g.call("ui_text", position=g.make2(g.f("Add", A=screen("X"), B=-36.0), 24.0), size=34.0,
               text=g.text(word + " ", g.pure("string.From.i32", Value=number), "   ",
                           g.pure("string.From.i32", Value=g.pure("convert.f32.i32", Value=g.f("Ceil", Value=g.get("left"))))),
               color=WHITE, align=RIGHT)

    g.if_(g.get("is_night"),
          lambda: when("NIGHT", g.get("night"), "night_seconds"),
          lambda: when("DAY", g.i("Add", A=g.get("night"), B=1), "day_seconds"))

    def cx():
        return g.f("Multiply", A=screen("X"), B=0.5)

    def banner(text):
        g.call("ui_rect", rect=g.make4(g.f("Add", A=cx(), B=-280.0), 200.0, 560.0, 110.0), color=[0.0, 0.0, 0.0, 0.6])
        g.call("ui_text", position=g.make2(cx(), 214.0), size=64.0, text=text, color=WHITE, align=CENTER)

    g.if_(g.d("Greater", A=g.glob("won"), B=0.5), lambda: banner("DAWN. YOU LIVED."),
          lambda: g.if_(g.d("Greater", A=g.glob("fire_out"), B=0.5), lambda: banner("THE FIRE IS OUT")))
    g.call("ui_text", position=g.make2(24.0, g.f("Add", A=screen("Y"), B=-44.0)), size=22.0,
           text="WASD walk   E chop wood or feed the fire   Space strike   a second pad joins with Start",
           color=HINT, align=LEFT)
    g.write(out(T), "Director")


def shade():
    g = Graph(header("Goes for the fire and drains its fuel until it is driven off.", T, "Shade"))
    g.var("speed", "f32", 1.8, tooltip="Metres a second")
    g.var("drain_interval", "f32", 1.0, tooltip="Seconds between drains")
    g.var("cooldown", "f32", 0.0)
    g.temp("fire", "entity")
    g.temp("dx", "f32")
    g.temp("dz", "f32")
    g.temp("distance", "f32")
    g.temp("step", "f32")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    def dies():
        g.add_global("kills", 1.0)
        g.call("play_sound", path="sounds/enemy_die.wav", volume=0.7)
        g.call("spawn_prefab", path="effects/burst.ron", position=g.native("location"))
        g.call("despawn")

    def lives():
        g.set("cooldown", g.f("Max", A=g.f("Subtract", A=g.get("cooldown"), B=dt), B=0.0))
        g.set("fire", g.native("find_entity", name="Campfire"))

        def hunt():
            g.set("dx", g.f("Subtract", A=g.part(g.native("location", entity=g.get("fire")), "X"),
                            B=g.part(g.native("location"), "X")))
            g.set("dz", g.f("Subtract", A=g.part(g.native("location", entity=g.get("fire")), "Z"),
                            B=g.part(g.native("location"), "Z")))
            g.set("distance", g.f("Sqrt", Value=g.f("Add", A=g.f("Multiply", A=g.get("dx"), B=g.get("dx")),
                                                   B=g.f("Multiply", A=g.get("dz"), B=g.get("dz")))))
            g.if_(g.f("Greater", A=g.get("distance"), B=2.0),
                  lambda: g.set("step", g.f("Divide", A=g.f("Multiply", A=g.get("speed"), B=dt), B=g.get("distance"))),
                  lambda: g.set("step", 0.0))
            g.call("move_character", desired=g.make3(g.f("Multiply", A=g.get("dx"), B=g.get("step")),
                                                     g.f("Multiply", A=-2.0, B=dt),
                                                     g.f("Multiply", A=g.get("dz"), B=g.get("step"))),
                   delta_seconds=dt)
            g.if_(g.f("Greater", A=g.get("step"), B=0.0),
                  lambda: g.call("play_animation", clip="Run", blend_seconds=0.2, looping=True),
                  lambda: g.call("play_animation", clip="Attack", blend_seconds=0.2, looping=True))
            g.if_(g.f("Greater", A=g.get("distance"), B=0.01),
                  lambda: g.call("set_rotation", rotation=g.pure("math.RotationY.quat", Angle=g.f(
                      "Atan2", Y=g.f("Negate", Value=g.get("dx")), X=g.f("Negate", Value=g.get("dz"))))))

            def drain():
                g.set("cooldown", g.get("drain_interval"))
                g.call("apply_effect", entity=g.get("fire"), effect="survival/drain.effect.ron", predicted=False)
                g.add_global("drains", 1.0)

            g.if_(g.and_(g.and_(g.f("LessEqual", A=g.get("distance"), B=2.2),
                                g.f("LessEqual", A=g.get("cooldown"), B=0.0)),
                         g.d("Less", A=g.glob("fire_out"), B=0.5)), drain)

        g.if_(g.pure("entity.IsValid", Value=g.get("fire")), hunt)

    g.if_(g.f("LessEqual", A=g.native("get_attribute", out="value", attribute="health"), B=0.0), dies, lives)
    g.write(out(T), "Shade")


def survivor():
    g = Graph(header("One player: walks, chops wood, puts it on the fire, and strikes shades.", T, "Survivor"))
    g.var("player", "i32", -1, tooltip="The local player it answers to; -1 for whoever is playing alone")
    g.var("move_speed", "f32", 5.0, tooltip="Metres a second")
    g.var("action_interval", "f32", 0.5, tooltip="Seconds between one chop, feed or strike and the next")
    g.var("wood_max", "i32", 4, tooltip="Wood it can carry")
    g.var("wood", "i32", 0)
    g.var("face_x", "f32", 0.0, tooltip="Which way it faces: a unit vector on the ground")
    g.var("face_z", "f32", -1.0)
    g.var("cooldown", "f32", 0.0)
    g.temp("who", "i32", "The player it reads this frame; -1 for every device together")
    g.temp("over", "bool")
    g.temp("x", "f32")
    g.temp("z", "f32")
    g.temp("length", "f32")
    g.temp("at", "vec3")
    g.temp("fire", "entity")
    g.temp("fx", "f32")
    g.temp("fz", "f32")
    g.temp("chopped", "bool")
    g.temp("pressed_interact", "bool")
    g.temp("pressed_attack", "bool")

    tick = g.event("event.Tick")
    dt = Out(tick, "DeltaSeconds")

    # Who this survivor answers to: its own player; or, with two at the fire, the first survivor
    # is player 0; alone, every device together.
    g.if_(g.i("GreaterEqual", A=g.get("player"), B=0), lambda: g.set("who", g.get("player")),
          lambda: g.if_(g.i("GreaterEqual", A=g.native("player_count"), B=2), lambda: g.set("who", 0),
                        lambda: g.set("who", -1)),
          comment="Who it answers to: its own player; with two at the fire the first is player 0; alone, every device")
    g.set("over", g.pure("logic.Or", A=g.d("Greater", A=g.glob("fire_out"), B=0.5),
                         B=g.d("Greater", A=g.glob("won"), B=0.5)))

    def read_axis(var, name, negate):
        def own():
            value = g.native("player_axis", player=g.get("who"), axis=name)
            g.set(var, g.f("Negate", Value=value) if negate else value)

        def everyone():
            value = g.native("axis", name=name)
            g.set(var, g.f("Negate", Value=value) if negate else value)

        g.if_(g.i("GreaterEqual", A=g.get("who"), B=0), own, everyone)

    read_axis("x", "MoveRight", False)
    read_axis("z", "MoveForward", True)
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

    def face():
        g.set("face_x", g.f("Divide", A=g.get("x"), B=g.get("length")))
        g.set("face_z", g.f("Divide", A=g.get("z"), B=g.get("length")))
        g.call("set_rotation", rotation=g.pure("math.RotationY.quat", Angle=g.f(
            "Atan2", Y=g.f("Negate", Value=g.get("face_x")), X=g.f("Negate", Value=g.get("face_z")))))

    g.if_(g.f("Greater", A=g.get("length"), B=0.1), face)

    g.set("cooldown", g.f("Max", A=g.f("Subtract", A=g.get("cooldown"), B=dt), B=0.0))
    g.set("at", g.native("location"))

    # The buttons of the player it answers to, read once.
    for name in ("Interact", "Attack"):
        var = "pressed_" + name.lower()
        g.if_(g.i("GreaterEqual", A=g.get("who"), B=0),
              lambda var=var, name=name: g.set(var, g.native("player_action_pressed", player=g.get("who"), action=name)),
              lambda var=var, name=name: g.set(var, g.native("action_pressed", name=name)))

    def pressed(name):
        return g.get("pressed_" + name.lower())

    def interact():
        g.set("cooldown", g.get("action_interval"))
        g.set("fire", g.native("find_entity", name="Campfire"))
        g.set("fx", g.f("Subtract", A=g.part(g.native("location", entity=g.get("fire")), "X"), B=g.part(g.get("at"), "X")))
        g.set("fz", g.f("Subtract", A=g.part(g.native("location", entity=g.get("fire")), "Z"), B=g.part(g.get("at"), "Z")))
        near = g.and_(g.pure("entity.IsValid", Value=g.get("fire")),
                      g.f("LessEqual", A=g.f("Add", A=g.f("Multiply", A=g.get("fx"), B=g.get("fx")),
                                             B=g.f("Multiply", A=g.get("fz"), B=g.get("fz"))), B=9.0))

        def feed():
            g.set("wood", g.i("Subtract", A=g.get("wood"), B=1))
            g.call("apply_effect", entity=g.get("fire"), effect="survival/log.effect.ron", predicted=False)
            g.add_global("logs", 1.0)
            g.call("play_sound", path="sounds/pickup.wav", volume=0.6)

        def chop():
            g.set("chopped", False)
            each = g.do("flow.ForEach", {"Array": g.native("overlap_sphere", center=g.get("at"), radius=1.6, mask=0)})
            g.pending = [(each, "LoopBody")]
            other = Out(each, "Element")

            def blow():
                g.set("chopped", True)
                g.call("apply_effect", entity=other, effect="survival/chop.effect.ron", predicted=False)

            g.if_(g.and_(g.not_(g.get("chopped")), g.native("has_tag", entity=other, tag="Tree")), blow)
            g.pending = [(each, "Completed")]

            def carry():
                g.set("wood", g.i("Add", A=g.get("wood"), B=1))
                g.add_global("chops", 1.0)
                g.call("play_sound", path="sounds/hit.wav", volume=0.7)

            g.if_(g.get("chopped"), carry)

        g.if_(g.and_(near, g.i("Greater", A=g.get("wood"), B=0)), feed,
              lambda: g.if_(g.i("Less", A=g.get("wood"), B=g.get("wood_max")), chop))

    g.if_(g.and_(g.and_(g.not_(g.get("over")), g.f("LessEqual", A=g.get("cooldown"), B=0.0)), pressed("Interact")),
          interact)

    def strike():
        g.set("cooldown", g.get("action_interval"))
        g.call("play_sound", path="sounds/swing.wav", volume=0.6)
        centre = g.make3(g.f("Add", A=g.part(g.get("at"), "X"), B=g.f("Multiply", A=g.get("face_x"), B=1.0)),
                         g.part(g.get("at"), "Y"),
                         g.f("Add", A=g.part(g.get("at"), "Z"), B=g.f("Multiply", A=g.get("face_z"), B=1.0)))
        each = g.do("flow.ForEach", {"Array": g.native("overlap_sphere", center=centre, radius=1.3, mask=0)})
        g.pending = [(each, "LoopBody")]
        other = Out(each, "Element")

        def hurt():
            g.call("apply_effect", entity=other, effect="survival/strike.effect.ron", predicted=False)
            g.add_global("hits", 1.0)

        g.if_(g.native("has_tag", entity=other, tag="Enemy"), hurt)
        g.pending = [(each, "Completed")]

    g.if_(g.and_(g.and_(g.not_(g.get("over")), g.f("LessEqual", A=g.get("cooldown"), B=0.0)), pressed("Attack")),
          strike)
    g.call("set_global", name=g.text("wood_", g.pure("string.From.i32", Value=g.i("Max", A=g.get("player"), B=0))),
           value=g.pure("convert.i32.f64", Value=g.get("wood")))
    g.write(out(T), "Survivor")


def tree():
    g = Graph(header("A tree to chop: it falls when its wood (an attribute) is gone.", T, "Tree"))
    g.var("felled", "bool")

    g.event("event.Tick")

    def fall():
        g.set("felled", True)
        g.call("play_sound", path="sounds/break.wav", volume=0.8)
        here = g.native("location")
        g.call("spawn_prefab", path="effects/dust.ron",
               position=g.make3(g.part(here, "X"), g.f("Add", A=g.part(g.native("location"), "Y"), B=1.0),
                                g.part(g.native("location"), "Z")))
        g.call("despawn")

    g.if_(g.and_(g.not_(g.get("felled")),
                 g.f("LessEqual", A=g.native("get_attribute", out="value", attribute="wood"), B=0.0)), fall)
    g.write(out(T), "Tree")


ALL = (campfire, director, shade, survivor, tree)
