# ADR 0038: A camera set the way a camera is set

- **Status:** Accepted
- **Date:** 2026-09-18

## Context
The renderer has lit in real units since it had lights: the kilolux for a directional light,
lumens and candela for the others. The *camera* was the one part of that chain still in
arbitrary units — a field of view in degrees and an `exposure` multiplier someone turned until
the picture looked right. So a scene lit from a real sun and a real lamp still had to have its
exposure dialled in by hand, and nothing in the scene could tell you whether the number was
right.

That matters beyond tidiness, because three of this phase's effects have no meaning without it.
Depth of field is a lens formula: the circle a point images to depends on the aperture, the
focal length and where the lens is focused, and a blur radius that is a curve over distance is
not a focus pull however carefully it is tuned. Motion blur is the shutter, literally: how much
of the frame it is open for is how far a thing moving smears. And auto-exposure has to move
towards *something*, which is middle grey, which is a luminance, which needs the renderer's unit
to be worth a real one.

## Decision

### `physical` is an optional section, and a camera without one is unchanged
`CameraDesc::physical` holds aperture, shutter, ISO, focal length, sensor height, focus distance
and exposure compensation. A camera without the section has a field of view and nothing else and
renders exactly as it did. With the section, **the lens and the sensor decide the field of
view** and `fov_degrees` is ignored, because a 35 mm lens on a full-frame sensor already says
what the field of view is and having two sources for it means having them disagree.

### One constant ties the renderer's unit to a real one
`LUMINANCE_PER_UNIT = 1000/π` cd/m². The renderer's light unit is the kilolux and its shading
folds a Lambertian surface's 1/π into the light rather than the surface, so a white surface under
one kilolux is exactly 1.0 in the HDR buffer; in the world that surface is 1000/π cd/m², and
that is the number the photographic EV scale is defined against. Everything crossing between the
two multiplies by it. Without it a physical camera set for a real scene is about seven stops out,
which reads as "the physical mode is broken" rather than as a missing unit conversion.

Middle grey is 0.18, not the 0.104 that the standard-output-sensitivity formula a real camera
uses would give. 0.18 is the key value renderers have used since Reinhard and it is what "an 18 %
grey card reads 0.18" means; matching the ISO formula exactly would make every existing scene
about three quarters of a stop darker in exchange for a number nobody reads.

### Three exposure modes, and the old one is still first
`Manual` is the multiplier, which is what every scene had and what a scene saying `exposure: 1.0`
still gets byte for byte. `Physical` works it out from aperture, shutter and ISO. `Auto` meters
the frame.

### The meter is on the GPU and stays there
A histogram of log luminance in a compute shader on Full, an average of the smallest bloom mip in
a fragment shader on Downlevel, both ending in a 1×1 texture the composite reads. **Nothing is
read back.** A readback of the frame's brightness is a stall of a frame or two at best and a
source of nondeterminism at worst, and the adaptation is advanced by the frame's clamped delta
rather than by a wall clock, so a replay settles on the same value every run. Speeds differ by
direction, because an eye opens up more slowly than it stops down.

### Gameplay focuses the camera, and that is what ABI 1.10 is for
`camera_set_focus_distance` and `camera_set_exposure_compensation` take an entity and a number,
and fail where the entity has no camera or its camera has no `physical` section — a lens that
does not exist cannot be focused. A focus pull is the first of those called every tick with a
number that moves, which is what the villa sample's `Photographer` does. Nothing else about the
lens is settable from gameplay: the rest of it is a property of the camera rather than of the
shot, and the scene and the volumes are where those belong.

## Consequences
`fov_degrees` being ignored under a `physical` section is the one surprise in this, and the
inspector answers it directly: the physical block prints the vertical field of view the lens and
sensor come to, and the exposure value of the aperture and shutter, under the numbers that set
them. Both are derived, so they are text rather than another row to edit.

## Alternatives considered
- **Keeping the multiplier only, and giving depth of field a distance curve.** Cheaper, and a
  focus pull tuned that way does not look like one; the near and far blur are not symmetric and
  the asymmetry is the lens.
- **Metering on the CPU from a readback.** A stall, and a replay that depends on when the
  readback landed. The 1×1 texture costs a texture fetch in the composite and nothing else.
- **Matching the ISO standard's 0.104 middle grey.** Correct for a camera, and three quarters of
  a stop of gratuitous change to every existing scene.
- **Letting `fov_degrees` and the lens both apply, the narrower winning.** Two sources of truth
  that disagree at the worst moment. Ignoring one and saying so in the inspector is the smaller
  surprise.
- **A full exposure ABI — setting aperture, shutter and ISO from gameplay.** The two setters
  cover the two things a shot does. The rest is the camera, and a scene or a volume is where a
  camera is configured.
