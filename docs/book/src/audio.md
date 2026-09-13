# Audio

```rust
ctx.play_sound("sounds/jump.wav", 0.8);
```

```cpp
play_sound("sounds/jump.wav", 0.8f);
```

The path is relative to the asset directory; the volume is linear (1.0 is the file's own
level). Sounds are decoded once and cached. Ackee plays WAV files through
[kira](https://github.com/tesselode/kira) on its own audio thread.

Without an audio device (headless runs, CI, or `--mute`), sounds are silent but still recorded
in the game report, so tests can check that they were played.
