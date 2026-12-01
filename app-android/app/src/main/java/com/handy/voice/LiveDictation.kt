package com.handy.voice

import android.content.Context
import android.os.SystemClock
import android.util.Log
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.withContext
import java.io.File

/** One native streaming state for a microphone take. The recorder never waits on inference. */
internal class LiveDictation private constructor(
    context: Context,
    scope: CoroutineScope,
    onPreview: ((String) -> Unit)?,
) {
    // Keep a short backlog during model loading. If the device cannot keep up,
    // retry with the intact PCM from AudioRecorder.
    private val samples = Channel<FloatArray>(capacity = 128)
    private val result = scope.async(Dispatchers.IO) {
        try {
            val bundle = GigaAmV4Models.verifiedDirectory(context)
            GigaAmV4Native(bundle).use { engine ->
                var previous = ""
                var previewAt = 0L
                for (pcm in samples) {
                    engine.accept(pcm)
                    if (onPreview != null && SystemClock.elapsedRealtime() >= previewAt) {
                        previewAt = SystemClock.elapsedRealtime() + 150L
                        val text = engine.text()
                        if (text.isNotBlank() && text != previous) {
                            previous = text
                            withContext(Dispatchers.Main.immediate) { onPreview(text) }
                        }
                    }
                }
                engine.finish()
                engine.text()
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            Log.w(TAG, "Streaming dictation unavailable (${e.javaClass.simpleName})")
            null
        } catch (e: LinkageError) {
            Log.w(TAG, "GigaAM v4 native runtime unavailable (${e.javaClass.simpleName})")
            null
        } finally {
            samples.cancel()
        }
    }

    fun accept(pcm: FloatArray) {
        val offered = samples.trySend(pcm)
        if (offered.isFailure && !offered.isClosed) {
            samples.close(IllegalStateException("Streaming dictation queue is full"))
        }
    }

    suspend fun finish(): String? {
        samples.close()
        return result.await()
    }

    fun cancel() {
        result.cancel()
        samples.cancel()
    }

    companion object {
        private const val TAG = "LiveDictation"

        fun enabled(context: Context): Boolean =
            AppPrefs.gigaAmV4Dictation(context) && GigaAmV4Models.hasBundle(context)

        fun start(context: Context, scope: CoroutineScope, onPreview: ((String) -> Unit)? = null): LiveDictation? =
            if (enabled(context)) LiveDictation(context.applicationContext, scope, onPreview) else null

        data class Recognition(val text: String, val modelReady: Boolean, val fellBack: Boolean)

        suspend fun recognize(context: Context, pcm: FloatArray, live: LiveDictation?): Recognition {
            val streamText = live?.finish()
            val dropFillers = AppPrefs.removeFillers(context)
            if (streamText != null) {
                return Recognition(TextCleanup.clean(streamText, dropFillers), modelReady = true, fellBack = false)
            }
            // A slow device can fill the live queue. Replay the intact recording
            // through v4 in bounded blocks, also used for history retries.
            if (live != null || enabled(context)) {
                val replay = try {
                    withContext(Dispatchers.Default) {
                        GigaAmV4Native(GigaAmV4Models.verifiedDirectory(context)).use { engine ->
                            var offset = 0
                            while (offset < pcm.size) {
                                currentCoroutineContext().ensureActive()
                                val end = minOf(offset + AudioRecorder.SAMPLE_RATE, pcm.size)
                                engine.accept(pcm.copyOfRange(offset, end))
                                offset = end
                            }
                            engine.finish()
                            engine.text()
                        }
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    Log.w(TAG, "Could not replay GigaAM v4 audio", e)
                    null
                } catch (e: LinkageError) {
                    Log.w(TAG, "Could not load GigaAM v4", e)
                    null
                }
                if (replay != null) {
                    return Recognition(TextCleanup.clean(replay, dropFillers), modelReady = true, fellBack = false)
                }
            }
            val ready = Engine.ensureLoaded(context)
            val text = if (ready) withContext(Dispatchers.Default) {
                Engine.transcribe(pcm, AudioRecorder.SAMPLE_RATE, dropFillers)
            } else ""
            Engine.scheduleUnload(context)
            return Recognition(text, modelReady = ready, fellBack = live != null)
        }
    }
}

internal class GigaAmV4Native(directory: File) : AutoCloseable {
    private var handle = nativeOpen(
        File(directory, GigaAmV4Models.ENCODER).absolutePath,
        File(directory, GigaAmV4Models.DECODER).absolutePath,
        File(directory, GigaAmV4Models.JOINER).absolutePath,
        File(directory, GigaAmV4Models.TOKENS).absolutePath,
    ).also { check(it != 0L) { "Could not open GigaAM v4" } }

    fun accept(pcm: FloatArray) = nativeAccept(handle, pcm, AudioRecorder.SAMPLE_RATE)
    fun finish() = nativeFinish(handle)
    fun text(): String = checkNotNull(nativeText(handle)).toString(Charsets.UTF_8)

    fun timed(): org.json.JSONObject =
        org.json.JSONObject(checkNotNull(nativeTimed(handle)).toString(Charsets.UTF_8))

    override fun close() {
        if (handle != 0L) {
            nativeClose(handle)
            handle = 0L
        }
    }

    private external fun nativeOpen(encoder: String, decoder: String, joiner: String, tokens: String): Long
    private external fun nativeAccept(session: Long, pcm: FloatArray, sampleRate: Int)
    private external fun nativeFinish(session: Long)
    private external fun nativeText(session: Long): ByteArray?
    private external fun nativeTimed(session: Long): ByteArray?
    private external fun nativeClose(session: Long)

    companion object {
        init { System.loadLibrary("handyvoice_gigaam_v4") }
    }
}
