# ADR 0134: ASTC in the cook

- **Status:** Accepted
- **Date:** 2026-12-03
- **Builds on:** [ADR 0119](0119-textures-and-meshes-for-small-cards.md) (the small-texture
  setting and BC1's trial), [ADR 0138](0138-store-readiness.md) (the reference devices)
- **Part of:** the mobile rendering and cook row of the roadmap's ADR table (Phase 100A9 to
  100A12); ETC2 for Android's GLES phones is Phase 100B7's and follows the same rules

## Context

iPhones and iPads have no BC formats. Every GPU Apple ships reads ASTC, and Android's Vulkan
phones nearly all do. A cook for a phone has to write ASTC, and it has to keep the cook's two
rules: the cook is pure Rust, and the same input cooks to the same bytes on every machine.

The established ASTC encoders (Arm's `astcenc`, Intel's ISPC kernels) are C, C++ or ISPC. The
roadmap left two choices: a pure-Rust encoder, written for Ackee or adopted after a licence
review, or encoding at import time, where C and C++ are allowed, with the result cached.

## Decision

1. **A pure-Rust encoder, written for Ackee** (`ackee_asset::astc`). Import-time encoding
   would make the cooked bytes depend on the importing machine's build of a C library, and the
   derived-data cache would have to carry them between machines that cannot remake them. No
   pure-Rust encoder with a usable licence and the quality needed was found.
2. **What it writes is a subset of LDR ASTC that every decoder reads:** 2D blocks with one
   partition, endpoints as RGB (mode 8) or RGBA (mode 12) direct, one or two weight planes,
   and the weight grids and ranges a block size needs. Every candidate is tried and the one
   with the lowest error kept: a line through the block's colours, the weights fitted to the
   grid, then the endpoints refitted by least squares to the quantized weights. A second weight
   plane gives one channel weights of its own, which a normal map's independent X and Y need.
3. **Block sizes follow the BC encoding a texture would get,** so a texture's kind decides its
   format in one place:

   | Desktop | Phone | Bits a texel |
   |---|---|---|
   | BC7, BC5 | ASTC 4×4 | 8 |
   | BC1, BC4 | ASTC 8×8 where it holds BC1's floor (35 dB), else 4×4 | 2 or 8 |
   | BC6H | RGBA16F | 64 |

   Sizes between 4×4 and 8×8 (5×5, 6×6) are left out: wgpu requires a texture's size to be a
   whole number of blocks, and only 4 and 8 divide the power-of-two sizes textures have. 8×8 is
   tried only where both sides are multiples of 8. HDR ASTC is not written: not every Apple GPU
   reads it, so sky and HDR textures stay half floats.
4. **One switch:** `CookOptions::textures_for_phones`, which `ackee package --target ios` sets.
   A desktop cook's settings key is unchanged, so its cache and bytes are what they were. The
   renderer uploads ASTC where the adapter has it and decodes it to RGBA8 on the CPU where not,
   so a phone pack still opens in a desktop editor.
5. **Held to the hardware, not only to itself.** A test draws the encoder's blocks through a
   real GPU's ASTC decoder and compares them with `astc::decode_block`, in linear and sRGB, 4×4
   and 8×8, two planes included; it runs on Apple silicon and skips where the adapter has no
   ASTC.

## Consequences

- Measured on the platformer's character textures: colour at 46 dB against 38 needed; a
  normal map at 34 dB, about 3 dB under BC5's 37; occlusion asked to be smallest stays 4×4
  because 8×8 blurs its creases (28 dB). A smooth map does get 8×8.
- Normal maps are the gap. The next step is luminance-alpha endpoints (mode 4) with the normal's
  X in alpha and Y in the colour channels, read through a shader swizzle, which is what
  `astcenc`'s normal mode does; it changes the material shader, so it waits for a game that
  needs it.
- The encoder is slower than BC's: every candidate block mode is tried. Bands of rows encode
  in parallel, and the cook's derived-data cache keeps a texture from being encoded twice.
- ETC2 (100B7) will take the same shape: another `TextureTarget`, its own encoder, its own
  budgets.
