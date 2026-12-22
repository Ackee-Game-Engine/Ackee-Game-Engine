# ADR 0164: A cook that waits for nothing

- Status: accepted
- Date: 2026-12-22

## Context

War-Sim's first cook, 10,272 files into a 13 GB pack, took about 21 minutes on the GPU of a
Ryzen 7600 and an RTX 4070 with the processor under 30% busy. Timed on a twentieth of its files:

- The sky-exposure bake of the start scene took 351 s, of which the GPU had 6: `gather_triangles`
  imported each entity's model with every image decoded, one after another, for its triangles.
- `validate` took 14 s: `Registry::owner` copied every asset's name for each asset.
- Images took 60% of the rest, one at a time: a job held the device while it built mips and waited
  some sixty times a texture for one small step each.
- The pack was hashed on one thread, each repeated entry was read back from the disk to compare, and
  the finished data was then written a second time behind the index.
- Any rebuild of the engine compressed every image again, since the cache's keys hold the build.

## Decision

- **The GPU has its next job before it is done.** `ackee_gpu_jobs::run_in_halves` submits with the
  device held and waits for the results (`Pending`) with it free, four jobs at most on their way. A
  texture is planned, mipped and padded before the device is asked for, and all its levels are one
  submission's worth of work read back once. The mips are the CPU's, which the GPU's were byte for byte.
- **Images are cooked ahead** of the files that carry them, four batches at a time, on six threads that
  are not the pool's: they mostly wait for the GPU, and a waiting worker is one the files do not have.
- **The bake reads each model once,** on the workers, without the images in files of their own.
- **`PackFileWriter::add_all`** hashes and compresses a batch on the workers. Repeats are told by
  SHA-256 instead of being read back. `leave_room` leaves space for the index, so the part file becomes
  the pack; where the index does not fit it is copied as before.
- **Cooked images are cached by what makes them:** the image's bytes, the way it is cooked, the device
  and `ackee_asset::COOK_CODE`, a hash of the crates that cook one, made by `build.rs`. A test holds its
  list to the manifests. Every other entry still goes with any rebuild.
- **SHA-256 is `sha2`'s** in the asset database and packs, which uses the processor's own instructions.
  The digests, and so existing ids and keys, are the same.
- **BC7 looks for no alpha in a level that has none:** the same PSNR for colour, 27% sooner.

## Consequences

- Apart from the last point and the room for the index, the sample's pack was the old one byte for byte.
- A cook holds two stretches of four batches' images rather than one batch's.
- A faster BC7 setting would be three times as fast again for 1 to 2 dB; it was left alone.
- The cache is never emptied; it holds what every build of the engine cooked until it is deleted.
