fn main() {
    println!("cargo::rustc-check-cfg=cfg(probe_variant_b)");
    println!("cargo::rerun-if-env-changed=ACKEE_PROBE_VARIANT");
    if std::env::var("ACKEE_PROBE_VARIANT").as_deref() == Ok("b") {
        println!("cargo::rustc-cfg=probe_variant_b");
    }
}
