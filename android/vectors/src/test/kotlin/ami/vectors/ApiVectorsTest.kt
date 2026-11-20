// Invariant API-2 through the bindings: every case in spec/vectors/api runs
// against real nodes reached only through the Kotlin UniFFI writes for
// `ami-ffi`, as an Android app would reach them (ADR 0006, ADR 0008).

package ami.vectors

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DynamicTest
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.TestFactory

class ApiVectorsTest {
    private val all: List<Case> = cases(System.getProperty("ami.vectors"))

    @Test
    fun `api_2 every vector file is read`() {
        assertTrue(all.size >= 10, "found ${all.size} cases")
    }

    @TestFactory
    fun `api_2 real nodes through the bindings pass every vector`(): List<DynamicTest> =
        all.map { case -> DynamicTest.dynamicTest(case.name) { Nodes(case.nodes, case.inboundCapacity).use { run(case, it) } } }
}

/** Lengths each send used, by destination node, aspect and byte, so `max` means what was sent. */
private typealias Sent = MutableMap<Triple<String, String, Int>, Int>

private fun run(case: Case, nodes: Nodes) {
    val sent: Sent = mutableMapOf()
    for ((index, step) in case.steps.withIndex()) {
        val at = "${case.name} step $index"
        when (step) {
            is Step.Subscribe -> nodes.subscribe(step.node, step.aspect)
            is Step.Send -> send(step, nodes, sent, at)
            Step.Settle -> nodes.settle()
            is Step.ExpectInbound -> {
                val expected = step.payloads.map { expected(it, step.node, step.aspect, sent, at) }
                assertEquals(expected to step.dropped, nodes.drain(step.node, step.aspect), at)
            }
            is Step.ExpectLinkQuality ->
                assertEquals(step.present, nodes.linkQuality(step.node, step.peer), at)
        }
    }
}

private fun send(step: Step.Send, nodes: Nodes, sent: Sent, at: String) {
    val destination = nodes.destination(step.to, step.aspect)
    val bytes = step.payload.bytes(nodes.maxPayload(step.from, destination))
    sent[Triple(step.to, step.aspect, step.payload.byte)] = bytes.size
    assertEquals(step.expect, nodes.send(step.from, destination, step.priority, bytes), at)
}

/** The bytes an expectation names: an exact length, or what the matching send used. */
private fun expected(payload: Payload, to: String, aspect: String, sent: Sent, at: String): List<Byte> {
    val len = when (val len = payload.len) {
        is Len.Exact -> len.len
        else -> sent[Triple(to, aspect, payload.byte)] ?: error("$at: expects a payload never sent")
    }
    return List(len) { payload.byte.toByte() }
}
