package com.handy.voice

import android.content.Context
import com.handy.voice.SpeakerAttribution.Turn
import java.io.File
import java.security.DigestInputStream
import java.security.MessageDigest

/** Local NVIDIA Nemotron-3 meeting diarization, streamed from the canonical 16 kHz meeting WAV. */
internal object Nemotron {
    private const val FILE_NAME = "Nemotron-3-Diarization.q8_0.gguf"
    private const val SHA256 = "08456d9e22cd9a323c0364d98375f3746d6e68507ebb705cd46438c534c7a3a1"
    private const val BYTES = 107012128L
    private const val SAMPLE_RATE = 16000
    private val library by lazy { System.loadLibrary("solflow_nemotron") }

    private external fun open(path: String): Long
    private external fun push(handle: Long, audio: FloatArray)
    private external fun finish(handle: Long): FloatArray
    private external fun close(handle: Long)

    private fun model(context: Context): File {
        val dir = File(context.noBackupFilesDir, "nemotron").apply { mkdirs() }
        val file = File(dir, SHA256 + ".gguf")
        if (file.length() == BYTES) return file
        val tmp = File.createTempFile("model", ".part", dir)
        try {
            val sha = MessageDigest.getInstance("SHA-256")
            context.assets.open("nemotron/$FILE_NAME").use { asset ->
                DigestInputStream(asset, sha).use { input -> tmp.outputStream().use { input.copyTo(it) } }
            }
            check(tmp.length() == BYTES && sha.digest().joinToString("") { "%02x".format(it) } == SHA256)
            check(tmp.renameTo(file)) { "Could not save the Nemotron model" }
        } finally {
            tmp.delete()
        }
        return file
    }

    // Keep RAM use bounded even if several meetings are queued on a phone.
    @Synchronized
    fun turns(context: Context, wav: WavReader, onProgress: (Int) -> Unit, cancelled: () -> Boolean): List<Turn> {
        check(!cancelled()) { "отменено" }
        library
        val handle = open(model(context).absolutePath)
        try {
            var offset = 0L
            while (offset < wav.totalSamples) {
                check(!cancelled()) { "отменено" }
                val samples = wav.read(offset, 5 * SAMPLE_RATE)
                push(handle, samples)
                offset += samples.size
                onProgress((offset * 99 / wav.totalSamples).toInt())
            }
            check(!cancelled()) { "отменено" }
            val values = finish(handle)
            val duration = wav.totalSamples.toFloat() / SAMPLE_RATE
            return buildList {
                for (i in values.indices step 3) {
                    val start = values[i].coerceAtLeast(0f)
                    val end = values[i + 1].coerceAtMost(duration)
                    val speaker = values[i + 2].toInt()
                    if (end > start && speaker in 0..7) add(Turn(start, end, speaker))
                }
            }
        } finally {
            close(handle)
        }
    }
}
