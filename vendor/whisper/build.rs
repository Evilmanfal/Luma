// Compiles whisper.cpp and ggml's CPU and Vulkan parts, without CMake. Built for any
// processor with AVX2 (2013 on), not for the one it's built on; `supported`
// in lib.rs says whether this one has it.
use std::fmt::Write;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=cpp");
    let g = Path::new("cpp/ggml/src");
    let cpu = g.join("ggml-cpu");
    let mut c = cc::Build::new();
    let mut cpp = cc::Build::new();
    for b in [&mut c, &mut cpp] {
        b.include("cpp/ggml/include").include(g).include(&cpu).include("cpp/whisper").warnings(false).opt_level(2);
        for (k, v) in [("GGML_VERSION", "\"0\""), ("GGML_COMMIT", "\"0\""), ("WHISPER_VERSION", "\"1\""), ("GGML_SCHED_MAX_COPIES", "4")] {
            b.define(k, v);
        }
        for k in ["GGML_USE_CPU", "GGML_USE_CPU_REPACK", "GGML_USE_VULKAN", "GGML_VULKAN_COOPMAT_GLSLC_SUPPORT", "GGML_VULKAN_INTEGER_DOT_GLSLC_SUPPORT", "NDEBUG", "_CRT_SECURE_NO_WARNINGS", "GGML_AVX2", "GGML_FMA", "GGML_F16C", "__FMA__", "__F16C__", "__SSE3__", "__SSSE3__"] {
            b.define(k, None);
        }
        b.define("_WIN32_WINNT", "0x0A00");
        if b.get_compiler().is_like_msvc() {
            b.flag("/arch:AVX2").flag("/utf-8").flag("/bigobj").flag("/EHs");
        } else {
            b.flag("-mavx2").flag("-mfma").flag("-mf16c");
        }
    }
    c.std("c11");
    cpp.cpp(true).std("c++17");
    for f in ["ggml.c", "ggml-alloc.c", "ggml-quants.c", "ggml-cpu/ggml-cpu.c", "ggml-cpu/quants.c", "ggml-cpu/arch/x86/quants.c"] {
        c.file(g.join(f));
    }
    for f in ["ggml.cpp", "ggml-backend.cpp", "ggml-backend-reg.cpp", "ggml-opt.cpp", "ggml-threading.cpp", "gguf.cpp", "ggml-vulkan.cpp"] {
        cpp.file(g.join(f));
    }
    for f in ["ggml-cpu.cpp", "repack.cpp", "hbm.cpp", "traits.cpp", "amx/amx.cpp", "amx/mmq.cpp", "binary-ops.cpp", "unary-ops.cpp", "vec.cpp", "ops.cpp", "arch/x86/repack.cpp"] {
        cpp.file(cpu.join(f));
    }
    cpp.include("cpp/vulkan").include("cpp/vulkan/include").file(shaders());
    cpp.file("cpp/whisper/whisper.cpp").file("cpp/bridge.cpp");
    cpp.compile("luma_whisper_cpp");
    c.compile("luma_whisper_c");
    println!("cargo:rustc-link-lib=advapi32");
}

/// The shaders (made ahead, so nobody needs the Vulkan tools to build Luma) as
/// the C++ file ggml's own tool would write.
fn shaders() -> std::path::PathBuf {
    let dir = Path::new("cpp/vulkan");
    let read = |f: &str| std::fs::read(dir.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
    let (header, all) = (String::from_utf8(read("ggml-vulkan-shaders.hpp")).unwrap(), read("shaders.bin"));
    let mut out = String::from("#include \"ggml-vulkan-shaders.hpp\"\n");
    let mut rest = &all[..];
    // "extern unsigned char NAME_data[SIZE];", in the order they're packed.
    for line in header.lines() {
        let Some((name, size)) = line.strip_prefix("extern unsigned char ").filter(|l| !l.starts_with('*')).and_then(|l| l.strip_suffix("];")?.split_once('[')) else { continue };
        let (shader, after) = rest.split_at(size.parse().unwrap());
        rest = after;
        write!(out, "unsigned char {name}[{size}] = {{").unwrap();
        for b in shader {
            write!(out, "{b},").unwrap();
        }
        out.push_str("};\n");
    }
    assert!(rest.is_empty(), "shaders.bin doesn't go with its header");
    out.push_str(&String::from_utf8(read("shader-tables.inc")).unwrap());
    let path = Path::new(&std::env::var("OUT_DIR").unwrap()).join("shaders.cpp");
    std::fs::write(&path, out).unwrap();
    path
}
