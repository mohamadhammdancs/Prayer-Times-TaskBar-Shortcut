// Checks the embedded program files are there and adds the icon / manifest / version info.
#[path = "../res/resources.rs"]
mod resources;

fn main() {
    println!("cargo:rerun-if-env-changed=BH_PAYLOAD_DIR");
    let dir = std::env::var("BH_PAYLOAD_DIR").expect("set BH_PAYLOAD_DIR to the folder with prayerbar.exe");
    let p = std::path::Path::new(&dir).join("prayerbar.exe");
    assert!(p.exists(), "missing payload file {}", p.display());
    println!("cargo:rerun-if-changed={}", p.display());
    let manifest_dir = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let res = manifest_dir.parent().unwrap().join("res");
    resources::embed(&res, "PrayerBar Setup");
}
