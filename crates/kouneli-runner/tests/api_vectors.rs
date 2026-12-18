//! The section 12 conformance vectors, shared with Ithrane, against both
//! backends (invariant API-2): the simulator, and real nodes over TCP.
//! They live here rather than in `kouneli-sim` because any crate may use the
//! simulator in its tests, but the simulator may not depend on the runner.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;
mod vectors;

use kouneli_vectors::{cases, ready, run};
use vectors::nodes::NodeHarness;
use vectors::sim::SimHarness;

#[test]
fn api_2_the_simulator_passes_every_vector() {
    let cases = cases().unwrap();
    assert!(cases.len() >= 10, "found {} cases", cases.len());
    for case in &cases {
        eprintln!("simulator: {}", case.name);
        let ran = ready(run(case, &mut SimHarness::new(case)));
        ran.expect("the simulator never waits").unwrap();
    }
}

#[test]
fn api_2_real_nodes_over_tcp_pass_every_vector() {
    for case in &cases().unwrap() {
        eprintln!("real nodes: {}", case.name);
        // The harness blocks inside its waits, so the run never waits.
        let ran = ready(run(case, &mut NodeHarness::new(case)));
        ran.expect("the harness blocks rather than wait").unwrap();
    }
}
