// One node the interop suite drives (ADR 0010), as one `amid` would be: its
// own private data directory, Ami's aspect `kizuna.zone` registered, and one
// TCP or UDP interface, or Bluetooth LE between phones.

package ami.rig

import ami.android.bluetooth.AmiBluetooth
import android.content.Context
import java.io.File
import java.io.PrintWriter
import kotlinx.coroutines.runBlocking
import uniffi.ami_ffi.AmiInbound
import uniffi.ami_ffi.AmiNetwork
import uniffi.ami_ffi.AmiNode
import uniffi.ami_ffi.AmiOptions
import uniffi.ami_ffi.AmiPriority
import uniffi.ami_ffi.AmiSendException

/** Ami's aspect in the interop suite, which the reference addresses as `kizuna`, `zone`. */
private const val ASPECT = "kizuna.zone"

class Session(val id: Int, private val context: Context) : AutoCloseable {
    private val dir = File(context.filesDir, "rig/$id")
    private var mode: List<String> = emptyList()
    private var listenPort = 0
    private var node: AmiNode? = null
    private var network: AmiNetwork? = null
    private var bluetooth: AmiBluetooth? = null

    @Synchronized
    fun handle(words: List<String>): String = when (words[0]) {
        "run" -> {
            mode = words.drop(1)
            start()
        }
        "restart" -> {
            stop()
            start()
        }
        "send" -> send(words)
        "status" -> running().status().let {
            "links ${it.links} deliveries_proven ${it.deliveriesProven}"
        }
        else -> "error unknown command ${words[0]}"
    }

    /** Streams this session's messages to [output] until it closes. */
    fun stream(output: PrintWriter) {
        val inbound: AmiInbound = network?.subscribe(ASPECT) ?: run {
            output.println("error not running")
            return
        }
        inbound.use {
            output.println("subscribed")
            while (!output.checkError()) {
                val message = runBlocking { it.recv() } ?: return
                output.println("message ${message.priority.name} ${hex(message.payload)}")
            }
        }
    }

    @Synchronized
    override fun close() {
        stop()
        dir.deleteRecursively()
    }

    private fun start(): String {
        val started = AmiNode.start(privateDirectory().path, AmiOptions())
        node = started
        network = started.network()
        val destination = started.register(ASPECT)
        val port = when (mode.firstOrNull()) {
            "listen" -> runBlocking { started.listen("127.0.0.1:$listenPort") }
                .substringAfterLast(':').toInt()
                .also { listenPort = it }
            "connect" -> 0.also { started.dial(mode[1]) }
            "udp" -> 0.also { runBlocking { started.openUdp("0.0.0.0:${mode[1]}", mode[2]) } }
            "bluetooth" -> 0.also { bluetooth = AmiBluetooth(context, started).also { it.start() } }
            else -> error("run listen, connect HOST:PORT, udp PORT HOST:PORT or bluetooth")
        }
        return "ready ${hex(destination)} $port $id"
    }

    private fun stop() {
        bluetooth?.close()
        bluetooth = null
        network?.close()
        network = null
        node?.close()
        node = null
    }

    private fun running(): AmiNode = node ?: error("not running")

    private fun send(words: List<String>): String {
        val to = unhex(words[1])
        val priority = AmiPriority.valueOf(words[2].uppercase())
        val data = unhex(words.getOrElse(3) { "" })
        val network = network ?: return "error not running"
        return try {
            runBlocking { network.send(to, priority, data) }.close()
            "ok"
        } catch (error: AmiSendException) {
            "error ${error.javaClass.simpleName}"
        }
    }

    /** The session's data directory, private to the app as D10's checks want. */
    private fun privateDirectory(): File {
        dir.mkdirs()
        check(
            dir.setReadable(false, false) && dir.setWritable(false, false) &&
                dir.setExecutable(false, false) && dir.setReadable(true, true) &&
                dir.setWritable(true, true) && dir.setExecutable(true, true),
        ) { "cannot make ${dir.path} private" }
        return dir
    }
}

fun hex(bytes: ByteArray): String = bytes.joinToString("") { "%02x".format(it) }

fun unhex(text: String): ByteArray =
    ByteArray(text.length / 2) { text.substring(it * 2, it * 2 + 2).toInt(16).toByte() }
