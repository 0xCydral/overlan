//! Builds the GBA link: mGBA (`third_party/mgba`, as a static library) and
//! the cable that joins several GBAs (`native/ol_link.c`).
//!
//! Needs `CMake` and a C compiler; `CMAKE` may point at a cmake that is not
//! on the PATH (for example the one Visual Studio installs).

use std::path::PathBuf;

/// `OpenH264` quietly falls back to plain C when `nasm` is missing, which makes
/// the shared screen's encoder about twice as slow. Release builds set
/// `OVERLAN_REQUIRE_NASM` so that never ships unnoticed.
fn require_nasm() {
    println!("cargo:rerun-if-env-changed=OVERLAN_REQUIRE_NASM");
    if std::env::var_os("OVERLAN_REQUIRE_NASM").is_none() {
        return;
    }
    let found = std::process::Command::new("nasm")
        .arg("-v")
        .output()
        .is_ok_and(|output| output.status.success());
    assert!(found, "OVERLAN_REQUIRE_NASM is set but nasm is not on the PATH");
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mgba = root.join("../../third_party/mgba");
    assert!(
        mgba.join("CMakeLists.txt").is_file(),
        "third_party/mgba is missing: run `git submodule update --init`"
    );
    println!("cargo:rerun-if-changed=native/ol_link.c");
    println!("cargo:rerun-if-changed=native/ol_link.h");
    println!("cargo:rerun-if-env-changed=CMAKE");
    require_nasm();

    let mut config = cmake::Config::new(&mgba);
    config.profile("Release").build_target("mgba");
    for (option, value) in OPTIONS {
        config.define(option, value);
    }
    let out = config.build();
    let build = out.join("build");

    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let lib_dir = if build.join("Release").join("mgba.lib").is_file() {
        build.join("Release")
    } else {
        build.clone()
    };
    println!("cargo:rustc-link-search=native={}", lib_dir.display());

    let mut cable = cc::Build::new();
    cable
        .file(root.join("native/ol_link.c"))
        .include(mgba.join("include"))
        .include(mgba.join("src"))
        .include(build.join("include"))
        .define("BUILD_STATIC", None)
        .define("M_CORE_GBA", None)
        .define("HAVE_STRDUP", None)
        .warnings(false);
    if windows {
        cable.define("_CRT_SECURE_NO_WARNINGS", None);
    }
    cable.compile("ol_link");

    // After the cable, which uses it.
    println!("cargo:rustc-link-lib=static=mgba");
    if windows {
        for lib in ["ws2_32", "shlwapi", "shell32", "ole32", "user32"] {
            println!("cargo:rustc-link-lib={lib}");
        }
    } else {
        println!("cargo:rustc-link-lib=m");
        println!("cargo:rustc-link-lib=pthread");
    }
}

/// Only the GBA core, with nothing that needs other libraries.
const OPTIONS: [(&str, &str); 23] = [
    // mGBA asks for an old CMake; CMake 4 needs to be told that is fine.
    ("CMAKE_POLICY_VERSION_MINIMUM", "3.5"),
    ("LIBMGBA_ONLY", "ON"),
    ("BUILD_STATIC", "ON"),
    ("BUILD_SHARED", "OFF"),
    ("CMAKE_POSITION_INDEPENDENT_CODE", "ON"),
    ("M_CORE_GB", "OFF"),
    ("USE_DEBUGGERS", "OFF"),
    ("USE_GDB_STUB", "OFF"),
    ("USE_ZLIB", "OFF"),
    ("USE_PNG", "OFF"),
    ("USE_LIBZIP", "OFF"),
    ("USE_MINIZIP", "OFF"),
    ("USE_SQLITE3", "OFF"),
    ("USE_ELF", "OFF"),
    ("USE_LZMA", "OFF"),
    ("USE_EDITLINE", "OFF"),
    ("USE_FFMPEG", "OFF"),
    ("USE_DISCORD_RPC", "OFF"),
    ("USE_LUA", "OFF"),
    ("ENABLE_SCRIPTING", "OFF"),
    ("USE_EPOXY", "OFF"),
    ("BUILD_GL", "OFF"),
    ("BUILD_GLES2", "OFF"),
];
