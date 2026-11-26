//! `cargo xtask bindgen`: Kotlin or Swift for `kouneli-ffi`, generated from its
//! built library by UniFFI's generator (ADR 0006). The generator's crates are
//! approved for xtask only, and only the `bindgen` feature builds them, so
//! the checks don't need them and no shipped crate can reach them.

use std::path::Path;

/// Writes the bindings for every UniFFI component in `library` into `out`,
/// with the settings in `config`, a `uniffi.toml`, if given.
#[cfg(feature = "bindgen")]
pub fn run(
    library: &Path,
    out: &Path,
    language: &str,
    config: Option<&Path>,
) -> Result<(), String> {
    use uniffi_bindgen::bindings::{GenerateOptions, generate};

    let options = GenerateOptions {
        languages: vec![target(language)?],
        source: utf8(library)?,
        out_dir: utf8(out)?,
        config_override: config.map(utf8).transpose()?,
        ..GenerateOptions::default()
    };
    generate(options).map_err(|e| format!("bindgen: {e:#}"))
}

#[cfg(not(feature = "bindgen"))]
pub fn run(
    _library: &Path,
    _out: &Path,
    language: &str,
    _config: Option<&Path>,
) -> Result<(), String> {
    target(language)?;
    Err(
        "bindgen: build xtask with the generator: cargo run -p xtask --features bindgen -- bindgen ..."
            .to_owned(),
    )
}

#[cfg(feature = "bindgen")]
fn target(language: &str) -> Result<uniffi_bindgen::bindings::TargetLanguage, String> {
    use uniffi_bindgen::bindings::TargetLanguage;
    match language {
        "kotlin" => Ok(TargetLanguage::Kotlin),
        "swift" => Ok(TargetLanguage::Swift),
        other => Err(unknown(other)),
    }
}

#[cfg(not(feature = "bindgen"))]
fn target(language: &str) -> Result<(), String> {
    match language {
        "kotlin" | "swift" => Ok(()),
        other => Err(unknown(other)),
    }
}

fn unknown(language: &str) -> String {
    format!("bindgen: unknown language `{language}`; use kotlin or swift")
}

#[cfg(feature = "bindgen")]
fn utf8(path: &Path) -> Result<camino::Utf8PathBuf, String> {
    camino::Utf8PathBuf::from_path_buf(path.to_path_buf())
        .map_err(|p| format!("bindgen: path is not UTF-8: {}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_kotlin_and_swift_are_generated() {
        assert!(target("kotlin").is_ok());
        assert!(target("swift").is_ok());
        let found = target("python").err().unwrap_or_default();
        assert!(found.contains("unknown language `python`"));
    }
}
