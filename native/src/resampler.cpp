#include "notevoice/audio.hpp"

#include <algorithm>
#include <cmath>

namespace nv {

namespace {
double sinc(double x) {
  if (std::fabs(x) < 1e-12) return 1.0;
  const double px = kPi * x;
  return std::sin(px) / px;
}

// Modified Bessel function of the first kind, order 0 (power series).
double bessel_i0(double x) {
  double sum = 1.0;
  double term = 1.0;
  for (int k = 1; k < 48; ++k) {
    const double f = x / (2.0 * static_cast<double>(k));
    term *= f * f;
    sum += term;
    if (term < 1e-14 * sum) break;
  }
  return sum;
}

// Kaiser window, beta ~ 8.6 gives ~ -80 dB stopband.
double kaiser(int i, int n) {
  const double beta = 8.6;
  const double t = (2.0 * i) / static_cast<double>(n - 1) - 1.0;
  return bessel_i0(beta * std::sqrt(std::max(0.0, 1.0 - t * t))) / bessel_i0(beta);
}
}  // namespace

Resampler::Resampler(int in_rate, int out_rate, int channels)
    : in_rate_(in_rate > 0 ? in_rate : 16000),
      out_rate_(out_rate > 0 ? out_rate : 16000),
      ch_(channels < 1 ? 1 : channels),
      pos_(0.0) {
  taps_ = 32;
  center_ = taps_ / 2;
  ratio_ = static_cast<double>(in_rate_) / static_cast<double>(out_rate_);
  design_kernel();
  // Prime the history so the first output frame is centred correctly.
  buf_.assign(static_cast<std::size_t>(taps_) * ch_, 0.0f);
  pos_ = static_cast<double>(center_);
}

void Resampler::design_kernel() {
  kernel_.assign(static_cast<std::size_t>(taps_), 0.0f);
  // Cutoff in cycles per input sample: 0.5 * min(1, ratio).
  const double fc = 0.5 * std::min(1.0, 1.0 / ratio_);
  double sum = 0.0;
  for (int k = 0; k < taps_; ++k) {
    const double t = static_cast<double>(k - center_);
    const double h = 2.0 * fc * sinc(2.0 * fc * t) * kaiser(k, taps_);
    kernel_[static_cast<std::size_t>(k)] = static_cast<float>(h);
    sum += h;
  }
  if (std::fabs(sum) > 1e-12) {
    for (auto& v : kernel_) v = static_cast<float>(v / sum);
  }
}

void Resampler::reset() {
  buf_.assign(static_cast<std::size_t>(taps_) * ch_, 0.0f);
  pos_ = static_cast<double>(center_);
}

std::vector<float> Resampler::process(const float* in, std::size_t in_frames) {
  std::vector<float> out;
  if (in == nullptr || in_frames == 0) return out;

  const std::size_t ch = static_cast<std::size_t>(ch_);
  const std::size_t old_frames = buf_.size() / ch;
  buf_.resize(buf_.size() + in_frames * ch);
  std::copy(in, in + in_frames * ch, buf_.begin() + static_cast<std::ptrdiff_t>(old_frames * ch));

  const std::size_t total = buf_.size() / ch;
  out.reserve(static_cast<std::size_t>(static_cast<double>(in_frames) / ratio_) + 4);

  while (pos_ + static_cast<double>(center_) + 1.0 < static_cast<double>(total)) {
    const std::size_t base = static_cast<std::size_t>(std::floor(pos_)) - static_cast<std::size_t>(center_);
    // Linear interpolation between two filtered outputs is not needed: the
    // kernel centre lands on the nearest sample and the phase error is
    // corrected by blending the two adjacent filter taps.
    const double frac = pos_ - std::floor(pos_);
    for (std::size_t c = 0; c < ch; ++c) {
      float acc = 0.0f;
      for (int k = 0; k < taps_; ++k) {
        const std::size_t idx = (base + static_cast<std::size_t>(k)) * ch + c;
        acc += buf_[idx] * kernel_[static_cast<std::size_t>(k)];
      }
      float acc2 = 0.0f;
      if (frac > 1e-9) {
        for (int k = 0; k < taps_; ++k) {
          const std::size_t idx = (base + static_cast<std::size_t>(k) + 1) * ch + c;
          acc2 += buf_[idx] * kernel_[static_cast<std::size_t>(k)];
        }
        acc = static_cast<float>(acc * (1.0 - frac) + acc2 * frac);
      }
      out.push_back(acc);
    }
    pos_ += ratio_;
  }

  // Drop frames that are fully in the past, keeping `taps_` frames of history.
  const double consumed_d = std::floor(pos_) - static_cast<double>(center_ + 1);
  if (consumed_d >= 1.0) {
    const std::size_t consumed = static_cast<std::size_t>(consumed_d);
    const std::size_t keep_from = consumed * ch;
    if (keep_from < buf_.size()) {
      buf_.erase(buf_.begin(), buf_.begin() + static_cast<std::ptrdiff_t>(keep_from));
    } else {
      buf_.clear();
    }
    pos_ -= static_cast<double>(consumed);
  }
  return out;
}

}  // namespace nv
