//! The built-in vector files are every file in `spec/vectors/api`, each
//! read whole and valid.

// Marks this file as test code, so Clippy lets it unwrap.
#![cfg(test)]
#![cfg(not(target_arch = "wasm32"))]

use std::path::PathBuf;

#[test]
fn every_vector_file_is_built_in() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec/vectors/api");
    let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".toml"))
        .collect();
    on_disk.sort();
    let built_in: Vec<&str> = kouneli_vectors::FILES
        .iter()
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(on_disk, built_in);
    for (name, text) in kouneli_vectors::FILES {
        assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), text);
    }
}

#[test]
fn every_case_parses() {
    let cases = kouneli_vectors::cases().unwrap();
    assert!(cases.len() >= 28, "found {} cases", cases.len());
    assert!(cases.iter().all(|case| !case.steps.is_empty()));
}

#[test]
fn unknown_keys_and_ops_are_refused() {
    let base = "format = 1\nspec = []\ninvariants = []\ndescription = \"d\"\n";
    let case = "[[case]]\nname = \"c\"\ndescription = \"d\"\nnodes = [\"a\"]\n";
    let parse = |extra: &str| kouneli_vectors::cases_from(&format!("{base}{case}{extra}"));
    assert!(parse("[[case.step]]\nop = \"settle\"\n").is_ok());
    assert!(parse("[[case.step]]\nop = \"settle\"\nnode = \"a\"\n").is_err());
    assert!(parse("[[case.step]]\nop = \"sleep\"\n").is_err());
    assert!(parse("").is_err(), "a case with no steps");
    let misspelt = "[[case.step]]\nop = \"send\"\nfrom = \"a\"\nto = \"a\"\naspect = \"x.y\"\n\
                    class = \"sync\"\npayload = { len = 1, byte = 1 }\nexpect = \"ok\"\nhold = 5\n";
    assert!(parse(misspelt).is_err());
}
