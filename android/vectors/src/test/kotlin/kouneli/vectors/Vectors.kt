// The section 12 conformance vectors (invariant API-2), as
// `cargo xtask vectors-json` writes them from spec/vectors/api: read
// strictly, so a misspelt key can't make a case skip what it meant to test.

package kouneli.vectors

import java.io.File
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import uniffi.kouneli_ffi.KouneliPriority

/** A payload's length: exact, or relative to the sender's `max_payload`. */
sealed interface Len {
    data class Exact(val len: Int) : Len
    data object Max : Len
    data object MaxPlusOne : Len
}

data class Payload(val len: Len, val byte: Int) {
    /** The bytes to send, given the sender's `max_payload`. */
    fun bytes(max: Int): ByteArray = ByteArray(
        when (len) {
            is Len.Exact -> len.len
            Len.Max -> max
            Len.MaxPlusOne -> max + 1
        },
    ) { byte.toByte() }
}

sealed interface Step {
    data class Subscribe(val node: String, val aspect: String) : Step
    data class Send(
        val from: String,
        val to: String,
        val aspect: String,
        val priority: KouneliPriority,
        val payload: Payload,
        /** Milliseconds to hold it for; zero is a plain send. */
        val holdMs: Long,
        /** How many times it is sent, each expecting [expect]. */
        val times: Int,
        /** `null` for "ok", else the error kind. */
        val expect: String?,
    ) : Step
    data object Settle : Step
    data class ExpectInbound(
        val node: String,
        val aspect: String,
        val payloads: List<Payload>,
        val dropped: Long,
    ) : Step
    data class ExpectLinkQuality(val node: String, val peer: String, val present: Boolean) : Step

    data class DefineGroup(
        val node: String,
        val group: String,
        val aspect: String,
        val members: List<String>,
        /** `null` for "ok", else the group error kind. */
        val expect: String?,
    ) : Step

    data class ForgetGroup(val node: String, val group: String) : Step

    data class SendGroup(
        val from: String,
        val group: String,
        val priority: KouneliPriority,
        val payload: Payload,
        val tried: List<String>,
        /** `null` for "ok", else the error kind. */
        val expect: String?,
    ) : Step

    data class SetAnnounceData(
        val node: String,
        val aspect: String,
        val data: List<Byte>,
        /** `null` for "ok", else the announce data error kind. */
        val expect: String?,
    ) : Step

    data class Announces(
        val node: String,
        val aspect: String,
        /** `null` for "ok", else the announce data error kind. */
        val expect: String?,
    ) : Step

    data class ExpectAnnounces(
        val node: String,
        val aspect: String,
        /** Each announce in the order the stream yields it: the node that made it, and its data. */
        val heard: List<Pair<String, List<Byte>>>,
        val dropped: Long,
    ) : Step
}

data class Case(
    val name: String,
    val nodes: List<String>,
    val inboundCapacity: Int?,
    val steps: List<Step>,
)

/** Every case in every vector file, files in name order. */
fun cases(path: String): List<Case> {
    val files = Json.parseToJsonElement(File(path).readText()).jsonArray
    require(files.isNotEmpty()) { "no vectors in $path" }
    return files.flatMap { file ->
        val table = file.jsonObject
        only(table, "file", "format", "spec", "invariants", "description", "case")
        require(table.getValue("format").jsonPrimitive.int == 1) { "vector format" }
        table.getValue("case").jsonArray.map(::case)
    }
}

private fun only(table: JsonObject, vararg allowed: String) {
    for (key in table.keys) {
        require(key in allowed) { "unknown key \"$key\"" }
    }
}

private fun JsonObject.text(name: String): String = getValue(name).jsonPrimitive.content

private fun case(element: JsonElement): Case {
    val table = element.jsonObject
    only(table, "name", "description", "nodes", "inbound_capacity", "step")
    val case = Case(
        name = table.text("name"),
        nodes = table.getValue("nodes").jsonArray.map { it.jsonPrimitive.content },
        inboundCapacity = table["inbound_capacity"]?.jsonPrimitive?.int,
        steps = (table["step"] as? JsonArray).orEmpty().map(::step),
    )
    require(case.steps.isNotEmpty()) { "${case.name} has no steps" }
    return case
}

