package com.handy.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class GigaAmV4MeetingsTest {
    @Test
    fun minuteCheckpointPreservesWordsPunctuationAndGaps() {
        val tokens = listOf(
            " При" to 58f, "вет" to 58.3f, "!" to 58.4f, " Я" to 58.8f,
            " с" to 59f, "оло" to 59.8f, "." to 60f, " " to 60.3f,
            "Hello" to 61.2f, "!" to 61.35f,
        )
        val (partial, consumed) = GigaAmV4Meetings.phrases(tokens.take(7), 61.37f, false)
        val (tail, _) = GigaAmV4Meetings.phrases(tokens.drop(consumed), 61.37f, true)
        val rows = partial + tail
        assertEquals(GigaAmV4Meetings.phrases(tokens, 61.37f, true).first, rows)
        assertEquals(listOf("Привет!", "Я соло.", "Hello!"), rows.map { it.text })
        assertTrue(rows.zipWithNext().all { (a, b) -> a.end <= b.start })
        assertTrue(rows.all { it.end > it.start && it.end <= 61.37f })
        assertTrue(rows[1].end < 60.1f)
    }
}
