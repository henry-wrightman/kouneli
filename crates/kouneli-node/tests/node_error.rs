//! `NodeError` is an ordinary error, so `?` boxes it (`docs/using-kouneli.md`).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::error::Error;

use kouneli_node::NodeError;

#[test]
fn node_errors_are_errors() {
    let boxed = || -> Result<(), Box<dyn Error>> { Err(NodeError::Config)? };
    let error = boxed().unwrap_err();
    assert_eq!(error.to_string(), "the routing settings are out of range");
    assert!(error.is::<NodeError>());
}
