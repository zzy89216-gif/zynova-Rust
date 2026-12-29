/* SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7 */
/*
 * Rust 底层服务的 Kotlin 入口（架构反转 v0.2.0）。
 *
 * 上游 UI（Compose）通过本对象调用 Rust 核心：初始化、配置、后续逐步接管
 * 下载引擎 / 版本 / 实例 / 账号 / 资源搜索。放在 bridge 包下复用上游 proguard keep 规则。
 */
package com.movtery.zalithlauncher.bridge

import android.content.Context
import androidx.annotation.Keep

@Keep
object RustCore {
    private var inited = false

    init {
        runCatching { System.loadLibrary("zynova_android") }
            .onFailure { android.util.Log.e("RustCore", "加载 libzynova_android 失败", it) }
    }

    /** 应用启动时调用一次：把 App 上下文交给 Rust，初始化底层目录与服务。 */
    fun init(context: Context): Boolean {
        if (inited) return true
        val ok = try {
            nativeInit(context.applicationContext)
        } catch (t: Throwable) {
            android.util.Log.e("RustCore", "nativeInit 失败", t)
            false
        }
        inited = ok
        android.util.Log.i("RustCore", "init = $ok, version = ${runCatching { version() }.getOrDefault("?")}")
        return ok
    }

    fun version(): String = try { nativeVersion() } catch (t: Throwable) { "unavailable" }

    /** M2：读 Rust 配置存储；键不存在或底层未就绪时返回 null（调用方回退 MMKV）。 */
    fun configGet(key: String): String? = try {
        nativeConfigGet(key)
    } catch (t: Throwable) {
        android.util.Log.e("RustCore", "configGet 失败: $key", t)
        null
    }

    /** M2：写 Rust 配置存储并持久化；成功返回 true。 */
    fun configSet(key: String, value: String): Boolean = try {
        nativeConfigSet(key, value)
    } catch (t: Throwable) {
        android.util.Log.e("RustCore", "configSet 失败: $key", t)
        false
    }

    /**
     * M3-M5 通用桥接：method + JSON 入参 → JSON 出参。
     * 失败返回带 error 字段的 JSON；底层未就绪时返回 null（调用方回退上游实现）。
     */
    fun bridgeCall(method: String, arg: String): String? = try {
        nativeBridgeCall(method, arg)
    } catch (t: Throwable) {
        android.util.Log.e("RustCore", "bridgeCall 失败: $method", t)
        null
    }

    @Keep external fun nativeInit(appContext: Context): Boolean
    @Keep external fun nativeBridgeCall(method: String, arg: String): String
    @Keep external fun nativeVersion(): String
    @Keep external fun nativeConfigGet(key: String): String?
    @Keep external fun nativeConfigSet(key: String, value: String): Boolean
}
