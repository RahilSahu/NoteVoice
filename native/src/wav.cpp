#include "notevoice/audio.hpp"

#include <cmath>
#include <cstring>
#include <fstream>
#include <string>
#include <vector>

namespace nv {

namespace {

std::uint32_t read_u32(const std::uint8_t* p) {
  return static_cast<std::uint32_t>(p[0]) | (static_cast<std::uint32_t>(p[1]) << 8) |
         (static_cast<std::uint32_t>(p[2]) << 16) | (static_cast<std::uint32_t>(p[3]) << 24);
}

std::uint16_t read_u16(const std::uint8_t* p) {
  return static_cast<std::uint16_t>(p[0] | (p[1] << 8));
}

void write_u32(std::vector<std::uint8_t>& out, std::uint32_t v) {
  out.push_back(static_cast<std::uint8_t>(v & 0xff));
  out.push_back(static_cast<std::uint8_t>((v >> 8) & 0xff));
  out.push_back(static_cast<std::uint8_t>((v >> 16) & 0xff));
  out.push_back(static_cast<std::uint8_t>((v >> 24) & 0xff));
}

void write_u16(std::vector<std::uint8_t>& out, std::uint16_t v) {
  out.push_back(static_cast<std::uint8_t>(v & 0xff));
  out.push_back(static_cast<std::uint8_t>((v >> 8) & 0xff));
}

void write_tag(std::vector<std::uint8_t>& out, const char* tag) {
  for (int i = 0; i < 4; ++i) out.push_back(static_cast<std::uint8_t>(tag[i]));
}

bool write_header(std::vector<std::uint8_t>& out, std::size_t frames, int channels,
                  int sample_rate, bool float32) {
  const std::size_t bits = float32 ? 32 : 16;
  const std::size_t block_align = static_cast<std::size_t>(channels) * bits / 8;
  const std::size_t data_bytes = frames * block_align;
  if (data_bytes + 44 > 0xffffffffULL) return false;

  write_tag(out, "RIFF");
  write_u32(out, static_cast<std::uint32_t>(36 + data_bytes));
  write_tag(out, "WAVE");
  write_tag(out, "fmt ");
  write_u32(out, 16);
  write_u16(out, static_cast<std::uint16_t>(float32 ? 3 : 1));  // IEEE float / PCM
  write_u16(out, static_cast<std::uint16_t>(channels));
  write_u32(out, static_cast<std::uint32_t>(sample_rate));
  write_u32(out, static_cast<std::uint32_t>(sample_rate * static_cast<int>(block_align)));
  write_u16(out, static_cast<std::uint16_t>(block_align));
  write_u16(out, static_cast<std::uint16_t>(bits));
  write_tag(out, "data");
  write_u32(out, static_cast<std::uint32_t>(data_bytes));
  return true;
}

bool write_bytes(const std::string& path, const std::vector<std::uint8_t>& bytes) {
  std::ofstream f(path, std::ios::binary);
  if (!f) return false;
  f.write(reinterpret_cast<const char*>(bytes.data()),
          static_cast<std::streamsize>(bytes.size()));
  return f.good();
}

}  // namespace

bool wav_read(const std::string& path, WavAudio& out) {
  std::ifstream f(path, std::ios::binary);
  if (!f) return false;
  std::vector<std::uint8_t> bytes((std::istreambuf_iterator<char>(f)),
                                  std::istreambuf_iterator<char>());
  if (bytes.size() < 44) return false;
  if (std::memcmp(bytes.data(), "RIFF", 4) != 0 || std::memcmp(bytes.data() + 8, "WAVE", 4) != 0) {
    return false;
  }

  int channels = 0;
  int sample_rate = 0;
  int bits = 0;
  int format = 0;
  std::size_t data_off = 0;
  std::size_t data_len = 0;

  std::size_t pos = 12;
  while (pos + 8 <= bytes.size()) {
    const std::uint8_t* chunk = bytes.data() + pos;
    const std::size_t size = read_u32(chunk + 4);
    const std::size_t body = pos + 8;
    if (std::memcmp(chunk, "fmt ", 4) == 0 && body + 16 <= bytes.size()) {
      format = read_u16(bytes.data() + body);
      channels = read_u16(bytes.data() + body + 2);
      sample_rate = static_cast<int>(read_u32(bytes.data() + body + 4));
      bits = read_u16(bytes.data() + body + 14);
    } else if (std::memcmp(chunk, "data", 4) == 0) {
      data_off = body;
      data_len = std::min(size, bytes.size() - body);
    }
    pos = body + size + (size % 2);
  }

  if (channels <= 0 || sample_rate <= 0 || data_off == 0) return false;

  out.channels = channels;
  out.sample_rate = sample_rate;
  out.samples.clear();

  const std::size_t bytes_per_sample = static_cast<std::size_t>(bits) / 8;
  if (bytes_per_sample < 1) return false;
  const std::size_t count = data_len / bytes_per_sample;
  out.samples.reserve(count);

  for (std::size_t i = 0; i < count; ++i) {
    const std::uint8_t* p = bytes.data() + data_off + i * bytes_per_sample;
    float v = 0.0f;
    if (format == 3 && bits == 32) {
      std::uint32_t raw = read_u32(p);
      float fv = 0.0f;
      std::memcpy(&fv, &raw, sizeof(float));
      v = fv;
    } else if (bits == 16) {
      v = static_cast<float>(static_cast<std::int16_t>(read_u16(p))) / 32768.0f;
    } else if (bits == 24) {
      std::int32_t raw = static_cast<std::int32_t>(p[0]) | (static_cast<std::int32_t>(p[1]) << 8) |
                         (static_cast<std::int32_t>(p[2]) << 16);
      if (raw & 0x800000) raw -= 0x1000000;
      v = static_cast<float>(raw) / 8388608.0f;
    } else if (bits == 32) {
      v = static_cast<float>(static_cast<std::int32_t>(read_u32(p))) / 2147483648.0f;
    } else {
      return false;
    }
    out.samples.push_back(v);
  }
  return !out.samples.empty();
}

bool wav_write_int16(const std::string& path, const float* data, std::size_t frames,
                     int channels, int sample_rate) {
  if (data == nullptr || frames == 0 || channels < 1) return false;
  std::vector<std::uint8_t> out;
  out.reserve(44 + frames * static_cast<std::size_t>(channels) * 2);
  if (!write_header(out, frames, channels, sample_rate, false)) return false;
  const std::size_t n = frames * static_cast<std::size_t>(channels);
  for (std::size_t i = 0; i < n; ++i) {
    float v = data[i];
    if (v > 1.0f) v = 1.0f;
    if (v < -1.0f) v = -1.0f;
    const std::int16_t s = static_cast<std::int16_t>(std::lround(v * 32767.0f));
    write_u16(out, static_cast<std::uint16_t>(s));
  }
  return write_bytes(path, out);
}

bool wav_write_f32(const std::string& path, const float* data, std::size_t frames,
                   int channels, int sample_rate) {
  if (data == nullptr || frames == 0 || channels < 1) return false;
  std::vector<std::uint8_t> out;
  const std::size_t n = frames * static_cast<std::size_t>(channels);
  out.reserve(44 + n * 4);
  if (!write_header(out, frames, channels, sample_rate, true)) return false;
  for (std::size_t i = 0; i < n; ++i) {
    std::uint32_t raw = 0;
    std::memcpy(&raw, &data[i], sizeof(float));
    write_u32(out, raw);
  }
  return write_bytes(path, out);
}

}  // namespace nv
