//! Compiles cpp/matcher.cpp and links the three OpenCV libraries it uses.
//! Needs: libopencv-features2d-dev libopencv-calib3d-dev libusb-1.0-0-dev

fn main() {
    // Without this check, the USB part would quietly be built from an old copy of libusb.
    println!("cargo::rerun-if-env-changed=PKG_CONFIG_PATH");
    let found = std::process::Command::new("pkg-config")
        .args(["--exists", "libusb-1.0"])
        .status();
    assert!(
        found.is_ok_and(|s| s.success()),
        "Please install: pkg-config libusb-1.0-0-dev"
    );
    println!("cargo::rerun-if-changed=cpp/matcher.cpp");
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .include("/usr/include/opencv4")
        .warnings_into_errors(true)
        // End the program if a mistake in the C++ code writes past the end of a buffer.
        .flag("-fstack-protector-strong")
        .flag("-fstack-clash-protection")
        .flag_if_supported("-fcf-protection")
        .flag("-U_FORTIFY_SOURCE")
        .flag("-D_FORTIFY_SOURCE=3")
        .define("_GLIBCXX_ASSERTIONS", None)
        .file("cpp/matcher.cpp")
        .compile("fp0081_matcher");
    for library in ["opencv_core", "opencv_features2d", "opencv_calib3d"] {
        println!("cargo::rustc-link-lib={library}");
    }
}
