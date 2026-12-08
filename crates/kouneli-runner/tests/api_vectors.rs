//! The section 12 conformance vectors, shared with Ithrane, against both
//! backends (invariant API-2): the simulator, and real nodes over TCP.
//! They live here rather than in `kouneli-sim` because any crate may use the
//! simulator in its tests, but the simulator may not depend on the runner.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;
mod vectors;

use vectors::nodes::NodeHarness;
use vectors::sim::SimHarness;

#[test]
fn api_2_the_simulator_passes_every_vector() {
    let cases = vectors::cases();
    assert!(cases.len() >= 10, "found {} cases", cases.len());
    for case in &cases {
        eprintln!("simulator: {}", case.name);
        vectors::run(case, &mut SimHarness::new(case));
    }
}

#[test]
fn api_2_real_nodes_over_tcp_pass_every_vector() {
    for case in &vectors::cases() {
        eprintln!("real nodes: {}", case.name);
        vectors::run(case, &mut NodeHarness::new(case));
    }
}
