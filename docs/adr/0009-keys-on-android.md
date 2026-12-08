# ADR 0009: Keys on Android stay a file in the no-backup directory

Status: accepted (2026-11-20), by the human. Its helper comes with ADR 0008's Kotlin library.

## Context

Phase 2 item 9 asks for keys on Android "kept with the Android keystore, or encrypted at rest under a key it holds; never leaving the device (§5)". D10's data-directory checks should still hold where the platform has them. Other decisions bound it:

- **ADR 0006 point 6:** keys never cross into Kotlin, and there is no export.
- **ADR 0006 rule 7:** no callbacks from Rust into Kotlin.
- **Signing and key agreement happen in Rust** (`kouneli-crypto`, D2): Ed25519 for announces and proofs, X25519 for links, at every send and every link.

There are three ways to hold the keys:

- **A. The identity in the Android Keystore.** KeyMint can hold Curve25519 keys on newer devices, but Rust can't use a key it can't read. Every signature and every link's key agreement would call into Kotlin, which breaks rule 7. Hardware support also varies, and not every phone has it.
- **B. The keys file encrypted under a Keystore key.** Either Kotlin decrypts the file and hands the bytes to Rust, so the keys cross into Kotlin, which breaks point 6. Or the wrapping key leaves the Keystore, which defeats it.
- **C. The keys file as on Linux, in the app's private, no-backup directory.** Android already does what item 9 asks:
  - **Each app has its own user.** Its private directory belongs to that user, so D10's checks for owner and mode hold as on Linux.
  - **Every device launched with Android 10 or later uses file-based encryption.** Files in the default, credential-encrypted storage are encrypted at rest under keys bound to the lock screen credential, and are unreadable until the user first unlocks after boot.
  - **`getNoBackupFilesDir()` is left out of Auto Backup,** so the keys aren't copied to the cloud.

## Decision

1. **C: the keys file stays in the data directory, and that directory is the app's no-backup directory.**
   - ADR 0008's library gives Kotlin `KouneliNode.start(context, options)`, which passes `context.noBackupFilesDir`, so an app can't pick a directory that's backed up by mistake.
   - Rust is unchanged: `keys::load_or_create` and its checks run as they do.
2. **Credential-encrypted storage only.** The node starts after the user first unlocks the phone, not in Direct Boot. A relay rebooted overnight starts relaying once it's unlocked.
3. **Apps exclude the directory in their backup rules as well:** `dataExtractionRules` from Android 12, and `fullBackupContent` before. The library's documentation says so. A library can't set an app's rules itself.
4. **No Keystore, no export, no callbacks.** Kotlin never sees key bytes, and Rust never waits on Kotlin to sign.

## Consequences

- **Item 9 needs no change in Rust.** The Kotlin helper is `KouneliNode.start(context, options)` in `android/kouneli` (`DataDirectory.kt`), which makes `noBackupFilesDir/kouneli` with mode 0700.
- **A phone's identity is lost with the app's data:** uninstalling, clearing storage, or a factory reset. Ithrane's accounts must not depend on a phone's Kouneli identity surviving that, which is already true of a laptop's.
- **The strength is Android's:** the lock screen credential and the device's KeyMint. A device with no lock screen keeps the files encrypted at rest under keys anyone holding the phone can unlock.

## Not verified

- That device-to-device transfer (Android 12 and later) also leaves out `getNoBackupFilesDir()`. Google's documentation says it's excluded from Auto Backup, and Auto Backup covers both cloud backup and device-to-device transfer, but no page says so of the no-backup directory directly. The backup rules in point 3 cover this either way.
- Devices launched before Android 10 without file-based encryption. The minimum API is 24 (`just android`).
- On a device or emulator: that D10's checks pass in an app's no-backup directory, and that a backup leaves it out.

## Revisit when

- Rust can use a hardware-held Curve25519 key without callbacks.
- Ithrane's threat model needs keys that resist extraction from an unlocked, compromised phone.
