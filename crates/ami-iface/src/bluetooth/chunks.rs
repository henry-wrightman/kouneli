//! Splitting framed packets into GATT chunks (ADR 0007), with no I/O. It
//! holds one frame at a time, so what it buffers is bounded by the largest
//! frame: the MTU, escaped, between two flags.

/// The smallest chunk: the default ATT MTU of 23 bytes, less 3 for the
/// write or notification's header.
pub const CHUNK_MIN: usize = 20;
/// The largest chunk: an attribute value is at most 512 bytes.
pub const CHUNK_MAX: usize = 512;

/// One frame, handed out in chunks.
#[derive(Debug, Default)]
pub struct Chunker {
    frame: Vec<u8>,
    sent: usize,
}

impl Chunker {
    /// Whether the frame has been handed out, so another may start.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sent >= self.frame.len()
    }

    /// Starts on `frame`, dropping whatever was left of the last.
    pub fn start(&mut self, frame: Vec<u8>) {
        self.frame = frame;
        self.sent = 0;
    }

    /// The next chunk of at most `size` bytes, held to the GATT limits, or
    /// `None` once the frame has been handed out.
    pub fn next_chunk(&mut self, size: usize) -> Option<Vec<u8>> {
        let size = size.clamp(CHUNK_MIN, CHUNK_MAX);
        let rest = self
            .frame
            .get(self.sent..)
            .filter(|rest| !rest.is_empty())?;
        let chunk = rest.get(..size.min(rest.len()))?.to_vec();
        self.sent = self.sent.saturating_add(chunk.len());
        Some(chunk)
    }
}

#[cfg(test)]
mod tests {
    use super::{CHUNK_MAX, CHUNK_MIN, Chunker};

    #[test]
    fn a_frame_comes_out_in_order_in_chunks_of_at_most_the_size() {
        let frame: Vec<u8> = (0..=255).collect();
        let mut chunker = Chunker::default();
        assert!(chunker.is_empty());
        chunker.start(frame.clone());
        let mut back = Vec::new();
        while let Some(chunk) = chunker.next_chunk(100) {
            assert!(!chunk.is_empty() && chunk.len() <= 100);
            back.extend(chunk);
        }
        assert_eq!(back, frame);
        assert!(chunker.is_empty());
    }

    #[test]
    fn the_size_is_held_to_the_gatt_limits() {
        let mut chunker = Chunker::default();
        chunker.start(vec![1; 2 * CHUNK_MAX]);
        assert_eq!(chunker.next_chunk(0).map(|c| c.len()), Some(CHUNK_MIN));
        assert_eq!(
            chunker.next_chunk(usize::MAX).map(|c| c.len()),
            Some(CHUNK_MAX)
        );
    }

    #[test]
    fn starting_a_frame_drops_what_was_left() {
        let mut chunker = Chunker::default();
        chunker.start(vec![1; 50]);
        assert!(chunker.next_chunk(CHUNK_MIN).is_some());
        chunker.start(vec![2; 3]);
        assert_eq!(chunker.next_chunk(CHUNK_MIN), Some(vec![2; 3]));
        assert_eq!(chunker.next_chunk(CHUNK_MIN), None);
    }
}
