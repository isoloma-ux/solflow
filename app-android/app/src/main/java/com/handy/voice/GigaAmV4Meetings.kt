package com.handy.voice

import android.content.Context
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

internal object GigaAmV4Meetings {
    private const val FRAME = 0.04f

    suspend fun transcribe(
        context: Context,
        wav: WavReader,
        onRows: (List<MeetingSegment>) -> Unit,
        onProgress: (Int) -> Unit,
    ) {
        val rate = AudioRecorder.SAMPLE_RATE
        val interval = 60L * rate
        val duration = wav.totalSamples.toFloat() / rate
        val bundle = GigaAmV4Models.verifiedDirectory(context)
        GigaAmV4Native(bundle).use { session ->
            var offset = 0L
            var consumed = 0
            var nextCheckpoint = interval
            while (offset < wav.totalSamples) {
                currentCoroutineContext().ensureActive()
                val pcm = wav.read(offset, rate)
                check(pcm.isNotEmpty()) { "Unexpected end of audio" }
                session.accept(pcm)
                offset += pcm.size
                val finished = offset == wav.totalSamples
                if (finished || offset >= nextCheckpoint) {
                    if (finished) session.finish()
                    val result = session.timed()
                    val tokens = result.getJSONArray("tokens")
                    val times = result.getJSONArray("timestamps")
                    check(tokens.length() == times.length() && consumed <= tokens.length()) {
                        "Incomplete GigaAM v4 timestamps"
                    }
                    val tail = List(tokens.length() - consumed) { i ->
                        tokens.getString(consumed + i) to times.getDouble(consumed + i).toFloat()
                    }
                    val (rows, count) = phrases(tail, duration, finished)
                    currentCoroutineContext().ensureActive()
                    if (rows.isNotEmpty()) onRows(rows)
                    consumed += count
                    nextCheckpoint += interval
                }
                onProgress((offset * 100 / wav.totalSamples).toInt())
            }
        }
    }

    // Sherpa reports token emission times rather than word durations. Close
    // each phrase one model frame after its final token, leaving pauses intact.
    internal fun phrases(
        tokens: List<Pair<String, Float>>,
        duration: Float,
        finished: Boolean,
    ): Pair<List<MeetingSegment>, Int> {
        val rows = mutableListOf<MeetingSegment>()
        val text = StringBuilder()
        var start = 0f
        var last = 0f
        var consumed = 0
        for ((i, token) in tokens.withIndex()) {
            val (piece, stamp) = token
            check(stamp.isFinite() && stamp >= 0f) { "Invalid GigaAM v4 timestamp" }
            val time = stamp.coerceAtMost((duration - FRAME).coerceAtLeast(0f))
            check(time >= last) { "Out-of-order GigaAM v4 timestamps" }
            if (piece.isBlank()) {
                text.append(piece)
                continue
            }
            val atWord = piece.first().isWhitespace() || text.lastOrNull()?.isWhitespace() == true
            if (atWord && time > last && text.isNotBlank()) {
                val end = text.trimEnd().trimEnd('»', '"', '”', ')', ']').lastOrNull()
                val sentenceEnd = end != null && end in ".!?…"
                if (sentenceEnd || time - last >= 0.65f || time - start >= 12f) {
                    rows += MeetingSegment(start, minOf(last + FRAME, time), text.trim().toString())
                    consumed = i
                    text.clear()
                }
            }
            if (text.isBlank()) start = time
            text.append(piece)
            last = time
        }
        if (finished && text.isNotBlank()) {
            rows += MeetingSegment(start, minOf(last + FRAME, duration), text.trim().toString())
        }
        return rows to if (finished) tokens.size else consumed
    }
}
