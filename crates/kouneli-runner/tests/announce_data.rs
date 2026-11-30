//! A running node's handle sets announce data in its engine and opens
//! announce streams (ADR 0018, D124, D125), and passes refusals back.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use bytes::Bytes;
use kouneli_core::{AnnounceDataError, Aspect, InboundConfig, Network};
use kouneli_runner::NodeOptions;

/// The most announce data spec §12 allows.
const ANNOUNCE_DATA_MAX: usize = 256;

#[test]
fn the_handle_sets_announce_data_opens_streams_and_passes_refusals_back() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let node = support::start_with(InboundConfig::default(), NodeOptions::default());
        let network = node.network();
        let aspect = Aspect::new("vectors.data").unwrap();
        let fits = Bytes::from(vec![1; ANNOUNCE_DATA_MAX]);
        assert_eq!(network.set_announce_data(&aspect, fits), Ok(()));
        let over = Bytes::from(vec![1; ANNOUNCE_DATA_MAX + 1]);
        let max = ANNOUNCE_DATA_MAX;
        assert_eq!(
            network.set_announce_data(&aspect, over),
            Err(AnnounceDataError::TooLarge { max })
        );
        let reserved = Aspect::new("ami.node").unwrap();
        let refused = network.announces(&reserved).err();
        assert_eq!(refused, Some(AnnounceDataError::ReservedAspect));
        assert!(network.announces(&aspect).unwrap().is_empty());
    });
}
