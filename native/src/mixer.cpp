#include "notevoice/audio.hpp"

#include <algorithm>
#include <cmath>

namespace nv {

namespace {
float soft_clip(float v) {
  const float knee = 0.7f;
  const float a = std::fabs(v);
  if (a <= knee) return v;
  const float compressed = knee + (1.0f - knee) * std::tanh((a - knee) / (1.0f - knee));
  return v < 0.0f ? -compressed : compressed;
}
}  // namespace

MixResult mix_ducked(const float* mic, const float* system_audio, float* out,
                     std::size_t frames, int channels, float duck_db,
                     float mic_threshold_db) {
  MixResult result;
  if (out == nullptr || frames == 0 || channels < 1) return result;
  if (mic == nullptr && system_audio == nullptr) return result;

  const std::size_t n = frames * static_cast<std::size_t>(channels);

  float mic_db = -90.0f;
  if (mic != nullptr) {
    double sum = 0.0;
    for (std::size_t i = 0; i < n; ++i) sum += static_cast<double>(mic[i]) * mic[i];
    mic_db = rms_to_db(static_cast<float>(std::sqrt(sum / static_cast<double>(n))));
  }

  const bool duck = mic_db > mic_threshold_db;
  const float gain = duck ? db_to_gain(duck_db) : 1.0f;

  result.frames = frames;
  result.ducked = duck;
  result.applied_gain = gain;

  for (std::size_t i = 0; i < n; ++i) {
    float v = 0.0f;
    if (mic != nullptr) v += mic[i];
    if (system_audio != nullptr) v += system_audio[i] * gain;
    if (std::fabs(v) > 1.0f) result.clipped = true;
    const float y = soft_clip(v);
    out[i] = y;
    result.peak = std::max(result.peak, std::fabs(y));
  }
  return result;
}

std::vector<float> decode_pcm_s16le(const std::uint8_t* bytes, std::size_t len, int channels) {
  if (bytes == nullptr || channels < 1) return {};
  const std::size_t samples = len / (2 * static_cast<std::size_t>(channels)) *
                              static_cast<std::size_t>(channels);
  std::vector<float> out(samples);
  for (std::size_t i = 0; i < samples; ++i) {
    const std::uint16_t lo = bytes[i * 2];
    const std::uint16_t hi = bytes[i * 2 + 1];
    const std::int16_t v = static_cast<std::int16_t>(lo | (hi << 8));
    out[i] = static_cast<float>(v) / 32768.0f;
  }
  return out;
}

}  // namespace nv
