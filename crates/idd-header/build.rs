//! Compile `core/parsec-idd.h` as its programs do: as C for the tests to run,
//! and as C++, its demo with it, to see that they are.

fn main() {
    println!("cargo:rerun-if-changed=src/header.c");
    println!("cargo:rerun-if-changed=../../core/parsec-idd.h");
    println!("cargo:rerun-if-changed=../../core/idd-demo.cc");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let compiler = || {
        let mut compiler = cc::Build::new();
        compiler
            .include("../../core")
            .extra_warnings(true)
            .warnings_into_errors(true);
        compiler
    };
    compiler()
        .file("src/header.c")
        .std("c11")
        .compile("parsec-idd-header");
    // /TP: C++, whatever the file is called.
    compiler()
        .file("src/header.c")
        .file("../../core/idd-demo.cc")
        .cpp(true)
        .std("c++14")
        .flag("/TP")
        .compile_intermediates();
}
