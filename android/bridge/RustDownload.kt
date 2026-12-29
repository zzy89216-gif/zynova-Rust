/* SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7 */
/*
 * Rust 下载引擎的 Kotlin 入口（M3：下载引擎 Rust 化）。
 *
 * 上游下载路径（DownloadEngine 单文件 / BatchDownloader 批量）经本对象
 * 把文件下载交给 Rust 引擎（镜像换源、重试、分段、SHA-1 校验、任务持久化），
 * 进度以轮询快照桥接为协程回调。Rust 不可用或任务失败时抛异常，
 * 调用方回退上游 Kotlin 引擎，保证可回滚。
 */
package com.movtery.zalithlauncher.bridge

import androidx.annotation.Keep
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.IOException
import kotlin.coroutines.coroutineContext

@Keep
object RustDownload {

    /** 一个下载任务的进度快照。 */
    data class TaskProgress(
        val id: String,
        val name: String,
        val state: String,
        val downloaded: Long,
        val total: Long?,
        val speedBps: Double,
        val error: String?,
    )

    /**
     * 下载单个文件并等待完成。
     *
     * @param onBytesDelta 已下载字节的增量回调（正值），与上游 sizeCallback 口径一致
     * @throws IOException Rust 引擎不可用或任务失败（调用方应回退上游引擎）
     */
    suspend fun downloadFile(
        urls: List<String>,
        targetFile: File,
        sha1: String? = null,
        expectedSize: Long = -1L,
        tag: String? = null,
        onBytesDelta: (Long) -> Unit = {},
    ) {
        val request = JSONObject().apply {
            put("name", targetFile.name)
            put("urls", JSONArray(urls))
            put("dest", targetFile.absolutePath)
            if (!sha1.isNullOrEmpty()) put("sha1", sha1)
            if (expectedSize > 0) put("size", expectedSize)
            if (!tag.isNullOrEmpty()) put("tag", tag)
        }
        val reply = RustCore.bridgeCall("download.enqueue", request.toString())
            ?: throw IOException("Rust 下载引擎不可用")
        val json = JSONObject(reply)
        json.optString("error").takeIf { it.isNotEmpty() }?.let {
            throw IOException("Rust 下载入队失败: $it")
        }
        val id = json.optString("id").takeIf { it.isNotEmpty() }
            ?: throw IOException("Rust 下载入队无任务 id")
        var reported = 0L
        try {
            while (coroutineContext.isActive) {
                val status = status(id) ?: throw IOException("Rust 下载状态查询失败")
                if (status.downloaded > reported) {
                    onBytesDelta(status.downloaded - reported)
                    reported = status.downloaded
                }
                when (status.state) {
                    "completed" -> {
                        // 终态补齐剩余字节（完成事件不带进度）
                        val finalSize = targetFile.length()
                        if (finalSize > reported) onBytesDelta(finalSize - reported)
                        return
                    }
                    "failed" -> throw IOException(
                        "Rust 下载失败: ${status.error ?: "未知原因"}"
                    )
                    "canceled" -> throw IOException("Rust 下载已取消")
                    "unknown" -> throw IOException("Rust 下载任务丢失")
                }
                delay(POLL_INTERVAL_MS)
            }
            throw CancellationException("下载已取消")
        } catch (e: CancellationException) {
            cancel(id)
            throw e
        }
    }

    /** 查询单个任务状态；桥接不可用时返回 null。 */
    fun status(id: String): TaskProgress? {
        val reply = RustCore.bridgeCall("download.status", id) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.has("error") && json.optString("error").isNotEmpty()) return null
        return TaskProgress(
            id = id,
            name = "",
            state = json.optString("state", "unknown"),
            downloaded = json.optLong("downloaded", 0L),
            total = if (json.isNull("total")) null else json.optLong("total"),
            speedBps = json.optDouble("speed", 0.0),
            error = json.optString("error").takeIf { it.isNotEmpty() },
        )
    }

    /** 活跃任务快照列表（下载页 UI 用）。 */
    fun snapshot(limit: Int = 150): List<TaskProgress> {
        val reply = RustCore.bridgeCall("download.snapshot", limit.toString())
            ?: return emptyList()
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return emptyList()
        val tasks = json.optJSONArray("tasks") ?: return emptyList()
        return List(tasks.length()) { i ->
            val t = tasks.getJSONObject(i)
            TaskProgress(
                id = t.optString("id"),
                name = t.optString("name"),
                state = t.optString("state", "unknown"),
                downloaded = t.optLong("downloaded", 0L),
                total = if (t.isNull("total")) null else t.optLong("total"),
                speedBps = t.optDouble("speed", 0.0),
                error = null,
            )
        }
    }

    /** 任务快照 Flow（每 300ms 刷新一次，供 Compose 下载页订阅）。 */
    fun snapshotFlow(limit: Int = 150): Flow<List<TaskProgress>> = flow {
        while (coroutineContext.isActive) {
            emit(withContext(Dispatchers.IO) { snapshot(limit) })
            delay(300L)
        }
    }

    fun cancel(id: String): Boolean = control("download.cancel", id)

    fun pause(id: String): Boolean = control("download.pause", id)

    fun resume(id: String): Boolean = control("download.resume", id)

    private fun control(method: String, id: String): Boolean {
        val reply = RustCore.bridgeCall(method, id) ?: return false
        return runCatching { JSONObject(reply).optBoolean("ok", false) }
            .getOrDefault(false)
    }

    private const val POLL_INTERVAL_MS = 120L
}
