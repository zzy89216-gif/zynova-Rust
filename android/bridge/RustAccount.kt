/* SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7 */
/*
 * Rust 账号服务的 Kotlin 入口（M5：账号 Rust 化）。
 *
 * 离线 / 微软设备码 / 外置验证（authlib）账号统一存 Rust 账号仓
 * （数据库 + 凭据仓，令牌不进普通配置）。全部为阻塞调用，IO 线程使用；
 * 失败返回 null，调用方回退上游账号实现。
 */
package com.movtery.zalithlauncher.bridge

import androidx.annotation.Keep
import org.json.JSONObject

@Keep
object RustAccount {

    /** 微软 OAuth 公共客户端 ID（本来就要进 APK，非机密）。 */
    const val MICROSOFT_CLIENT_ID = "7b66e168-f8cd-43fc-a52d-2e78dba189b0"

    /** 账号列表 JSON：{"accounts":[...],"currentId":...}；失败返回 null。 */
    fun listJson(): String? = callJson("account.list", JSONObject())

    /** 添加离线账号，返回账号 JSON；失败返回 null。 */
    fun addOfflineJson(name: String): String? =
        callJson("account.addOffline", JSONObject().put("name", name))

    /** 删除账号；成功返回 true。 */
    fun remove(id: String): Boolean = okCall("account.remove", id)

    /** 设置当前账号；成功返回 true。 */
    fun setCurrent(id: String): Boolean = okCall("account.setCurrent", id)

    /**
     * 微软设备码登录第一步：返回含 userCode/verificationUri/deviceCode 的 JSON。
     * deviceCode 仅供轮询，不得落盘或记日志。失败返回 null。
     */
    fun microsoftDeviceCodeJson(clientId: String = MICROSOFT_CLIENT_ID): String? =
        callJson(
            "account.microsoftDeviceCode",
            JSONObject().put("clientId", clientId)
        )

    /**
     * 微软设备码登录第二步：阻塞轮询直到用户完成授权或超时，
     * 成功返回账号 JSON。必须在 IO 线程调用。
     */
    fun microsoftPollJson(
        deviceCode: String,
        interval: Long = 5L,
        expiresIn: Long = 900L,
        clientId: String = MICROSOFT_CLIENT_ID,
    ): String? = callJson(
        "account.microsoftPoll",
        JSONObject()
            .put("clientId", clientId)
            .put("deviceCode", deviceCode)
            .put("interval", interval)
            .put("expiresIn", expiresIn)
    )

    /** 外置验证登录，返回账号 JSON；失败返回 null。密码仅用于本次请求。 */
    fun authlibLoginJson(server: String, username: String, password: String): String? =
        callJson(
            "account.authlibLogin",
            JSONObject()
                .put("server", server)
                .put("username", username)
                .put("password", password)
        )

    private fun okCall(method: String, id: String): Boolean {
        val reply = callJson(method, JSONObject().put("id", id)) ?: return false
        return runCatching { JSONObject(reply).optBoolean("ok", false) }
            .getOrDefault(false)
    }

    private fun callJson(method: String, request: JSONObject): String? {
        val reply = RustCore.bridgeCall(method, request.toString()) ?: return null
        val json = runCatching { JSONObject(reply) }.getOrNull() ?: return null
        if (json.optString("error").isNotEmpty()) {
            android.util.Log.w("RustAccount", "$method 失败: ${json.optString("error")}")
            return null
        }
        return reply
    }
}
