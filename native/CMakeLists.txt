cmake_minimum_required(VERSION 3.16)
project(notevoice_audio VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)

if(NOT CMAKE_BUILD_TYPE AND NOT CMAKE_CONFIGURATION_TYPES)
  set(CMAKE_BUILD_TYPE Release)
endif()

# MSVC and GCC/Clang spell warnings differently; -Wall/-Wextra are hard errors
# for cl.exe. NOMINMAX stops <windows.h> from defining min/max macros, and
# /utf-8 keeps the string literals in the JSON emitter stable on Windows.
if(MSVC)
  add_compile_options(/W3 /permissive- /utf-8 /EHsc)
  add_compile_definitions(NOMINMAX WIN32_LEAN_AND_MEAN _CRT_SECURE_NO_WARNINGS)
else()
  add_compile_options(-Wall -Wextra)
endif()

add_library(notevoice_audio SHARED
  src/ring_buffer.cpp
  src/resampler.cpp
  src/vad.cpp
  src/mixer.cpp
  src/wav.cpp
  src/capture.cpp
  src/capi.cpp
)
target_include_directories(notevoice_audio PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/include)
target_compile_definitions(notevoice_audio PRIVATE NOTEVIEW_BUILD=1)

if(WIN32)
  # A Windows DLL only exports symbols that are marked, so export the whole
  # C ABI in capi.cpp — that is what the Python engine loads with ctypes and
  # what the CLI links against.
  set_target_properties(notevoice_audio PROPERTIES WINDOWS_EXPORT_ALL_SYMBOLS ON)
endif()

add_executable(notevoice-audio src/main.cpp)
target_link_libraries(notevoice-audio PRIVATE notevoice_audio)

enable_testing()
add_executable(test_audio tests/test_audio.cpp)
target_link_libraries(test_audio PRIVATE notevoice_audio)
add_test(NAME audio_core COMMAND test_audio)

install(TARGETS notevoice_audio notevoice-audio
  RUNTIME DESTINATION bin
  LIBRARY DESTINATION lib
  ARCHIVE DESTINATION lib)
