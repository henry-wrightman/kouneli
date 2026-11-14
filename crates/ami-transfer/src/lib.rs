//! Chunked transfer (spec §10, decision register D8, D26): payloads larger
//! than one message, split into pieces that fit a link message and
//! reassembled with an integrity check.
//!
//! Reassembly buffers are the likeliest target for exhausting memory (D8),
//! so a transfer states its size before any data arrives, and one that would
//! pass a limit is refused before anything is allocated.
