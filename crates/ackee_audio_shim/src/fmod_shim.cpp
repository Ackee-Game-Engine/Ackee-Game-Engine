// The FMOD Studio backend of ackee_audio_shim (Phase 83d), compiled only when FMOD_SDK names
// FMOD Studio's API (see build.rs). Written against FMOD Studio 2.02/2.03's C API
// (fmod_studio.h); it has not been compiled here, as no SDK is installed on the machine that
// wrote it: the first build with the SDK is its first check (ADR 0108).
//
// Game objects are FMOD event instances' 3D positions: an event posted on an object follows
// that object's last position. Parameters on object 0 are global parameters.

#include <cstring>
#include <map>
#include <string>
#include <vector>

#include "fmod_studio.h"

namespace {

struct Placement {
  FMOD_3D_ATTRIBUTES attributes{};
};

struct FmodShim {
  FMOD_STUDIO_SYSTEM *system = nullptr;
  std::string banks;
  std::map<uint64_t, Placement> objects;
  // Playing ids to instances, and each instance's object, so a moved object moves its sounds.
  std::map<uint32_t, std::pair<FMOD_STUDIO_EVENTINSTANCE *, uint64_t>> playing;
  uint32_t next_id = 1;
};

void write_error(char *err, size_t err_len, const std::string &message) {
  if (err == nullptr || err_len == 0) return;
  size_t n = message.size() < err_len - 1 ? message.size() : err_len - 1;
  std::memcpy(err, message.data(), n);
  err[n] = 0;
}

FMOD_VECTOR vec(const float v[3]) { return FMOD_VECTOR{v[0], v[1], v[2]}; }

}  // namespace

extern "C" {

void *ackee_fmod_create(const char *banks, char *err, size_t err_len) {
  auto *shim = new FmodShim();
  shim->banks = banks != nullptr ? banks : "";
  FMOD_RESULT result = FMOD_Studio_System_Create(&shim->system, FMOD_VERSION);
  if (result == FMOD_OK) {
    result = FMOD_Studio_System_Initialize(shim->system, 512, FMOD_STUDIO_INIT_NORMAL,
                                           FMOD_INIT_NORMAL, nullptr);
  }
  if (result != FMOD_OK) {
    write_error(err, err_len, "FMOD Studio did not start (FMOD_RESULT " +
                                  std::to_string(static_cast<int>(result)) + ")");
    if (shim->system != nullptr) FMOD_Studio_System_Release(shim->system);
    delete shim;
    return nullptr;
  }
  return shim;
}

void ackee_fmod_destroy(void *p) {
  auto *shim = static_cast<FmodShim *>(p);
  if (shim->system != nullptr) {
    FMOD_Studio_System_UnloadAll(shim->system);
    FMOD_Studio_System_Release(shim->system);
  }
  delete shim;
}

int32_t ackee_fmod_load_bank(void *p, const char *path) {
  auto *shim = static_cast<FmodShim *>(p);
  std::string full = shim->banks.empty() ? path : shim->banks + "/" + path;
  FMOD_STUDIO_BANK *bank = nullptr;
  return FMOD_Studio_System_LoadBankFile(shim->system, full.c_str(),
                                         FMOD_STUDIO_LOAD_BANK_NORMAL, &bank) == FMOD_OK
             ? 0
             : -1;
}

uint32_t ackee_fmod_post_event(void *p, const char *event, uint64_t object) {
  auto *shim = static_cast<FmodShim *>(p);
  // FMOD names events by path: "event:/Weapons/Shot".
  std::string name = std::strncmp(event, "event:/", 7) == 0 ? event : std::string("event:/") + event;
  FMOD_STUDIO_EVENTDESCRIPTION *description = nullptr;
  if (FMOD_Studio_System_GetEvent(shim->system, name.c_str(), &description) != FMOD_OK) return 0;
  FMOD_STUDIO_EVENTINSTANCE *instance = nullptr;
  if (FMOD_Studio_EventDescription_CreateInstance(description, &instance) != FMOD_OK) return 0;
  auto found = shim->objects.find(object);
  if (object != 0 && found != shim->objects.end()) {
    FMOD_Studio_EventInstance_Set3DAttributes(instance, &found->second.attributes);
  }
  FMOD_Studio_EventInstance_Start(instance);
  // Released now, the instance lives until it finishes; the id keeps it reachable to stop.
  uint32_t id = shim->next_id++;
  shim->playing[id] = {instance, object};
  return id;
}

void ackee_fmod_stop(void *p, uint32_t playing, float fade) {
  auto *shim = static_cast<FmodShim *>(p);
  auto found = shim->playing.find(playing);
  if (found == shim->playing.end()) return;
  FMOD_Studio_EventInstance_Stop(found->second.first, fade > 0.0f
                                                          ? FMOD_STUDIO_STOP_ALLOWFADEOUT
                                                          : FMOD_STUDIO_STOP_IMMEDIATE);
  FMOD_Studio_EventInstance_Release(found->second.first);
  shim->playing.erase(found);
}

void ackee_fmod_set_parameter(void *p, const char *name, float value, uint64_t object) {
  auto *shim = static_cast<FmodShim *>(p);
  if (object == 0) {
    FMOD_Studio_System_SetParameterByName(shim->system, name, value, 0);
    return;
  }
  for (auto &entry : shim->playing) {
    if (entry.second.second == object) {
      FMOD_Studio_EventInstance_SetParameterByName(entry.second.first, name, value, 0);
    }
  }
}

void ackee_fmod_set_object(void *p, uint64_t object, const float position[3],
                           const float forward[3], const float up[3]) {
  auto *shim = static_cast<FmodShim *>(p);
  Placement &placement = shim->objects[object];
  placement.attributes.position = vec(position);
  placement.attributes.forward = vec(forward);
  placement.attributes.up = vec(up);
  for (auto &entry : shim->playing) {
    if (entry.second.second == object) {
      FMOD_Studio_EventInstance_Set3DAttributes(entry.second.first, &placement.attributes);
    }
  }
}

void ackee_fmod_remove_object(void *p, uint64_t object) {
  static_cast<FmodShim *>(p)->objects.erase(object);
}

void ackee_fmod_set_listener(void *p, const float position[3], const float forward[3],
                             const float up[3]) {
  auto *shim = static_cast<FmodShim *>(p);
  FMOD_3D_ATTRIBUTES attributes{};
  attributes.position = vec(position);
  attributes.forward = vec(forward);
  attributes.up = vec(up);
  FMOD_Studio_System_SetListenerAttributes(shim->system, 0, &attributes, nullptr);
}

void ackee_fmod_update(void *p) {
  auto *shim = static_cast<FmodShim *>(p);
  // Instances that finished on their own are forgotten.
  for (auto it = shim->playing.begin(); it != shim->playing.end();) {
    FMOD_STUDIO_PLAYBACK_STATE state = FMOD_STUDIO_PLAYBACK_STOPPED;
    FMOD_Studio_EventInstance_GetPlaybackState(it->second.first, &state);
    if (state == FMOD_STUDIO_PLAYBACK_STOPPED) {
      FMOD_Studio_EventInstance_Release(it->second.first);
      it = shim->playing.erase(it);
    } else {
      ++it;
    }
  }
  FMOD_Studio_System_Update(shim->system);
}

}  // extern "C"
