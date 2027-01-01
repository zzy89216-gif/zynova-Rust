/* SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7 */
/*
 * Rust 版本/实例服务的 Kotlin 入口（M4：版本清单/安装/实例 Rust 化）。
 *
 * - 版本清单：Rust 拉取 + 磁盘缓存（BMCLAPI 镜像按 Rust 配置），
 *   上游 MinecraftVersions 优先用这里的原始 JSON，失败回退上游下载；
 * - 原版安装：清单 → 版本 JSON → 客户端/库/资产任务全部入 Rust 下载引擎，
 *   落盘布局与上游一致（versions/libraries/assets），进度经 RustDownload 查询；
 * - 实例 CRUD/配置：Rust InstanceManager（数据库 + 实例目录 + config.json）。
 */
package com.movtery.zalithlauncher.bridge

import androidx.annotation.Keep
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.io.IOException

@Keep
object RustGame {

    /**
     * 版本清单原始 JSON；Rust 不可用或失败时返回 null（调用方回退上游）。
     * 阻塞调用（可能联网），请在 IO 线程使用。
     */
    fun manifestJson(force: Boolean = false): String? {
        val reply = RustCore.bridgeCall("game.manifest", force.toString()) ?: return null
        // 清单本体含 versions 数组；error JSON 不含
        return reply.takeIf { it.contains("\"versions\"") }
    }

    /**
     * 安装原版版本（任务入 Rust 下载引擎后立即返回任务 id 列表）。
     * @throws IOException Rust 服务不可用或安装计划生成失败
     */
    suspend fun installVersion(version: String, gameDir: File): List<String> =
        withContext(Dispatchers.IO) {
            val request = JSONObject().apply {
                put("version", version)
                put("gameDir", gameDir.absolutePath)
            }
            val reply = RustCore.bridgeCall("game.install", request.toString())
                ?: throw IOException("Rust 游戏服务不可用")
            val json = JSONObject(reply)
            json.optString("error").takeIf { it.isNotEmpty() }?.let {
                throw IOException("Rust 安装失败: $it")
            }
            val ids = json.optJSONArray("taskIds") ?: return@withContext emptyList()
            List(ids.length()) { ids.getString(it) }
        }

