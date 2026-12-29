/* SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7 */
/*
 * Rust 资源搜索/安装的 Kotlin 入口（M5：资源搜索 Rust 化）。
 *
 * Modrinth 完整搜索/版本/安装，CurseForge 搜索/安装（需 API Key），
 * 响应带 Rust 侧缓存，安装文件入 Rust 下载引擎。
 * 全部为阻塞调用，IO 线程使用；失败返回 null，调用方回退上游搜索实现。
 */
package com.movtery.zalithlauncher.bridge

import androidx.annotation.Keep
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

@Keep
object RustResource {

    /** Modrinth 搜索 JSON：{"hits":[...],"total":n}；失败返回 null。 */
    fun searchModrinthJson(
        query: String,
        projectType: String? = null,
        limit: Int = 20,
        offset: Int = 0,
        index: String? = null,
    ): String? {
        val request = JSONObject()
            .put("query", query)
            .put("limit", limit)
            .put("offset", offset)
        if (!projectType.isNullOrEmpty()) request.put("projectType", projectType)
        if (!index.isNullOrEmpty()) request.put("index", index)
        return callJson("resource.searchModrinth", request)
    }

    /** Modrinth 项目版本列表 JSON：{"versions":[...]}；失败返回 null。 */
    fun modrinthVersionsJson(
        projectId: String,
        loaders: List<String> = emptyList(),
        gameVersions: List<String> = emptyList(),
    ): String? = callJson(
        "resource.modrinthVersions",
        JSONObject()
            .put("projectId", projectId)
            .put("loaders", JSONArray(loaders))
            .put("gameVersions", JSONArray(gameVersions))
    )

    /**
     * 安装 Modrinth 资源到 destDir（入 Rust 下载引擎），
     * 返回 {"taskId":...,"fileName":...} JSON；失败返回 null。
     */
    fun installModrinthJson(
        projectId: String,
        destDir: File,
        versionId: String? = null,
        loaders: List<String> = emptyList(),
        gameVersions: List<String> = emptyList(),
    ): String? {
        val request = JSONObject()
            .put("projectId", projectId)
            .put("destDir", destDir.absolutePath)
            .put("loaders", JSONArray(loaders))
            .put("gameVersions", JSONArray(gameVersions))
        if (!versionId.isNullOrEmpty()) request.put("versionId", versionId)
        return callJson("resource.installModrinth", request)
    }

    /** CurseForge 搜索 JSON；未配置 API Key 或失败返回 null。 */
    fun searchCurseForgeJson(query: String, classId: Int? = null): String? {
        val request = JSONObject().put("query", query)
        if (classId != null) request.put("classId", classId)
        return callJson("resource.searchCurseForge", request)
    }

    /**
     * 安装 CurseForge 资源（某游戏版本最新文件）到 destDir，
     * 返回 {"taskId":...,"fileName":...} JSON；失败返回 null。
     */
    fun installCurseForgeJson(modId: Long, gameVersion: String, destDir: File): String? =
        callJson(
            "resource.installCurseForge",
            JSONObject()
                .put("modId", modId)
                .put("gameVersion", gameVersion)
                .put("destDir", destDir.absolutePath)
        )

    private fun callJson(method: String, request: JSONObject): String? {
        val reply = RustCore.bridgeCall(method, request.toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) {
            android.util.Log.w("RustResource", "$method 失败: ${json.optString("error")}")
            return null
        }
        return reply
    }
}
