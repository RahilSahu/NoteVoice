#include <cmath>
#include <cstdio>
#include <string>
#include <vector>

#include "notevoice/audio.hpp"

namespace {

int g_failures = 0;

void check(bool cond, const std::string& what) {
  if (cond) {
    std::printf("  ok   %s\n", what.c_str());
  } else {
    std::printf("  FAIL %s\n", what.c_str());
    ++g_failures;
  }
}

std::vector<float> tone(double freq, int rate, double seconds, float amplitude) {
  const std::size_t n = static_cast<std::size_t>(rate * seconds);
  std::vector<float> out(n);
  for (std::size_t i = 0; i < n; ++i) {
    out[i] = amplitude * static_cast<float>(std::sin(2.0 * nv::kPi * freq * i / rate));
  }
  return out;
}

float rms(const std::vector<float>& v) {
  double sum = 0.0;
  for (float s : v) sum += static_cast<double>(s) * s;
  return static_cast<float>(std::sqrt(sum / static_cast<double>(v.size() + 1e-9)));
}

void test_ring_buffer() {
  std::printf("ring buffer\n");
  nv::RingBuffer rb(100, 1);
  check(rb.capacity() == 100, "capacity reported");
  std::vector<float> in(60, 0.5f);
  check(rb.write(in.data(), 60) == 60, "write 60");
  check(rb.available() == 60, "available 60");
  std::vector<float> out(50, 0.0f);
  check(rb.read(out.data(), 50) == 50, "read 50");
  check(out[49] == 0.5f, "data preserved");
  check(rb.available() == 10, "available 10");
  std::vector<float> in2(95, 0.25f);
  check(rb.write(in2.data(), 95) == 89, "write clipped to free space");
  std::vector<float> out2(99, 0.0f);
  check(rb.read(out2.data(), 99) == 99, "wraparound read");
  check(out2[9] == 0.5f && out2[10] == 0.25f, "wrap boundary values");
  rb.clear();
  check(rb.available() == 0, "clear empties");
}

void test_resampler() {
  std::printf("resampler\n");
  nv::Resampler rs(48000, 16000, 1);
  const std::vector<float> in = tone(440.0, 48000, 1.0, 0.5f);
  const std::vector<float> out = rs.process(in.data(), in.size());
  const double expected = 16000.0;
  check(std::fabs(static_cast<double>(out.size()) - expected) < 120.0, "output length ~1s at 16k");
  const float level = rms(out);
  check(level > 0.30f && level < 0.40f, "amplitude preserved (~0.354 rms for 0.5 sine)");

  nv::Resampler up(16000, 48000, 1);
  const std::vector<float> up_out = up.process(out.data(), out.size());
  check(std::fabs(static_cast<double>(up_out.size()) - 48000.0) < 600.0, "upsample length ~1s at 48k");

  nv::Resampler stereo(44100, 16000, 2);
  std::vector<float> inter(2048 * 2, 0.1f);
  const std::vector<float> s_out = stereo.process(inter.data(), 2048);
  check(s_out.size() % 2 == 0, "stereo frames stay interleaved");
  check(!s_out.empty(), "stereo produces output");
}

void test_vad() {
  std::printf("voice activity detection\n");
  nv::Vad vad(16000, -42.0f, 300, 20);
  std::vector<float> silence(16000, 0.0f);
  bool any_active = false;
  for (std::size_t i = 0; i < silence.size(); i += 320) {
    if (vad.push(silence.data() + i, std::min<std::size_t>(320, silence.size() - i))) any_active = true;
  }
  check(!any_active, "silence is not speech");

  const std::vector<float> speech = tone(220.0, 16000, 0.6, 0.2f);
  bool active_during = false;
  for (std::size_t i = 0; i < speech.size(); i += 320) {
    if (vad.push(speech.data() + i, std::min<std::size_t>(320, speech.size() - i))) active_during = true;
  }
  check(active_during, "speech detected");
  check(vad.level_db() > -40.0f, "level reported above threshold");

  for (std::size_t i = 0; i < silence.size(); i += 320) {
    vad.push(silence.data() + i, std::min<std::size_t>(320, silence.size() - i));
  }
  check(!vad.active(), "hangover expires after silence");
}

void test_mixer() {
  std::printf("ducked mixer\n");
  std::vector<float> mic(1024, 0.0f);
  std::vector<float> sys = tone(440.0, 16000, 1024.0 / 16000.0, 0.4f);
  std::vector<float> out(1024, 0.0f);
  nv::MixResult r = nv::mix_ducked(mic.data(), sys.data(), out.data(), 1024, 1, -12.0f, -35.0f);
  check(!r.ducked, "no ducking while mic is silent");
  check(std::fabs(out[100] - sys[100]) < 1e-6f, "system audio passes through");

  std::fill(mic.begin(), mic.end(), 0.3f);
  r = nv::mix_ducked(mic.data(), sys.data(), out.data(), 1024, 1, -12.0f, -35.0f);
  check(r.ducked, "ducking engages on mic activity");
  check(r.applied_gain < 0.30f, "duck gain applied");
  check(r.peak <= 1.0f, "output never exceeds full scale");

  std::vector<float> loud(1024, 0.95f);
  r = nv::mix_ducked(loud.data(), loud.data(), out.data(), 1024, 1, 0.0f, -35.0f);
  check(r.clipped, "clipping detected before limiting");
  check(r.peak <= 1.0f, "soft clip keeps signal in range");
}

void test_wav() {
  std::printf("wav io\n");
  const std::string path = "nv_test.wav";  // NOLINT
  const std::vector<float> data = tone(440.0, 16000, 0.25, 0.5f);
  check(nv::wav_write_int16(path, data.data(), data.size(), 1, 16000), "write 16-bit wav");
  nv::WavAudio read_back;
  check(nv::wav_read(path, read_back), "read wav");
  check(read_back.sample_rate == 16000, "sample rate roundtrip");
  check(read_back.channels == 1, "channels roundtrip");
  check(read_back.frames() == data.size(), "frame count roundtrip");
  check(std::fabs(read_back.samples[100] - data[100]) < 1e-4f, "sample accuracy");

  check(nv::wav_write_f32("nv_test_f32.wav", data.data(), data.size(), 1, 16000), "write float wav");
  nv::WavAudio f32;
  check(nv::wav_read("nv_test_f32.wav", f32), "read float wav");
  check(std::fabs(f32.samples[100] - data[100]) < 1e-6f, "float sample accuracy");
  std::remove(path.c_str());
  std::remove("nv_test_f32.wav");
}

void test_capture() {
  std::printf("capture shims\n");
  const std::string backend = nv::capture_backend();
  check(!backend.empty(), "capture backend is named");

  const std::string system = nv::capture_command(true, 48000, 1);
  const std::string mic = nv::capture_command(false, 48000, 1);
  if (backend == "none") {
    check(system.empty(), "no command without a recorder");
  } else {
    check(!system.empty(), "system capture command is built");
    check(system.find("48000") != std::string::npos, "sample rate is passed to the recorder");
    check(!mic.empty(), "microphone capture command is built");
  }
  check(nv::capture_command(true, 0, 1).empty(), "invalid rate is rejected");
}

void test_utils() {
  std::printf("utilities\n");
  check(std::fabs(nv::db_to_gain(-6.0f) - 0.501187f) < 1e-4f, "-6 dB gain");
  check(std::fabs(nv::db_to_gain(0.0f) - 1.0f) < 1e-6f, "0 dB unity");
  const std::uint8_t pcm[4] = {0x00, 0x40, 0x00, 0xC0};  // 16384, -16384
  const std::vector<float> decoded = nv::decode_pcm_s16le(pcm, sizeof(pcm), 1);
  check(decoded.size() == 2, "pcm frame count");
  check(std::fabs(decoded[0] - 0.5f) < 1e-4f, "positive pcm sample");
  check(std::fabs(decoded[1] + 0.5f) < 1e-4f, "negative pcm sample");
}

}  // namespace

int main() {
  test_ring_buffer();
  test_resampler();
  test_vad();
  test_mixer();
  test_wav();
  test_capture();
  test_utils();
  if (g_failures == 0) {
    std::printf("\nall audio core tests passed\n");
    return 0;
  }
  std::printf("\n%d check(s) failed\n", g_failures);
  return 1;
}
