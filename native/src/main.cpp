// notevoice-audio: streaming capture helper.
//
// Reads raw little-endian 16-bit PCM from stdin (pipe from parec, ffmpeg,
// arecord or a browser capture daemon), resamples to 16 kHz mono, runs voice
// activity detection and emits JSON-lines events so the gateway can build a
// live transcript. Optionally writes the detected speech to a WAV file.
//
//   ffmpeg -f pulse -i default -f s16le -ac 1 -ar 48000 - | notevoice-audio
//   (the input is piped raw PCM; see docs/capture.md)
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

#include "notevoice/audio.hpp"

#if defined(_WIN32)
#include <fcntl.h>
#include <io.h>
#endif

namespace {

// MSVC names the pipe helpers _popen/_pclose, and Windows opens stdin in text
// mode by default — which would corrupt raw 16-bit PCM (0x1A = EOF, CR/LF
// translation). Both are handled here so the pipeline is byte-exact.
FILE* pipe_open(const std::string& command) {
#if defined(_WIN32)
  return _popen(command.c_str(), "rb");
#else
  return ::popen(command.c_str(), "r");
#endif
}

void pipe_close(FILE* stream) {
#if defined(_WIN32)
  _pclose(stream);
#else
  ::pclose(stream);
#endif
}

void set_binary_stdin() {
#if defined(_WIN32)
  _setmode(_fileno(stdin), _O_BINARY);
#endif
}

void usage() {
  std::fprintf(stderr,
               "notevoice-audio - offline capture/VAD stream processor\n\n"
               "usage: notevoice-audio [options] < pcm_s16le\n\n"
               "  --in-rate HZ       input sample rate (default 48000)\n"
               "  --out-rate HZ      working sample rate (default 16000)\n"
               "  --channels N       input channels (default 1)\n"
               "  --threshold DB     VAD threshold in dBFS (default -42)\n"
               "  --hangover-ms MS   silence tolerated inside an utterance (default 320)\n"
               "  --wav PATH         write detected speech to a 16 kHz mono WAV\n"
               "  --source NAME      stdin | mic | system (system = OS loopback capture)\n"
               "  --capture-cmd CMD  explicit recorder command that prints s16le PCM\n"
               "  --seconds N        stop after N seconds of capture (0 = until EOF)\n"
               "  --json             emit JSON-lines events (default)\n"
               "  --quiet            only emit speech start/end events\n"
               "  --help             show this help\n");
}

}  // namespace

