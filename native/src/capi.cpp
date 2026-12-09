// C ABI for the NoteVoice audio core. Loaded with ctypes from the Python
// engine and linked directly by the Rust gateway build.
#include "notevoice/audio.hpp"

#include <cstring>
#include <string>

extern "C" {

// --- Resampler -------------------------------------------------------------
struct nv_resampler {
  nv::Resampler impl;
  nv_resampler(int in_rate, int out_rate, int channels)
      : impl(in_rate, out_rate, channels) {}
};

nv_resampler* nv_resampler_new(int in_rate, int out_rate, int channels) {
  if (in_rate <= 0 || out_rate <= 0 || channels < 1) return nullptr;
  return new (std::nothrow) nv_resampler(in_rate, out_rate, channels);
}

// Returns the number of output frames written. `in` is interleaved float32.
std::size_t nv_resampler_process(nv_resampler* rs, const float* in, std::size_t in_frames,
                                 float* out, std::size_t out_capacity_frames) {
  if (rs == nullptr || in == nullptr || out == nullptr) return 0;
  const std::vector<float> produced = rs->impl.process(in, in_frames);
  const std::size_t ch = static_cast<std::size_t>(rs->impl.channels());
  const std::size_t frames = produced.size() / ch;
  const std::size_t n = frames < out_capacity_frames ? frames : out_capacity_frames;
  std::memcpy(out, produced.data(), n * ch * sizeof(float));
  return n;
}

void nv_resampler_reset(nv_resampler* rs) {
  if (rs) rs->impl.reset();
}

void nv_resampler_free(nv_resampler* rs) { delete rs; }

// --- Voice activity detection ---------------------------------------------
struct nv_vad {
  nv::Vad impl;
  nv_vad(int sample_rate, float threshold_db, int hangover_ms)
      : impl(sample_rate, threshold_db, hangover_ms) {}
};

nv_vad* nv_vad_new(int sample_rate, float threshold_db, int hangover_ms) {
  if (sample_rate <= 0) return nullptr;
  return new (std::nothrow) nv_vad(sample_rate, threshold_db, hangover_ms);
}

int nv_vad_push(nv_vad* vad, const float* samples, std::size_t frames) {
  if (vad == nullptr) return 0;
  return vad->impl.push(samples, frames) ? 1 : 0;
}

float nv_vad_level_db(nv_vad* vad) { return vad ? vad->impl.level_db() : -90.0f; }

void nv_vad_reset(nv_vad* vad) {
  if (vad) vad->impl.reset();
}

void nv_vad_free(nv_vad* vad) { delete vad; }

// --- Dual stream mixing ---------------------------------------------------
struct nv_mix_stats {
  std::size_t frames;
  float peak;
  int clipped;
  int ducked;
  float applied_gain;
};

int nv_mix_ducked(const float* mic, const float* system_audio, float* out, std::size_t frames,
                  int channels, float duck_db, float mic_threshold_db,
                  struct nv_mix_stats* stats) {
  if (out == nullptr || frames == 0) return 0;
  const nv::MixResult r =
      nv::mix_ducked(mic, system_audio, out, frames, channels, duck_db, mic_threshold_db);
  if (stats) {
    stats->frames = r.frames;
    stats->peak = r.peak;
    stats->clipped = r.clipped ? 1 : 0;
    stats->ducked = r.ducked ? 1 : 0;
    stats->applied_gain = r.applied_gain;
  }
  return static_cast<int>(r.frames);
}

// --- WAV ------------------------------------------------------------------
int nv_wav_write_f32(const char* path, const float* data, std::size_t frames, int channels,
                     int sample_rate) {
  if (path == nullptr) return 0;
  return nv::wav_write_f32(path, data, frames, channels, sample_rate) ? 1 : 0;
}

int nv_wav_write_int16(const char* path, const float* data, std::size_t frames, int channels,
                       int sample_rate) {
  if (path == nullptr) return 0;
  return nv::wav_write_int16(path, data, frames, channels, sample_rate) ? 1 : 0;
}

// --- Metadata -------------------------------------------------------------
const char* nv_version(void) { return "0.1.0"; }

int nv_pcm_s16le_to_f32(const unsigned char* bytes, std::size_t len, int channels, float* out,
                        std::size_t out_capacity) {
  if (bytes == nullptr || out == nullptr) return 0;
  const std::vector<float> decoded = nv::decode_pcm_s16le(bytes, len, channels);
  const std::size_t n = decoded.size() < out_capacity ? decoded.size() : out_capacity;
  std::memcpy(out, decoded.data(), n * sizeof(float));
  return static_cast<int>(n);
}

float nv_db_to_gain(float db) { return nv::db_to_gain(db); }

// --- Capture --------------------------------------------------------------
// Copies the detected capture backend name into `buf`, returning its length.
int nv_capture_backend(char* buf, int capacity) {
  const std::string backend = nv::capture_backend();
  if (buf == nullptr || capacity <= 0) return static_cast<int>(backend.size());
  const std::size_t n = backend.size() < static_cast<std::size_t>(capacity - 1)
                            ? backend.size()
                            : static_cast<std::size_t>(capacity - 1);
  std::memcpy(buf, backend.data(), n);
  buf[n] = '\0';
  return static_cast<int>(n);
}

// Copies the loopback/microphone capture command into `buf`.
int nv_capture_command(int system_audio, int sample_rate, int channels, char* buf,
                       int capacity) {
  const std::string command = nv::capture_command(system_audio != 0, sample_rate, channels);
  if (buf == nullptr || capacity <= 0) return static_cast<int>(command.size());
  const std::size_t n = command.size() < static_cast<std::size_t>(capacity - 1)
                            ? command.size()
                            : static_cast<std::size_t>(capacity - 1);
  std::memcpy(buf, command.data(), n);
  buf[n] = '\0';
  return static_cast<int>(n);
}

}  // extern "C"