private fun step(element: JsonElement): Step {
    val step = element.jsonObject
    when (val op = step.text("op")) {
        "subscribe" -> only(step, "op", "node", "aspect")
        "send" ->
            only(step, "op", "from", "to", "aspect", "class", "payload", "hold_ms", "times", "expect")
        "settle" -> only(step, "op")
        "expect_inbound" -> only(step, "op", "node", "aspect", "payloads", "dropped")
        "expect_link_quality" -> only(step, "op", "node", "peer", "present")
        "define_group" -> only(step, "op", "node", "group", "aspect", "members", "expect")
        "forget_group" -> only(step, "op", "node", "group")
        "send_group" -> only(step, "op", "from", "group", "class", "payload", "tried", "expect")
        "set_announce_data" -> only(step, "op", "node", "aspect", "data", "expect")
        "announces" -> only(step, "op", "node", "aspect", "expect")
        "expect_announces" -> only(step, "op", "node", "aspect", "heard", "dropped")
        else -> error("unknown op $op")
    }
    return when (step.text("op")) {
        "subscribe" -> Step.Subscribe(step.text("node"), step.text("aspect"))
        "send" -> Step.Send(
            from = step.text("from"),
            to = step.text("to"),
            aspect = step.text("aspect"),
            priority = priority(step.text("class")),
            payload = payload(step.getValue("payload")),
            holdMs = step["hold_ms"]?.jsonPrimitive?.long?.also { require(it >= 0) } ?: 0,
            times = step["times"]?.jsonPrimitive?.int?.also { require(it >= 1) } ?: 1,
            expect = when (val expect = step.getValue("expect")) {
                is JsonPrimitive -> null.also { require(expect.content == "ok") }
                else -> expect.jsonObject.text("error")
            },
        )
        "settle" -> Step.Settle
        "expect_inbound" -> Step.ExpectInbound(
            node = step.text("node"),
            aspect = step.text("aspect"),
            payloads = step.getValue("payloads").jsonArray.map(::payload),
            dropped = step.getValue("dropped").jsonPrimitive.long,
        )
        "define_group" -> Step.DefineGroup(
            node = step.text("node"),
            group = step.text("group"),
            aspect = step.text("aspect"),
            members = step.names("members"),
            expect = step.expect(),
        )
        "forget_group" -> Step.ForgetGroup(step.text("node"), step.text("group"))
        "send_group" -> Step.SendGroup(
            from = step.text("from"),
            group = step.text("group"),
            priority = priority(step.text("class")),
            payload = payload(step.getValue("payload")),
            tried = step.names("tried"),
            expect = step.expect(),
        )
        "set_announce_data" -> Step.SetAnnounceData(
            node = step.text("node"),
            aspect = step.text("aspect"),
            data = data(step.getValue("data")),
            expect = step.expect(),
        )
        "announces" -> Step.Announces(step.text("node"), step.text("aspect"), step.expect())
        "expect_announces" -> Step.ExpectAnnounces(
            node = step.text("node"),
            aspect = step.text("aspect"),
            heard = step.getValue("heard").jsonArray.map {
                val heard = it.jsonObject
                only(heard, "from", "data")
                heard.text("from") to data(heard.getValue("data"))
            },
            dropped = step.getValue("dropped").jsonPrimitive.long,
        )
        else -> Step.ExpectLinkQuality(
            node = step.text("node"),
            peer = step.text("peer"),
            present = step.getValue("present").jsonPrimitive.boolean,
        )
    }
}

private fun JsonObject.names(name: String): List<String> =
    getValue(name).jsonArray.map { it.jsonPrimitive.content }

/** `null` for "ok", else the error kind. */
private fun JsonObject.expect(): String? = when (val expect = getValue("expect")) {
    is JsonPrimitive -> null.also { require(expect.content == "ok") }
    else -> expect.jsonObject.text("error")
}

private fun payload(element: JsonElement): Payload {
    val table = element.jsonObject
    only(table, "len", "byte")
    val len = table.getValue("len").jsonPrimitive
    return Payload(
        len = when {
            !len.isString -> Len.Exact(len.int)
            len.content == "max" -> Len.Max
            len.content == "max+1" -> Len.MaxPlusOne
            else -> error("bad len $len")
        },
        byte = table.getValue("byte").jsonPrimitive.int.also { require(it in 0..255) },
    )
}

/** Announce data: `len` bytes of `byte`, or the bytes `hex` spells. */
private fun data(element: JsonElement): List<Byte> {
    val table = element.jsonObject
    table["hex"]?.let { hex ->
        only(table, "hex")
        val digits = hex.jsonPrimitive.also { require(it.isString) }.content
        require(Regex("([0-9a-fA-F]{2})*").matches(digits)) { "bad hex $digits" }
        return digits.chunked(2).map { it.toInt(16).toByte() }
    }
    only(table, "len", "byte")
    fun number(name: String) = table.getValue(name).jsonPrimitive.also { require(!it.isString) }.int
    val len = number("len").also { require(it >= 0) }
    val byte = number("byte").also { require(it in 0..255) }
    return List(len) { byte.toByte() }
}

private fun priority(name: String): KouneliPriority = when (name) {
    "control" -> KouneliPriority.CONTROL
    "consensus" -> KouneliPriority.CONSENSUS
    "payment" -> KouneliPriority.PAYMENT
    "sync" -> KouneliPriority.SYNC
    "bulk" -> KouneliPriority.BULK
    else -> error("unknown class $name")
}
