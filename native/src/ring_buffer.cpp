#include "notevoice/audio.hpp"

#include <algorithm>
#include <cstring>

namespace nv {

RingBuffer::RingBuffer(std::size_t capacity_frames, int channels)
    : cap_(capacity_frames == 0 ? 1 : capacity_frames), ch_(channels < 1 ? 1 : channels) {
  buf_.assign(cap_ * static_cast<std::size_t>(ch_), 0.0f);
}

std::size_t RingBuffer::available() const {
  std::size_t h = head_.load(std::memory_order_acquire);
  std::size_t t = tail_.load(std::memory_order_acquire);
  return h >= t ? h - t : cap_ - (t - h);
}

std::size_t RingBuffer::space() const {
  // One frame is kept free so full and empty remain distinguishable.
  return (cap_ - 1) - available();
}

std::size_t RingBuffer::write(const float* src, std::size_t frames) {
  if (src == nullptr || frames == 0) return 0;
  const std::size_t room = space();
  const std::size_t n = std::min(frames, room);
  std::size_t h = head_.load(std::memory_order_relaxed);
  const std::size_t ch = static_cast<std::size_t>(ch_);
  std::size_t first = std::min(n, cap_ - h);
  std::memcpy(&buf_[h * ch], src, first * ch * sizeof(float));
  if (n > first) {
    std::memcpy(&buf_[0], src + first * ch, (n - first) * ch * sizeof(float));
  }
  head_.store((h + n) % cap_, std::memory_order_release);
  return n;
}

std::size_t RingBuffer::read(float* dst, std::size_t frames) {
  if (dst == nullptr || frames == 0) return 0;
  const std::size_t avail = available();
  const std::size_t n = std::min(frames, avail);
  std::size_t t = tail_.load(std::memory_order_relaxed);
  const std::size_t ch = static_cast<std::size_t>(ch_);
  std::size_t first = std::min(n, cap_ - t);
  std::memcpy(dst, &buf_[t * ch], first * ch * sizeof(float));
  if (n > first) {
    std::memcpy(dst + first * ch, &buf_[0], (n - first) * ch * sizeof(float));
  }
  tail_.store((t + n) % cap_, std::memory_order_release);
  return n;
}

void RingBuffer::clear() {
  tail_.store(0, std::memory_order_release);
  head_.store(0, std::memory_order_release);
}

}  // namespace nv
