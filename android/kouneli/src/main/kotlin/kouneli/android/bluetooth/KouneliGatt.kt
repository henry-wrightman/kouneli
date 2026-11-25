// Kouneli's GATT service (ADR 0007): one service, two characteristics. The
// connecting side writes without response on one; the serving side notifies
// on the other. Both ask for the largest ATT MTU.

package kouneli.android.bluetooth

import java.util.UUID

object KouneliGatt {
    /** Kouneli's service: the only thing an advertisement carries. */
    val SERVICE: UUID = UUID.fromString("334cd56b-0055-4765-a2d5-a2273dcf669f")

    /** Chunks from the connecting side, written without response. */
    val TO_SERVER: UUID = UUID.fromString("9b6b0786-5d06-49e1-bfbf-7f33e6e4f13d")

    /** Chunks from the serving side, as notifications. */
    val TO_CLIENT: UUID = UUID.fromString("9f713f9a-0456-434f-b1fd-71264681fd50")

    /** The standard descriptor a client writes to turn notifications on. */
    val CLIENT_CONFIG: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")

    /** The ATT MTU both sides ask for; a chunk is at most this less 3. */
    const val MTU = 517

    /** The ATT header a write or notification spends of the MTU. */
    const val ATT_HEADER = 3
}
