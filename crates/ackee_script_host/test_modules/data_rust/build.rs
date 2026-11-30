fn main() {
    println!("cargo::rustc-check-cfg=cfg(data_variant_b)");
    println!("cargo::rerun-if-env-changed=ACKEE_DATA_VARIANT");
    if std::env::var("ACKEE_DATA_VARIANT").as_deref() == Ok("b") {
        println!("cargo::rustc-cfg=data_variant_b");
    }
}
