// Platform capture helpers.
//
// NoteVoice does not vendor a loopback driver: on every OS the OS itself
// exposes system audio through a recorder that can write raw PCM to stdout.
// This file detects the best available recorder and builds the exact command:
//
//   Linux   parec (PulseAudio/PipeWire-pulse) or pw-record (native PipeWire)
//   macOS   ffmpeg avfoundation (device ":0" is the system output)
//   Windows a WASAPI-loopback recorder supplied by the operator
//
// Any platform can override the detection with NOTEVOICE_CAPTURE_CMD, which is
// how Windows loopback capture is wired up (see docs/CAPTURE.md). The capture
// helper then reads that stream on stdin and does resampling, VAD and WAV
// writing itself. Nothing is uploaded.
#include "notevoice/audio.hpp"

#include <cstdlib>
#include <sstream>
#include <string>

namespace nv {
namespace {

// `command -v` is a POSIX shell builtin; on Windows the equivalent is `where`.
// Both exit non-zero when the program is missing, so the return value is the
// same.
bool command_exists(const std::string& name) {
#if defined(_WIN32)
  const std::string probe = "where " + name + " >nul 2>nul";
#else
  const std::string probe = "command -v " + name + " >/dev/null 2>&1";
#endif
  return std::system(probe.c_str()) == 0;
}

std::string env_value(const char* key) {
  const char* raw = std::getenv(key);
  if (raw == nullptr) return {};
  std::string value(raw);
  const std::size_t first = value.find_first_not_of(" \t\r\n");
  if (first == std::string::npos) return {};
  const std::size_t last = value.find_last_not_of(" \t\r\n");
  return value.substr(first, last - first + 1);
}

}  // namespace

std::string capture_backend() {
#if defined(_WIN32)
  if (!env_value("NOTEVOICE_CAPTURE_CMD").empty()) return "custom";
  if (command_exists("notevoice-wasapi")) return "wasapi-helper";
  return "none";
#elif defined(__APPLE__)
  return command_exists("ffmpeg") ? "avfoundation" : "none";
#else
  if (!env_value("NOTEVOICE_CAPTURE_CMD").empty()) return "custom";
  if (command_exists("parec")) return "pulse";
  if (command_exists("pw-record")) return "pipewire";
  if (command_exists("arecord")) return "alsa";
  return "none";
#endif
}

std::string capture_command(bool system_audio, int sample_rate, int channels) {
  if (sample_rate <= 0 || channels <= 0) return {};

  // Operator override wins on every platform: the command must print raw
  // interleaved s16le PCM for the requested rate/channels on stdout.
  const std::string override_command = env_value("NOTEVOICE_CAPTURE_CMD");
  if (!override_command.empty()) return override_command;

  std::ostringstream cmd;
#if defined(__APPLE__)
  if (!command_exists("ffmpeg")) return {};
  // ":0" selects the first audio device (the system output); ":1" is the mic.
  cmd << "ffmpeg -nostdin -loglevel error -f avfoundation -i \""
      << (system_audio ? ":0" : ":1") << "\" -ac " << channels << " -ar " << sample_rate
      << " -f s16le -";
  return cmd.str();
#elif defined(_WIN32)
  // Windows ships no command-line loopback recorder. If the operator installed
  // a WASAPI helper under the expected name, use it with the documented flags.
  if (!command_exists("notevoice-wasapi")) return {};
  cmd << "notevoice-wasapi --rate " << sample_rate << " --channels " << channels
      << (system_audio ? " --loopback" : " --microphone");
  return cmd.str();
#else
  const std::string backend = capture_backend();
  if (backend == "pulse") {
    if (system_audio) {
      cmd << "parec --format=s16le --rate=" << sample_rate << " --channels=" << channels
          << " --device=@DEFAULT_MONITOR@ --latency-msec=40";
    } else {
      cmd << "parec --format=s16le --rate=" << sample_rate << " --channels=" << channels
          << " --latency-msec=40";
    }
    return cmd.str();
  }
  if (backend == "pipewire") {
    cmd << "pw-record --format s16 --rate " << sample_rate << " --channels " << channels;
    if (!system_audio) {
      // pw-record defaults to the default source; monitors are named explicitly.
      cmd << " --target @DEFAULT_AUDIO_SINK@";
    }
    cmd << " -";
    return cmd.str();
  }
  if (backend == "alsa") {
    cmd << "arecord -q -f S16_LE -r " << sample_rate << " -c " << channels << " -t raw";
    return cmd.str();
  }
  return {};
#endif
}

}  // namespace nv
