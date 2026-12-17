fn main() {
    // Link flags printed here would apply to every binary.
    for library in ["espeak-ng", "libpulse-simple"] {
        if let Ok(found) = pkg_config::Config::new()
            .cargo_metadata(false)
            .probe(library)
        {
            for path in found.link_paths {
                println!("cargo:rustc-link-search=native={}", path.display());
            }
        }
    }
}
