// NoteVoice.ai native audio core.
// Deterministic, dependency-free DSP used by the capture pipeline:
// ring buffering, band-limited resampling, dual-stream mixing with ducking,
// voice activity detection and WAV I/O. Everything runs on-device.
#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace nv {

constexpr double kPi = 3.14159265358979323846;

// ---------------------------------------------------------------------------
// RingBuffer: single-producer / single-consumer, interleaved float frames.
// ---------------------------------------------------------------------------
class RingBuffer {
 public:
  RingBuffer(std::size_t capacity_frames, int channels = 1);

  std::size_t write(const float* src, std::size_t frames);
  std::size_t read(float* dst, std::size_t frames);

  std::size_t available() const;  // frames ready to read
  std::size_t space() const;      // frames that can be written
  std::size_t capacity() const { return cap_; }
  int channels() const { return ch_; }
  void clear();

 private:
  std::vector<float> buf_;
  std::size_t cap_;
  int ch_;
  std::atomic<std::size_t> head_{0};  // write index (frames)
  std::atomic<std::size_t> tail_{0};  // read index (frames)
};

// ---------------------------------------------------------------------------
// Resampler: windowed-sinc (Kaiser window) band-limited resampling.
// ---------------------------------------------------------------------------
class Resampler {
 public:
  Resampler(int in_rate, int out_rate, int channels = 1);

  // Feeds interleaved input frames, returns interleaved output frames.
  std::vector<float> process(const float* in, std::size_t in_frames);

  int in_rate() const { return in_rate_; }
  int out_rate() const { return out_rate_; }
  int channels() const { return ch_; }
  void reset();

 private:
  void design_kernel();

  int in_rate_;
  int out_rate_;
  int ch_;
  int taps_;
  int center_;
  double ratio_;                 // input frames consumed per output frame
  double pos_;                   // fractional read position in buf_
  std::vector<float> kernel_;    // taps_
  std::vector<float> buf_;       // interleaved pending frames
};

// ---------------------------------------------------------------------------
// Vad: energy based voice activity detection with adaptive noise floor and
// hangover, so short pauses do not split an utterance.
// ---------------------------------------------------------------------------
class Vad {
 public:
  Vad(int sample_rate = 16000, float threshold_db = -42.0f,
      int hangover_ms = 320, int frame_ms = 20);

  // Pushes interleaved mono frames; returns true while speech is active.
  bool push(const float* samples, std::size_t frames);
  bool active() const { return active_; }
  float level_db() const { return level_db_; }
  float noise_db() const { return noise_db_; }
  void reset();

 private:
  void process_frame();

  int sample_rate_;
  int frame_len_;
  float threshold_db_;
  int hangover_frames_;
  int hangover_left_;
  float noise_db_;
  float level_db_;
  bool active_;
  bool floor_init_;
  std::vector<float> acc_;
  std::size_t acc_fill_;
};

// ---------------------------------------------------------------------------
// Dual-stream mixing: microphone + system audio, with ducking so the local
// speaker is never buried under meeting playback, plus soft clipping.
// ---------------------------------------------------------------------------
struct MixResult {
  std::size_t frames = 0;
  float peak = 0.0f;
  bool clipped = false;
  bool ducked = false;
  float applied_gain = 1.0f;
};

MixResult mix_ducked(const float* mic, const float* system_audio, float* out,
                     std::size_t frames, int channels, float duck_db,
                     float mic_threshold_db);

// ---------------------------------------------------------------------------
// WAV I/O (16-bit PCM read, 16-bit / 32-bit float write).
// ---------------------------------------------------------------------------
struct WavAudio {
  std::vector<float> samples;  // interleaved
  int channels = 1;
  int sample_rate = 16000;

  std::size_t frames() const {
    return channels > 0 ? samples.size() / static_cast<std::size_t>(channels) : 0;
  }
};

bool wav_read(const std::string& path, WavAudio& out);
bool wav_write_int16(const std::string& path, const float* data, std::size_t frames,
                     int channels, int sample_rate);
bool wav_write_f32(const std::string& path, const float* data, std::size_t frames,
                   int channels, int sample_rate);

// ---------------------------------------------------------------------------
// Platform capture. `capture_command` returns a shell command that streams raw
// little-endian s16 PCM on stdout for system (loopback) or microphone audio,
// or an empty string when the host has no supported recorder. `capture_backend`
// names the detected backend: pulse, pipewire, alsa, avfoundation, wasapi-helper
// or none.
// ---------------------------------------------------------------------------
std::string capture_backend();
std::string capture_command(bool system_audio, int sample_rate, int channels);

// Utilities shared with the Python engine through the C ABI.
float rms_to_db(float rms);
float db_to_gain(float db);
std::vector<float> decode_pcm_s16le(const std::uint8_t* bytes, std::size_t len, int channels);

}  // namespace nv
