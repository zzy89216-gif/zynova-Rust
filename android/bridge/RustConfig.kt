/* SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7 */
/*
 * Rust 配置存储的 Kotlin 入口（M2：配置存储 Rust 化）。
 *
 * 上游设置单元（String / Boolean）经本对象读写 Rust 侧 KvStore
 * （App 私有目录 config/kv.toml，原子写入）。迁移策略：
 * - 读：Rust 有值用 Rust；没有则回退 MMKV 旧值并播种进 Rust；
 * - 写：Rust 与 MMKV 双写，Rust 为准，MMKV 保留作回滚兜底。
 * 放在 bridge 包下复用上游 proguard keep 规则。
 */
package com.movtery.zalithlauncher.bridge

import androidx.annotation.Keep

@Keep
object RustConfig {

    /** 读字符串配置；Rust 无此键时返回 null（调用方回退 MMKV 并播种）。 */
    fun getString(key: String): String? = RustCore.configGet(key)

    /** 写字符串配置到 Rust 存储；成功返回 true。 */
    fun putString(key: String, value: String): Boolean = RustCore.configSet(key, value)

    /** 读布尔配置；Rust 无此键或值非法时返回 null。 */
    fun getBoolean(key: String): Boolean? = when (RustCore.configGet(key)?.trim()?.lowercase()) {
        "true", "1" -> true
        "false", "0" -> false
        else -> null
    }

    /** 写布尔配置到 Rust 存储；成功返回 true。 */
    fun putBoolean(key: String, value: Boolean): Boolean =
        RustCore.configSet(key, value.toString())

    /** 读整数配置；Rust 无此键或值非法时返回 null。 */
    fun getInt(key: String): Int? = RustCore.configGet(key)?.trim()?.toIntOrNull()

    /** 写整数配置到 Rust 存储；成功返回 true。 */
    fun putInt(key: String, value: Int): Boolean = RustCore.configSet(key, value.toString())

    /** 读长整数配置；Rust 无此键或值非法时返回 null。 */
    fun getLong(key: String): Long? = RustCore.configGet(key)?.trim()?.toLongOrNull()

    /** 写长整数配置到 Rust 存储；成功返回 true。 */
    fun putLong(key: String, value: Long): Boolean = RustCore.configSet(key, value.toString())

    /** 读浮点配置；Rust 无此键或值非法时返回 null。 */
    fun getFloat(key: String): Float? = RustCore.configGet(key)?.trim()?.toFloatOrNull()

    /** 写浮点配置到 Rust 存储；成功返回 true。 */
    fun putFloat(key: String, value: Float): Boolean =
        RustCore.configSet(key, value.toString())
}