int main(int argc, char** argv) {
  int in_rate = 48000;
  int out_rate = 16000;
  int channels = 1;
  float threshold = -42.0f;
  int hangover_ms = 320;
  bool quiet = false;
  std::string wav_path;
  std::string source = "stdin";
  std::string explicit_command;
  int capture_seconds = 0;

  for (int i = 1; i < argc; ++i) {
    const std::string arg = argv[i];
    auto next = [&](const char* name) -> std::string {
      if (i + 1 >= argc) {
        std::fprintf(stderr, "missing value for %s\n", name);
        std::exit(2);
      }
      return argv[++i];
    };
    if (arg == "--help" || arg == "-h") {
      usage();
      return 0;
    } else if (arg == "--in-rate") {
      in_rate = std::atoi(next("--in-rate").c_str());
    } else if (arg == "--out-rate") {
      out_rate = std::atoi(next("--out-rate").c_str());
    } else if (arg == "--channels") {
      channels = std::atoi(next("--channels").c_str());
    } else if (arg == "--threshold") {
      threshold = static_cast<float>(std::atof(next("--threshold").c_str()));
    } else if (arg == "--hangover-ms") {
      hangover_ms = std::atoi(next("--hangover-ms").c_str());
    } else if (arg == "--wav") {
      wav_path = next("--wav");
    } else if (arg == "--source") {
      source = next("--source");
    } else if (arg == "--capture-cmd") {
      explicit_command = next("--capture-cmd");
    } else if (arg == "--seconds") {
      capture_seconds = std::atoi(next("--seconds").c_str());
    } else if (arg == "--json") {
      quiet = false;
    } else if (arg == "--quiet") {
      quiet = true;
    } else {
      std::fprintf(stderr, "unknown flag: %s\n", arg.c_str());
      usage();
      return 2;
    }
  }

  if (in_rate <= 0 || out_rate <= 0 || channels < 1) {
    std::fprintf(stderr, "invalid audio parameters\n");
    return 2;
  }

  std::string capture_command = explicit_command;
  if (capture_command.empty()) {
    if (source == "system") {
      capture_command = nv::capture_command(true, in_rate, channels);
    } else if (source == "mic") {
      capture_command = nv::capture_command(false, in_rate, channels);
    } else if (source != "stdin") {
      std::fprintf(stderr, "unknown source '%s' (stdin|mic|system)\n", source.c_str());
      return 2;
    }
  }
  if ((source == "system" || source == "mic") && capture_command.empty()) {
    const std::string backend = nv::capture_backend();
    std::fprintf(stderr,
                 "no capture recorder available (backend: %s). Install parec/pw-record/arecord "
                 "or pass --capture-cmd.\n",
                 backend.c_str());
    return 3;
  }

  set_binary_stdin();

  FILE* input = stdin;
  if (!capture_command.empty()) {
    if (quiet) std::fprintf(stderr, "capturing with: %s\n", capture_command.c_str());
    input = pipe_open(capture_command);
    if (input == nullptr) {
      std::fprintf(stderr, "failed to start the capture recorder\n");
      return 3;
    }
  }

  nv::Resampler resampler(in_rate, out_rate, channels);
  nv::Vad vad(out_rate, threshold, hangover_ms, 20);

  std::vector<float> speech;
  std::vector<unsigned char> raw(8192);
  std::size_t out_frames_total = 0;
  bool was_active = false;
  double speech_start_s = 0.0;

  const auto emit_time = [&](double seconds) {
    const long long centis = static_cast<long long>(seconds * 100.0 + 0.5);
    return centis;
  };

  const std::size_t limit_frames =
      capture_seconds > 0 ? static_cast<std::size_t>(capture_seconds) * out_rate : 0;

  while (true) {
    if (limit_frames > 0 && out_frames_total >= limit_frames) break;
    const std::size_t n = std::fread(raw.data(), 1, raw.size(), input);
    if (n == 0) break;
    const std::size_t usable = n - (n % (2 * static_cast<std::size_t>(channels)));
    if (usable == 0) continue;

    const std::vector<float> pcm = nv::decode_pcm_s16le(raw.data(), usable, channels);
    const std::vector<float> resampled = resampler.process(pcm.data(), pcm.size() / channels);
    if (resampled.empty()) continue;

    const std::size_t frames = resampled.size() / static_cast<std::size_t>(channels);
    const bool active_before = vad.active();
    const bool active = vad.push(resampled.data(), frames);

    if (active && !active_before) {
      speech_start_s = static_cast<double>(out_frames_total) / out_rate;
      std::printf("{\"event\":\"speech_start\",\"t\":%.2f,\"level_db\":%.1f}\n", speech_start_s,
                  static_cast<double>(vad.level_db()));
      std::fflush(stdout);
    }
    if (!active && active_before) {
      const double end_s = static_cast<double>(out_frames_total + frames) / out_rate;
      std::printf("{\"event\":\"speech_end\",\"t\":%.2f,\"duration\":%.2f}\n", end_s,
                  end_s - speech_start_s);
      std::fflush(stdout);
    }

    if (active && !wav_path.empty()) {
      speech.insert(speech.end(), resampled.begin(), resampled.end());
    }
    if (!quiet && (out_frames_total % static_cast<std::size_t>(out_rate / 2)) < frames) {
      std::printf("{\"event\":\"level\",\"t\":%.2f,\"level_db\":%.1f,\"active\":%s}\n",
                  static_cast<double>(out_frames_total) / out_rate,
                  static_cast<double>(vad.level_db()), active ? "true" : "false");
      std::fflush(stdout);
    }

    out_frames_total += frames;
    was_active = active;
  }

  if (was_active) {
    std::printf("{\"event\":\"speech_end\",\"t\":%.2f,\"duration\":%.2f}\n",
                static_cast<double>(out_frames_total) / out_rate,
                static_cast<double>(out_frames_total) / out_rate - speech_start_s);
    std::fflush(stdout);
  }

  std::printf("{\"event\":\"stream_end\",\"frames\":%zu,\"seconds\":%.2f}\n", out_frames_total,
              static_cast<double>(out_frames_total) / out_rate);
  std::fflush(stdout);

  if (input != stdin) {
    pipe_close(input);
  }

  if (!wav_path.empty() && !speech.empty()) {
    const std::size_t frames = speech.size() / static_cast<std::size_t>(channels);
    if (!nv::wav_write_int16(wav_path, speech.data(), frames, channels, out_rate)) {
      std::fprintf(stderr, "failed to write %s\n", wav_path.c_str());
      return 1;
    }
  }

  (void)emit_time;
  return 0;
}
