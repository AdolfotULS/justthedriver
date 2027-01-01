fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // A library planted next to the program would run as administrator. This leaves only the ones of
    // Windows; `only_system_libraries` does the same for those loaded later.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    // Installing drivers and writing machine settings need administrator rights.
    println!("cargo:rustc-link-arg-bin=JustTheDriver=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bin=JustTheDriver=/MANIFESTUAC:level='requireAdministrator' uiAccess='false'"
    );
}
