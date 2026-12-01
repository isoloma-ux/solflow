package com.handy.voice

import android.content.Context
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.net.URL
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import javax.net.ssl.HttpsURLConnection
import kotlin.coroutines.coroutineContext

internal object GigaAmV4Models {
    const val ID = "gigaam-v4-streaming"
    const val ENCODER = "v4_rnnt_640ms_stream_step.int8.onnx"
    const val DECODER = "v4_rnnt_640ms_e2e_decoder.onnx"
    const val JOINER = "v4_rnnt_640ms_e2e_joint.onnx"
    const val TOKENS = "tokens.e2e.txt"
    private const val FRONTEND = "v4_rnnt_640ms_stream_frontend.onnx"
    private val filenames = setOf(ENCODER, DECODER, JOINER, TOKENS, FRONTEND)
    private val lock = Mutex()
    private var verified: List<FileStamp>? = null

    private data class FileStamp(val file: File, val bytes: Long, val modifiedAt: Long)
    private data class ModelFile(val name: String, val url: URL, val bytes: Long, val sha: String)

    private data class Manifest(val revision: String, val files: List<ModelFile>) {
        fun directory(context: Context) = File(context.noBackupFilesDir, "gigaam-v4/$revision")
        fun stamps(dir: File): List<FileStamp> = files.map { spec ->
            val file = File(dir, spec.name)
            FileStamp(file, file.length(), file.lastModified())
        }
        fun hasFiles(dir: File): Boolean = files.all { spec ->
            val file = File(dir, spec.name)
            file.isFile && file.length() == spec.bytes
        }
    }

    private fun manifest(context: Context): Manifest {
        val data = context.assets.open("gigaam-v4-streaming.json").bufferedReader().use {
            JSONObject(it.readText())
        }
        val revision = data.getString("revision")
        require(revision.matches(Regex("[0-9a-f]{40}")))
        val entries = data.getJSONArray("files")
        val files = List(entries.length()) { index ->
            val entry = entries.getJSONObject(index)
            ModelFile(
                entry.getString("name"), URL(entry.getString("url")),
                entry.getLong("bytes"), entry.getString("sha256"),
            ).also {
                require(it.url.protocol == "https" && it.url.path.contains("/resolve/$revision/"))
                require(it.bytes > 0 && it.sha.matches(Regex("[0-9a-f]{64}")))
            }
        }
        require(files.size == filenames.size && files.map { it.name }.toSet() == filenames)
        return Manifest(revision, files)
    }

    fun hasBundle(context: Context): Boolean = BuildConfig.GIGAAM_V4_STREAMING && runCatching {
        val manifest = manifest(context)
        manifest.hasFiles(manifest.directory(context))
    }.getOrDefault(false)

    fun sizeBytes(context: Context): Long = manifest(context).files.sumOf { it.bytes }

    suspend fun verifiedDirectory(context: Context): File = withContext(Dispatchers.IO) {
        check(BuildConfig.GIGAAM_V4_STREAMING)
        val manifest = manifest(context)
        lock.withLock {
            val dir = manifest.directory(context)
            check(verify(manifest, dir)) { "Missing or invalid GigaAM v4 model bundle" }
            dir
        }
    }

    /** Publish the directory together, after every file matches the pinned manifest. */
    suspend fun download(context: Context, progress: suspend (Int) -> Unit) = withContext(Dispatchers.IO) {
        check(BuildConfig.GIGAAM_V4_STREAMING)
        val manifest = manifest(context)
        lock.withLock {
            val dest = manifest.directory(context)
            if (verify(manifest, dest)) return@withLock
            val parent = checkNotNull(dest.parentFile)
            check(parent.isDirectory || parent.mkdirs())
            val staging = Files.createTempDirectory(parent.toPath(), "download-").toFile()
            try {
                var previous = 0L
                var lastPercent = -1
                val total = manifest.files.sumOf { it.bytes }
                for (file in manifest.files) {
                    downloadFile(file, File(staging, file.name)) { done ->
                        val percent = ((previous + done) * 100 / total).toInt()
                        if (percent != lastPercent) {
                            lastPercent = percent
                            progress(percent)
                        }
                    }
                    previous += file.bytes
                }
                coroutineContext.ensureActive()
                if (dest.exists()) check(dest.deleteRecursively())
                Files.move(staging.toPath(), dest.toPath(), StandardCopyOption.ATOMIC_MOVE)
                verified = manifest.stamps(dest)
            } finally {
                staging.deleteRecursively()
            }
        }
    }

    private suspend fun verify(manifest: Manifest, dir: File): Boolean {
        if (!manifest.hasFiles(dir)) return false
        val stamp = manifest.stamps(dir)
        if (stamp == verified) return true
        val correct = manifest.files.all { spec ->
            File(dir, spec.name).inputStream().use { transfer(it, spec, null) {} }
        }
        if (correct && stamp == manifest.stamps(dir)) {
            verified = stamp
            return true
        }
        return false
    }

    private suspend fun downloadFile(spec: ModelFile, target: File, progress: suspend (Long) -> Unit) {
        val conn = (spec.url.openConnection() as HttpsURLConnection).apply {
            connectTimeout = 8_000
            readTimeout = 30_000
        }
        try {
            check(conn.responseCode in 200..299) { "Model download failed" }
            conn.inputStream.use { input ->
                target.outputStream().use { output ->
                    check(transfer(input, spec, output, progress)) { "Model checksum mismatch" }
                }
            }
        } finally {
            conn.disconnect()
        }
    }

    private suspend fun transfer(
        input: InputStream, spec: ModelFile, output: OutputStream?, progress: suspend (Long) -> Unit,
    ): Boolean {
        val digest = MessageDigest.getInstance("SHA-256")
        val buf = ByteArray(64 * 1024)
        var done = 0L
        while (true) {
            coroutineContext.ensureActive()
            val count = input.read(buf)
            if (count < 0) break
            done += count
            if (done > spec.bytes) return false
            output?.write(buf, 0, count)
            digest.update(buf, 0, count)
            progress(done)
        }
        return done == spec.bytes && digest.digest().joinToString("") { "%02x".format(it) } == spec.sha
    }
}
