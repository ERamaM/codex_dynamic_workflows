fn main() {
    if let Ok(host) = std::env::var("HOST") {
        println!("cargo:rustc-env=XTASK_HOST={host}");
    }
}
