#include "notevoice/audio.hpp"

#include <algorithm>
#include <cmath>

namespace nv {

namespace {

float frame_db(const float* samples, std::size_t n) {
  double sum = 0.0;
  for (std::size_t i = 0; i < n; ++i) {
    sum += static_cast<double>(samples[i]) * samples[i];
  }
  const double rms = std::sqrt(sum / static_cast<double>(n) + 1e-18);
  return static_cast<float>(20.0 * std::log10(rms + 1e-9));
}

}  // namespace

Vad::Vad(int sample_rate, float threshold_db, int hangover_ms, int frame_ms)
    : sample_rate_(sample_rate > 0 ? sample_rate : 16000),
      frame_len_(std::max(1, sample_rate_ * frame_ms / 1000)),
      threshold_db_(threshold_db),
      hangover_frames_(std::max(1, hangover_ms / std::max(1, frame_ms))),
      hangover_left_(0),
      noise_db_(-60.0f),
      level_db_(-90.0f),
      active_(false),
      floor_init_(false),
      acc_(static_cast<std::size_t>(std::max(1, sample_rate_ * frame_ms / 1000)), 0.0f),
      acc_fill_(0) {}

bool Vad::push(const float* samples, std::size_t frames) {
  if (samples == nullptr) return active_;
  for (std::size_t i = 0; i < frames; ++i) {
    acc_[acc_fill_++] = samples[i];
    if (acc_fill_ >= acc_.size()) {
      process_frame();
      acc_fill_ = 0;
    }
  }
  return active_;
}

void Vad::process_frame() {
  level_db_ = frame_db(acc_.data(), acc_.size());

  if (!floor_init_) {
    noise_db_ = level_db_ - 6.0f;
    floor_init_ = true;
  }

  // Hysteresis: harder to start an utterance than to keep it going.
  const float open_thr = std::max(threshold_db_, noise_db_ + 8.0f);
  const float close_thr = std::max(threshold_db_ - 6.0f, noise_db_ + 4.0f);

  bool speech = false;
  if (level_db_ > open_thr) {
    speech = true;
  } else if (active_ && level_db_ > close_thr) {
    speech = true;
  }

  if (speech) {
    hangover_left_ = hangover_frames_;
    active_ = true;
  } else if (hangover_left_ > 0) {
    --hangover_left_;
    active_ = true;
  } else {
    active_ = false;
  }

  if (!speech) {
    // Track the noise floor only on non-speech frames, faster downward than
    // upward so a noisy room adapts without swallowing quiet speech.
    const float rate = level_db_ < noise_db_ ? 0.10f : 0.02f;
    noise_db_ += rate * (level_db_ - noise_db_);
    noise_db_ = std::max(noise_db_, -90.0f);
  }
}

void Vad::reset() {
  acc_fill_ = 0;
  std::fill(acc_.begin(), acc_.end(), 0.0f);
  hangover_left_ = 0;
  active_ = false;
  floor_init_ = false;
  noise_db_ = -60.0f;
  level_db_ = -90.0f;
}

float rms_to_db(float rms) {
  return static_cast<float>(20.0 * std::log10(std::max(rms, 1e-9f)));
}

float db_to_gain(float db) { return std::pow(10.0f, db / 20.0f); }

}  // namespace nv
