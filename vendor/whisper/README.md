whisper.cpp's sources (https://github.com/ggml-org/whisper.cpp, MIT, see
LICENSE-whisper.cpp) as packed in the whisper-rs-sys 0.14.1 crate, unchanged:
only the files a processor-only Windows build needs. `build.rs`,
`cpp/bridge.cpp` and `src/lib.rs` are Luma's. No CMake or Clang needed.