    /**
     * 启动引擎接缝：从版本库坐标列表探测 LWJGL 版本（Rust 自有实现）。
     * 返回版本整数（3.3.3→333）；Rust 不可用/失败返回 null，调用方回退
     * vendored Kotlin 实现。纯计算，可在任意线程调用。
     */
    fun lwjglVersion(libraryNames: List<String>): Int? {
        val request = JSONObject().apply {
            put("libraries", org.json.JSONArray(libraryNames))
        }
        val reply = RustCore.bridgeCall("game.lwjglVersion", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        return json.optInt("version", -1).takeIf { it >= 0 }
    }

    /**
     * 启动/下载接缝：库坐标 -> 本地路径（Rust 自有实现）。
     * Rust 不可用/坐标非法/OptiFine 特殊库返回 null，调用方回退
     * vendored Kotlin 实现。纯计算，可在任意线程调用。
     */
    fun libraryPath(original: String, baseFolder: String?): String? {
        val request = JSONObject().apply {
            put("original", original)
            if (baseFolder != null) put("baseFolder", baseFolder)
        }
        val reply = RustCore.bridgeCall("game.libraryPath", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        return json.optString("path").takeIf { it.isNotEmpty() }
    }

    /**
     * 版本解析接缝：语义版本比较（Rust 自有实现），返回 -1/0/1。
     * Rust 不可用/失败返回 null，调用方回退 vendored Kotlin 实现。
     * 纯计算，可在任意线程调用。
     */
    fun compareSemanticVersion(a: String, b: String): Int? {
        val request = JSONObject().apply {
            put("a", a)
            put("b", b)
        }
        val reply = RustCore.bridgeCall("game.compareSemanticVersion", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        return json.optInt("cmp", Int.MIN_VALUE).takeIf { it in -1..1 }
    }

    /**
     * 启动引擎接缝：LWJGL jar 排序权重（Rust 自有实现）。
     * Rust 不可用/失败返回 null，调用方回退 vendored Kotlin 实现。
     * 纯计算，可在任意线程调用。
     */
    fun lwjglJarOrder(name: String, versionDir: String): Int? {
        val request = JSONObject().apply {
            put("name", name)
            put("versionDir", versionDir)
        }
        val reply = RustCore.bridgeCall("game.lwjglJarOrder", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        return json.optInt("order", -1).takeIf { it in 0..3 }
    }

    /**
     * 启动引擎接缝：JRE 主版本解析（Rust 自有实现）。
     * Rust 不可用/失败返回 null，调用方回退 vendored Kotlin 实现。
     * 纯计算，可在任意线程调用。
     */
    fun javaMajorVersion(version: String): Int? {
        val request = JSONObject().apply { put("version", version) }
        val reply = RustCore.bridgeCall("game.javaMajorVersion", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        return json.optInt("major", -1).takeIf { it >= 0 }
    }

    fun splitLaunchArgs(arg: String): Array<String>? {
        val request = JSONObject().apply { put("arg", arg) }
        val reply = RustCore.bridgeCall("game.splitLaunchArgs", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        val arr = json.optJSONArray("args") ?: return null
        return Array(arr.length()) { arr.optString(it) }
    }

    fun modulePath(args: List<String>): List<String>? {
        val request = JSONObject().apply { put("args", org.json.JSONArray(args)) }
        val reply = RustCore.bridgeCall("game.modulePath", request.toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        val arr = json.optJSONArray("paths") ?: return null
        return List(arr.length()) { arr.optString(it) }
    }

    fun shouldDisableBase64Intrinsics(arch: String?, javaVersion: Int, versionString: String?): Boolean? {
        val request = JSONObject().apply {
            put("arch", arch ?: JSONObject.NULL)
            put("javaVersion", javaVersion)
            put("versionString", versionString ?: JSONObject.NULL)
        }
        val reply = RustCore.bridgeCall("game.base64Intrinsics", request.toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || !json.has("disable")) return null
        return json.optBoolean("disable")
    }

    fun parseMcOptions(text: String): Map<String, String>? {
        val request = JSONObject().apply { put("text", text) }
        val reply = RustCore.bridgeCall("game.parseMcOptions", request.toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        val obj = json.optJSONObject("options") ?: return null
        return obj.keys().asSequence().associateWith { obj.optString(it) }
    }

    /**
     * 启动引擎接缝：解析 module-info.class 的模块名（Rust 自有实现）。
     * 解析不出 / Rust 不可用返回 null，调用方回退 vendored Kotlin 实现。
     * 纯计算，可在任意线程调用。
     */
    fun moduleName(bytes: ByteArray): String? {
        val request = JSONObject().apply {
            put("bytes", org.json.JSONArray(bytes.map { it.toInt() and 0xFF }))
        }
        val reply = RustCore.bridgeCall("game.moduleName", request.toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || json.isNull("name")) return null
        return json.optString("name").takeIf { json.has("name") }
    }

    /**
     * 启动引擎接缝：启动参数 `${}` 占位符替换（Rust 自有实现）。
     * 键值对按 Map 迭代顺序传有序列表，保住原有替换顺序语义；
     * Rust 不可用/失败返回 null，调用方回退 vendored Kotlin 实现。
     */
    fun insertJSONValueList(args: Array<String>, keyValueMap: Map<String, String>): Array<String>? {
        val pairs = org.json.JSONArray()
        for ((k, v) in keyValueMap) {
            pairs.put(org.json.JSONArray().put(k).put(v))
        }
        val request = JSONObject().apply {
            put("args", org.json.JSONArray(args.toList()))
            put("pairs", pairs)
        }
        val reply = RustCore.bridgeCall("game.insertJsonValues", request.toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        val arr = json.optJSONArray("args") ?: return null
        if (arr.length() != args.size) return null
        return Array(arr.length()) { arr.optString(it) }
    }

    /**
     * 启动引擎接缝：带引号参数拆分（Rust 自有实现）。
     * Rust 不可用/失败返回 null，调用方回退 vendored Kotlin 实现。
     */
    fun splitPreservingQuotes(text: String, delimiter: Char): List<String>? {
        val request = JSONObject().apply {
            put("text", text)
            put("delimiter", delimiter.toString())
        }
        val reply = RustCore.bridgeCall("game.splitPreservingQuotes", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        val arr = json.optJSONArray("args") ?: return null
        return List(arr.length()) { arr.optString(it) }
    }


    fun tokenize(text: String, vars: Map<String, String>?): List<String>? {
        val pairs = org.json.JSONArray()
        vars?.forEach { (k, v) -> pairs.put(org.json.JSONArray().put(k).put(v)) }
        val request = JSONObject().put("text", text).put("pairs", pairs)
        val reply = RustCore.bridgeCall("game.tokenize", request.toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        val arr = json.optJSONArray("args") ?: return null
        return List(arr.length()) { arr.optString(it) }
    }
    fun decodeUnicode(text: String): String? = textBridge("game.decodeUnicode", text)
    fun stripColorCodes(text: String): String? = textBridge("game.stripColorCodes", text)

    /**
     * 启动引擎接缝：取标记与终止字符之间的子串（Rust 自有实现）。
     * 找不到时 Rust 返回 null、这里也返回 null，调用方回退 vendored
     * 逻辑得到同样的 null；Rust 不可用同样回退。
     */
    fun extractUntilCharacter(text: String, whatFor: String, terminator: Char): String? {
        val request = JSONObject()
            .put("text", text)
            .put("whatFor", whatFor)
            .put("terminator", terminator.toString())
        val reply = RustCore.bridgeCall("game.extractUntilCharacter", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || json.isNull("text")) return null
        return json.optString("text").takeIf { json.has("text") }
    }

    /** 接缝：是否含中文字符/中文标点（Rust 自有实现），失败回退 vendored。 */
    fun containsChinese(text: String?): Boolean? {
        if (text == null) return null
        val reply = RustCore.bridgeCall(
            "game.containsChinese",
            JSONObject().put("text", text).toString()
        ) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || !json.has("contains")) return null
        return json.optBoolean("contains")
    }

    /** 接缝：Levenshtein 编辑距离（Rust 自有实现），失败回退 vendored。 */
    fun levenshtein(a: String, b: String): Int? {
        val request = JSONObject().put("a", a).put("b", b)
        val reply = RustCore.bridgeCall("game.levenshtein", request.toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || !json.has("distance")) return null
        return json.optInt("distance", -1).takeIf { it >= 0 }
    }

    /** 加载器安装接缝：Forge/NeoForge 构建版本标准化（Rust），失败回退 vendored。 */
    fun forgeBuildVersion(version: String): String? =
        textBridge("game.forgeBuildVersion", version)

    /**
     * 加载器安装接缝：NeoForge 原始版本解析（Rust），
     * 返回 [标准化构建版本, 展示版本名, 对应 MC 版本, Maven baseUrl]，
     * 失败回退 vendored。
     */
    fun neoForgeVersionInfo(rawVersion: String, isLegacyForge: Boolean): List<String>? {
        val request = JSONObject()
            .put("text", rawVersion)
            .put("isLegacyForge", isLegacyForge)
        val reply = RustCore.bridgeCall("game.neoForgeVersionInfo", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) return null
        val arr = json.optJSONArray("args") ?: return null
        if (arr.length() != 4) return null
        return List(arr.length()) { arr.optString(it) }
    }

    /** 加载器安装接缝：Fabric/Quilt profile JSON 地址拼装（Rust），失败回退 vendored。 */
    fun fabricLikeProfileUrl(loaderUrl: String, inherit: String, version: String): String? {
        val request = JSONObject()
            .put("loaderUrl", loaderUrl)
            .put("inherit", inherit)
            .put("version", version)
        val reply = RustCore.bridgeCall("game.fabricLikeProfileUrl", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || !json.has("text")) return null
        return json.optString("text")
    }

    /** 加载器安装接缝：Forge 安装器下载地址拼装（Rust），失败回退 vendored。 */
    fun forgeInstallerUrl(
        baseUrl: String,
        inherit: String,
        fileVersion: String,
        category: String,
        fileExtension: String
    ): String? {
        val request = JSONObject()
            .put("baseUrl", baseUrl)
            .put("inherit", inherit)
            .put("fileVersion", fileVersion)
            .put("category", category)
            .put("fileExtension", fileExtension)
        val reply = RustCore.bridgeCall("game.forgeInstallerUrl", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || !json.has("text")) return null
        return json.optString("text")
    }

    /**
     * 加载器安装接缝：Forge 安装处理器 token 替换（Rust）。
     * 非法模式 Rust 返回 null、这里也返回 null，调用方回退 vendored
     * 抛同样的 IllegalArgumentException；Rust 不可用同样回退。
     */
    fun forgeReplaceTokens(tokens: Map<String, String>, value: String): String? {
        val pairs = org.json.JSONArray()
        tokens.forEach { (k, v) -> pairs.put(org.json.JSONArray().put(k).put(v)) }
        val request = JSONObject().put("text", value).put("pairs", pairs)
        val reply = RustCore.bridgeCall("game.forgeReplaceTokens", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || json.isNull("text")) return null
        return json.optString("text").takeIf { json.has("text") }
    }

    /**
     * 加载器安装接缝：Forge 版本分支解析（Rust），返回标准化四段构建版本；
     * vendored 会抛错的输入 Rust 返回 null、这里也返回 null，调用方回退
     * vendored 抛同样的错；Rust 不可用同样回退。
     */
    fun forgeVersionBuild(version: String, branch: String?, inherit: String): String? {
        val request = JSONObject()
            .put("version", version)
            .put("branch", branch ?: JSONObject.NULL)
            .put("inherit", inherit)
        val reply = RustCore.bridgeCall("game.forgeVersionBuild", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || json.isNull("text")) return null
        return json.optString("text").takeIf { json.has("text") }
    }

    /**
     * 加载器安装接缝：Forge 首选文件选择（Rust），
     * 返回 (hash, category)，失败回退 vendored。
     */
    fun forgePreferredFile(files: List<Triple<String, String, String?>>): Pair<String?, String>? {
        val arr = org.json.JSONArray()
        files.forEach { (category, format, hash) ->
            arr.put(
                org.json.JSONArray().put(category).put(format)
                    .put(hash ?: JSONObject.NULL)
            )
        }
        val reply = RustCore.bridgeCall(
            "game.forgePreferredFile",
            JSONObject().put("files", arr).toString()
        ) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || !json.has("category")) return null
        val hash = if (json.isNull("hash")) null else json.optString("hash")
        return hash to json.optString("category")
    }

    /** 加载器安装接缝：NeoForge 无效版本判定（Rust），失败回退 vendored。 */
    fun neoForgeVersionInvalid(versionId: String): Boolean? {
        val reply = RustCore.bridgeCall(
            "game.neoForgeVersionInvalid",
            JSONObject().put("text", versionId).toString()
        ) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || !json.has("invalid")) return null
        return json.optBoolean("invalid")
    }

    /** 加载器安装接缝：OptiFine 真实版本名（Rust），失败回退 vendored。 */
    fun optiFineRealVersion(displayName: String, inherit: String): String? {
        val request = JSONObject().put("displayName", displayName).put("inherit", inherit)
        val reply = RustCore.bridgeCall("game.optiFineRealVersion", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || !json.has("text")) return null
        return json.optString("text")
    }

    /**
     * 加载器安装接缝：Forge 官网 HTML MD5 提取（Rust）。
     * 无命中 Rust 返回 null、这里也返回 null，调用方回退 vendored
     * 得到同样的 null；Rust 不可用同样回退。
     */
    fun forgeHtmlMd5(html: String, marker: String): String? {
        val request = JSONObject().put("html", html).put("marker", marker)
        val reply = RustCore.bridgeCall("game.forgeHtmlMd5", request.toString())
            ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || json.isNull("text")) return null
        return json.optString("text").takeIf { json.has("text") }
    }


    /** 加载器安装接缝：Cleanroom 安装器链接（Rust），失败回退 vendored。 */
    fun cleanroomInstallerUrl(version: String): String? =
        textBridge("game.cleanroomInstallerUrl", version)

    /**
     * 加载器安装接缝：OptiFine 官网名称解析（Rust），返回
     * [displayName, fileName, version, inherit, releaseDate, forgeVersion?,
     * isPreview("true"/"false")]，失败回退 vendored。
     */
    fun optiFineOfficialNames(jar: String, date: String, forge: String): List<String?>? {
        val request = JSONObject().put("jar", jar).put("date", date).put("forge", forge)
        return itemsBridge("game.optiFineOfficialNames", request)
    }

    /**
     * 加载器安装接缝：OptiFine BMCLAPI 名称解析（Rust），返回
     * [displayName, version, requiredForgeVersion?, isPreview]，失败回退 vendored。
     */
    fun optiFineBmclNames(
        mcVersion: String,
        type: String,
        patch: String,
        forge: String?
    ): List<String?>? {
        val request = JSONObject()
            .put("mcVersion", mcVersion).put("type", type).put("patch", patch)
            .put("forge", forge ?: JSONObject.NULL)
        return itemsBridge("game.optiFineBmclNames", request)
    }

    /**
     * 加载器安装接缝：OptiFine adloadx 下载链接提取（Rust）。
     * 无命中返回 null，调用方回退 vendored 得到同样的 null。
     */
    fun optiFineDownloadUrl(html: String): String? {
        val reply = RustCore.bridgeCall(
            "game.optiFineDownloadUrl",
            JSONObject().put("text", html).toString()
        ) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || json.isNull("text")) return null
        return json.optString("text").takeIf { json.has("text") }
    }

    /**
     * 加载器安装接缝：Forge HTML 版本元信息（Rust），返回
     * [name, branch?, timeStr, isRecommended]；无命中/Rust 不可用返回
     * null，调用方回退 vendored。
     */
    fun forgeHtmlVersionMeta(html: String): List<String?>? =
        itemsBridge("game.forgeHtmlVersionMeta", JSONObject().put("text", html))

    private fun itemsBridge(method: String, request: JSONObject): List<String?>? {
        val reply = RustCore.bridgeCall(method, request.toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || json.isNull("items")) return null
        val arr = json.optJSONArray("items") ?: return null
        return List(arr.length()) { i -> if (arr.isNull(i)) null else arr.optString(i) }
    }

    private fun textBridge(method: String, text: String): String? {
        val reply = RustCore.bridgeCall(method, JSONObject().put("text", text).toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty() || !json.has("text")) return null
        return json.optString("text")
    }

    /** 实例列表原始 JSON（instances 数组）；失败返回 null。阻塞调用，IO 线程使用。 */
    fun instanceListJson(gameDir: File? = null): String? =
        callJson("instance.list", gameDirRequest(gameDir))

    /** 创建实例，返回实例 JSON；失败返回 null。阻塞调用，IO 线程使用。 */
    fun instanceCreateJson(
        name: String,
        gameVersion: String,
        loader: String = "vanilla",
        gameDir: File? = null,
    ): String? {
        val request = gameDirRequest(gameDir).apply {
            put("name", name)
            put("gameVersion", gameVersion)
            put("loader", loader)
        }
        return callJson("instance.create", request)
    }

    /** 删除实例；成功返回 true。阻塞调用，IO 线程使用。 */
    fun instanceDelete(id: String, gameDir: File? = null): Boolean {
        val request = gameDirRequest(gameDir).apply { put("id", id) }
        val reply = callJson("instance.delete", request) ?: return false
        return runCatching { JSONObject(reply).optBoolean("ok", false) }
            .getOrDefault(false)
    }

    /**
     * 读/写实例配置：configJson 为 null 时只读，带值时写入并回读。
     * 返回配置 JSON；失败返回 null。阻塞调用，IO 线程使用。
     */
    fun instanceConfigJson(id: String, configJson: String? = null, gameDir: File? = null): String? {
        val request = gameDirRequest(gameDir).apply {
            put("id", id)
            if (configJson != null) put("config", JSONObject(configJson))
        }
        val reply = callJson("instance.config", request) ?: return null
        return runCatching { JSONObject(reply).getJSONObject("config").toString() }
            .getOrNull()
    }

    private fun gameDirRequest(gameDir: File?): JSONObject = JSONObject().apply {
        if (gameDir != null) put("gameDir", gameDir.absolutePath)
    }

    private fun callJson(method: String, request: JSONObject): String? {
        val reply = RustCore.bridgeCall(method, request.toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) {
            android.util.Log.w("RustGame", "$method 失败: ${json.optString("error")}")
            return null
        }
        return reply
    }
}
