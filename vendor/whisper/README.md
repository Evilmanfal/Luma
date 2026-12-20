whisper.cpp's sources (https://github.com/ggml-org/whisper.cpp, MIT, see
LICENSE-whisper.cpp) as packed in the whisper-rs-sys 0.14.1 crate, unchanged:
only the files a processor-only Windows build needs. `build.rs`,
`cpp/bridge.cpp` and `src/lib.rs` are Luma's. No CMake or Clang needed.

`ggml-vulkan.cpp` (hearing on the graphics card) is changed, see "Luma:" in it
and in `ggml-backend-reg.cpp`: it finds vulkan-1.dll by itself when it's needed,
and only takes a graphics card of its own. `cpp/vulkan` has Khronos' headers
(Apache-2.0 or MIT, 1.4.370) and the shaders, made ahead with ggml's
vulkan-shaders-gen and glslc 2026.5 from the f32, f16 and q5_1 kinds only (the
rest are 1 byte: a model of another kind needs them made again).
