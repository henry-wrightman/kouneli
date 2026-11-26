// Where a phone keeps a node's keys (ADR 0009): in the app's no-backup
// directory, in credential-encrypted storage. File-based encryption covers
// them at rest, Auto Backup leaves them out, and they never cross into
// Kotlin: the Rust side reads them, with D10's checks.

package kouneli.android

import android.content.Context
import java.io.File
import java.io.IOException
import uniffi.kouneli_ffi.KouneliNode
import uniffi.kouneli_ffi.KouneliOptions

/** The node's directory under the app's no-backup directory. */
internal const val DIRECTORY = "ami"

/**
 * Starts a node whose keys and emission-time file live in [context]'s no-backup directory. Pass
 * an ordinary context, not one for device-protected storage: the node then starts only once the
 * user has unlocked the phone after it booted (ADR 0009). Apps should also leave the directory
 * out of their backup rules.
 */
fun KouneliNode.Companion.start(context: Context, options: KouneliOptions = KouneliOptions()): KouneliNode =
    KouneliNode.start(dataDirectory(context.noBackupFilesDir).path, options)

/** `base`'s node directory, made if needed, that only the app's own user may use (mode 0700). */
internal fun dataDirectory(base: File): File {
    val dir = File(base, DIRECTORY)
    if (!dir.isDirectory && !dir.mkdirs()) {
        throw IOException("cannot make ${dir.path}")
    }
    // Nobody else may read, write or list it: D10's checks refuse otherwise.
    val ownerOnly = dir.setReadable(false, false) && dir.setWritable(false, false) &&
        dir.setExecutable(false, false) && dir.setReadable(true, true) &&
        dir.setWritable(true, true) && dir.setExecutable(true, true)
    if (!ownerOnly) {
        throw IOException("cannot make ${dir.path} private")
    }
    return dir
}
