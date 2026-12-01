//! Applications' data in announces (spec §12, ADR 0018, D124 to D126).
//! Data is held by name, so it may be set before the destination is
//! registered and goes in its first announce. A change to a registered
//! destination's data is announced at once, within the node's pace. It
//! follows Kouneli mode's field, and `ami.node` never carries any. Peers'
//! announces go to announce streams with the field stripped, whatever
//! routing did with them.

use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};

use bytes::Bytes;
use kouneli_mode::{FIELD_LEN, after_field, opens_with_field};
use kouneli_route::Millis;
use kouneli_types::limits::{ANNOUNCE_DATA_ASPECTS_MAX, ANNOUNCE_DATA_MAX};
use kouneli_types::{AnnounceDataError, Aspect};
use kouneli_wire::{
    ANNOUNCE_MIN_LEN, MAX_PAYLOAD, NAME_HASH_LEN, NameHash, RATCHET_LEN, VerifiedAnnounce,
    destination_hash,
};

use super::Engine;
use super::announce_pace::DataPace;
use super::kouneli_mode::node_name;

/// The bytes the reference reads for a stamp, which Kouneli may add last.
const STAMP_LEN: usize = 18;

// Every announce fits the field, the most data, a stamp and a ratchet.
const _: () = assert!(
    ANNOUNCE_MIN_LEN + FIELD_LEN + ANNOUNCE_DATA_MAX + STAMP_LEN + RATCHET_LEN <= MAX_PAYLOAD
);

/// The data held for each name, the registered names whose change hasn't
/// gone out yet, in the order they changed, and the pace that holds them
/// back. A name waits at most once, so the changes are bounded by the
/// node's destinations.
#[derive(Debug, Default)]
pub(super) struct AnnounceData {
    held: BTreeMap<[u8; NAME_HASH_LEN], Bytes>,
    pub(super) changed: VecDeque<[u8; NAME_HASH_LEN]>,
    pub(super) pace: DataPace,
}

impl Engine {
    /// Sets the data `aspect`'s destination announces; empty data clears
    /// it. If the destination is registered and the data changed, a fresh
    /// announce goes out on every interface as soon as the pace allows,
    /// at `now` if it can.
    ///
    /// # Errors
    ///
    /// [`AnnounceDataError::TooLarge`] above [`ANNOUNCE_DATA_MAX`] bytes,
    /// [`AnnounceDataError::Reserved`] for data opening like Kouneli mode's
    /// field, [`AnnounceDataError::ReservedAspect`] for `ami.node`, and
    /// [`AnnounceDataError::TooManyAspects`] for a new aspect when data is
    /// held for [`ANNOUNCE_DATA_ASPECTS_MAX`] already.
    pub fn set_announce_data(
        &mut self,
        aspect: &Aspect,
        data: Bytes,
        now: Millis,
    ) -> Result<(), AnnounceDataError> {
        let name = NameHash::of(aspect);
        check(&name, &data)?;
        let held = &mut self.announce_data.held;
        let changed = if data.is_empty() {
            held.remove(name.as_bytes()).is_some()
        } else if held.get(name.as_bytes()) == Some(&data) {
            false
        } else {
            if !held.contains_key(name.as_bytes()) && held.len() >= ANNOUNCE_DATA_ASPECTS_MAX {
                return Err(AnnounceDataError::TooManyAspects);
            }
            // A copy, so a slice of a larger buffer doesn't keep all of it.
            held.insert(*name.as_bytes(), Bytes::copy_from_slice(&data));
            true
        };
        let destination = destination_hash(&name, &self.identity);
        let registered = self.destinations.contains_key(&destination);
        if changed && registered {
            // An interface that opens mustn't get the old data again (D133).
            self.latest.remove(&destination);
            // A name already waiting keeps its place.
            if !self.announce_data.changed.contains(name.as_bytes()) {
                self.announce_data.changed.push_back(*name.as_bytes());
            }
            self.announce_changes(now);
        }
        Ok(())
    }

    /// Whether announce streams may be opened for `aspect`.
    ///
    /// # Errors
    ///
    /// [`AnnounceDataError::ReservedAspect`] for `ami.node`, Kouneli mode's.
    pub fn hears_announces(&self, aspect: &Aspect) -> Result<(), AnnounceDataError> {
        if Some(NameHash::of(aspect)) == node_name() {
            return Err(AnnounceDataError::ReservedAspect);
        }
        Ok(())
    }

    /// Hands a peer's verified announce to its aspect's stream, if one is
    /// open: the signed bytes after the random hash, field stripped.
    pub(super) fn hear_announce(&self, announce: &VerifiedAnnounce<'_>) {
        let signed = signed_app_data(announce);
        self.inboxes.hear_announce(
            &announce.name_hash(),
            announce.destination(),
            announce.identity_hash(),
            announce.emission_time(),
            after_field(&signed),
        );
    }

    /// The app data `name`'s announces carry: Kouneli mode's field while the
    /// node offers it, then the application's data.
    pub(super) fn app_data_for(&self, name: &NameHash) -> Vec<u8> {
        let mut app_data = self.announce_app_data().to_vec();
        if let Some(data) = self.announce_data.held.get(name.as_bytes()) {
            app_data.extend_from_slice(data);
        }
        app_data
    }
}

/// Refuses data for `ami.node`, more than [`ANNOUNCE_DATA_MAX`] bytes, or
/// data opening like Kouneli mode's field, in that order (D124).
fn check(name: &NameHash, data: &Bytes) -> Result<(), AnnounceDataError> {
    if Some(*name) == node_name() {
        return Err(AnnounceDataError::ReservedAspect);
    }
    if data.len() > ANNOUNCE_DATA_MAX {
        return Err(AnnounceDataError::TooLarge {
            max: ANNOUNCE_DATA_MAX,
        });
    }
    if opens_with_field(data) {
        return Err(AnnounceDataError::Reserved);
    }
    Ok(())
}

/// What a peer's announce signed after its random hash: the ratchet, if
/// the unsigned context flag says there is one, then the app data. Both of
/// D19's readings give the same bytes, so a relay that moves the first 32
/// bytes of app data into a ratchet can't hide Kouneli mode's field.
pub(super) fn signed_app_data<'a>(announce: &'a VerifiedAnnounce<'_>) -> Cow<'a, [u8]> {
    match announce.ratchet() {
        None => Cow::Borrowed(announce.app_data()),
        Some(ratchet) => Cow::Owned([ratchet.as_slice(), announce.app_data()].concat()),
    }
}
