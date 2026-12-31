fn main() {
    // winit loads XKB dynamically. The X11 bridge also needs libxcb-xkb.
    // DT_RPATH lets that second lookup use the same private location.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bin=ShayFind=-Wl,--disable-new-dtags,-rpath,$ORIGIN/lib");
    }
}
