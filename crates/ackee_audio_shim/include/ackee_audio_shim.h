/*
 * ackee_audio_shim.h: the C interface of ackee_audio_shim.dll, a shim over audio middleware
 * (FMOD Studio, Audiokinetic Wwise) loaded at run time by ackee_audio_middleware (Phase 83d).
 *
 * The shim is built from crates/ackee_audio_shim. With FMOD_SDK naming FMOD Studio's API
 * directory, or WWISE_SDK naming Wwise's SDK directory, build.rs compiles src/fmod_shim.cpp or
 * src/wwise_shim.cpp against it; without either, every function is a stub and
 * ackee_audio_shim_backends() returns 0, so the engine falls back to no middleware. Nothing from
 * either SDK is copied into this repository: their headers and libraries are found where the
 * environment variables say, and each SDK is under its own licence (see ADR 0108).
 *
 * Everything here is called from the game's thread. Strings are UTF-8 and NUL-terminated.
 */
#ifndef ACKEE_AUDIO_SHIM_H
#define ACKEE_AUDIO_SHIM_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The interface's version: what ackee_audio_shim_version() returns when built. */
#define ACKEE_AUDIO_SHIM_VERSION 1

/* Backends, as bits of ackee_audio_shim_backends() and as ackee_audio_shim_create()'s choice. */
#define ACKEE_AUDIO_SHIM_FMOD 1u
#define ACKEE_AUDIO_SHIM_WWISE 2u

typedef struct AckeeAudioShim AckeeAudioShim;

/* ACKEE_AUDIO_SHIM_VERSION. */
uint32_t ackee_audio_shim_version(void);

/* The backends this build has: 0 for a stub. */
uint32_t ackee_audio_shim_backends(void);

/* Starts a backend's engine, its banks found under `banks` (a directory). NULL on failure, with
 * the reason in `err` (at most err_len bytes, NUL included). */
AckeeAudioShim *ackee_audio_shim_create(uint32_t backend, const char *banks, char *err,
                                        size_t err_len);

/* Shuts the engine down and frees it. */
void ackee_audio_shim_destroy(AckeeAudioShim *shim);

/* Loads a bank by path (relative to `banks`). 0 on success. */
int32_t ackee_audio_shim_load_bank(AckeeAudioShim *shim, const char *path);

/* Starts an event on a game object (0 for none: a 2D sound). Returns a playing id, 0 on
 * failure. */
uint32_t ackee_audio_shim_post_event(AckeeAudioShim *shim, const char *event, uint64_t object);

/* Stops a playing id, fading out over `fade` seconds. */
void ackee_audio_shim_stop(AckeeAudioShim *shim, uint32_t playing, float fade);

/* Sets a parameter (FMOD) or RTPC (Wwise), on an object, or globally for object 0. */
void ackee_audio_shim_set_parameter(AckeeAudioShim *shim, const char *name, float value,
                                    uint64_t object);

/* Places a game object (registering it the first time). */
void ackee_audio_shim_set_object(AckeeAudioShim *shim, uint64_t object, const float position[3],
                                 const float forward[3], const float up[3]);

/* Forgets a game object. */
void ackee_audio_shim_remove_object(AckeeAudioShim *shim, uint64_t object);

/* Places the listener. */
void ackee_audio_shim_set_listener(AckeeAudioShim *shim, const float position[3],
                                   const float forward[3], const float up[3]);

/* Runs the engine's frame: once a frame, after everything above. */
void ackee_audio_shim_update(AckeeAudioShim *shim);

#ifdef __cplusplus
}
#endif

#endif /* ACKEE_AUDIO_SHIM_H */
