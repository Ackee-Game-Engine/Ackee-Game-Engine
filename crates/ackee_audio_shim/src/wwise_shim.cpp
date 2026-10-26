// The Wwise backend of ackee_audio_shim (Phase 83d), compiled only when WWISE_SDK names
// Wwise's SDK directory (see build.rs). Written against Wwise 2023.1/2024.1's sound engine
// API with the SDK sample's deferred file reader (CAkDefaultIOHookDeferred); it has not been
// compiled here, as no SDK is installed on the machine that wrote it: the first build with the
// SDK is its first check (ADR 0108).
//
// Ackee's object 0 is Wwise's "no object": 2D events post on a registered default object, and
// parameters (RTPCs) on it are global.

#include <cstring>
#include <string>

#include <AK/MusicEngine/Common/AkMusicEngine.h>
#include <AK/SoundEngine/Common/AkMemoryMgr.h>
#include <AK/SoundEngine/Common/AkModule.h>
#include <AK/SoundEngine/Common/AkSoundEngine.h>
#include <AK/SoundEngine/Common/AkStreamMgrModule.h>
#include <AK/SpatialAudio/Common/AkSpatialAudio.h>

#include "AkDefaultIOHookDeferred.h"

namespace {

// Wwise's objects are 64-bit ids; Ackee's object 0 maps to this one.
constexpr AkGameObjectID kDefaultObject = 1;
constexpr AkGameObjectID kListener = 2;
// Ackee's objects are offset past the two above.
AkGameObjectID object_id(uint64_t object) {
  return object == 0 ? kDefaultObject : static_cast<AkGameObjectID>(object) + 16;
}

struct WwiseShim {
  CAkDefaultIOHookDeferred io;
};

void write_error(char *err, size_t err_len, const std::string &message) {
  if (err == nullptr || err_len == 0) return;
  size_t n = message.size() < err_len - 1 ? message.size() : err_len - 1;
  std::memcpy(err, message.data(), n);
  err[n] = 0;
}

AkVector vec(const float v[3]) {
  AkVector out;
  out.X = v[0];
  out.Y = v[1];
  out.Z = v[2];
  return out;
}

}  // namespace

extern "C" {

void *ackee_wwise_create(const char *banks, char *err, size_t err_len) {
  AkMemSettings memory;
  AK::MemoryMgr::GetDefaultSettings(memory);
  if (AK::MemoryMgr::Init(&memory) != AK_Success) {
    write_error(err, err_len, "Wwise's memory manager did not start");
    return nullptr;
  }
  AkStreamMgrSettings streams;
  AK::StreamMgr::GetDefaultSettings(streams);
  if (AK::StreamMgr::Create(streams) == nullptr) {
    write_error(err, err_len, "Wwise's stream manager did not start");
    AK::MemoryMgr::Term();
    return nullptr;
  }
  auto *shim = new WwiseShim();
  AkDeviceSettings device;
  AK::StreamMgr::GetDefaultDeviceSettings(device);
  if (shim->io.Init(device) != AK_Success) {
    write_error(err, err_len, "Wwise's file reader did not start");
    delete shim;
    AK::MemoryMgr::Term();
    return nullptr;
  }
  if (banks != nullptr && banks[0] != 0) {
    std::string path(banks);
    std::wstring wide(path.begin(), path.end());
    shim->io.SetBasePath(wide.c_str());
  }
  AkInitSettings init;
  AkPlatformInitSettings platform;
  AK::SoundEngine::GetDefaultInitSettings(init);
  AK::SoundEngine::GetDefaultPlatformInitSettings(platform);
  if (AK::SoundEngine::Init(&init, &platform) != AK_Success) {
    write_error(err, err_len, "Wwise's sound engine did not start");
    shim->io.Term();
    delete shim;
    AK::MemoryMgr::Term();
    return nullptr;
  }
  AkMusicSettings music;
  AK::MusicEngine::GetDefaultInitSettings(music);
  AK::MusicEngine::Init(&music);
  AkSpatialAudioInitSettings spatial;
  AK::SpatialAudio::Init(spatial);
  AK::SoundEngine::RegisterGameObj(kListener, "Ackee listener");
  AK::SoundEngine::SetDefaultListeners(&kListener, 1);
  AK::SoundEngine::RegisterGameObj(kDefaultObject, "Ackee 2D");
  return shim;
}

void ackee_wwise_destroy(void *p) {
  auto *shim = static_cast<WwiseShim *>(p);
  AK::SoundEngine::StopAll();
  AK::SoundEngine::UnregisterAllGameObj();
  AK::MusicEngine::Term();
  AK::SoundEngine::Term();
  shim->io.Term();
  if (AK::IAkStreamMgr::Get() != nullptr) AK::IAkStreamMgr::Get()->Destroy();
  AK::MemoryMgr::Term();
  delete shim;
}

int32_t ackee_wwise_load_bank(void *, const char *path) {
  AkBankID bank = 0;
  return AK::SoundEngine::LoadBank(path, bank) == AK_Success ? 0 : -1;
}

uint32_t ackee_wwise_post_event(void *, const char *event, uint64_t object) {
  return AK::SoundEngine::PostEvent(event, object_id(object));
}

void ackee_wwise_stop(void *, uint32_t playing, float fade) {
  AK::SoundEngine::StopPlayingID(playing, static_cast<AkTimeMs>(fade * 1000.0f),
                                 AkCurveInterpolation_Linear);
}

void ackee_wwise_set_parameter(void *, const char *name, float value, uint64_t object) {
  AK::SoundEngine::SetRTPCValue(name, value,
                                object == 0 ? AK_INVALID_GAME_OBJECT : object_id(object));
}

void ackee_wwise_set_object(void *, uint64_t object, const float position[3],
                            const float forward[3], const float up[3]) {
  AkGameObjectID id = object_id(object);
  AK::SoundEngine::RegisterGameObj(id);  // Registering again is harmless.
  AkSoundPosition placed;
  placed.Set(vec(position), vec(forward), vec(up));
  AK::SoundEngine::SetPosition(id, placed);
}

void ackee_wwise_remove_object(void *, uint64_t object) {
  if (object != 0) AK::SoundEngine::UnregisterGameObj(object_id(object));
}

void ackee_wwise_set_listener(void *, const float position[3], const float forward[3],
                              const float up[3]) {
  AkListenerPosition placed;
  placed.Set(vec(position), vec(forward), vec(up));
  AK::SoundEngine::SetPosition(kListener, placed);
}

void ackee_wwise_update(void *) { AK::SoundEngine::RenderAudio(); }

}  // extern "C"
