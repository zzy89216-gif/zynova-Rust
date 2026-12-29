/* SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7 */
/*
 * ZyNova Rust 与上游启动引擎之间的桥接类。
 *
 * 由 Rust 侧（zynova-platform 的 JNI 调用）通过类名
 * `com.movtery.zalithlauncher.bridge.ZynovaBridge` 静态调用 `launchGame`。
 * 放在 com.movtery.zalithlauncher.bridge 包下，以复用上游 proguard 的 keep 规则。
 */
package com.movtery.zalithlauncher.bridge

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log
import android.widget.Toast
import androidx.annotation.Keep
import com.movtery.zalithlauncher.components.Components
import com.movtery.zalithlauncher.components.InstallableItem
import com.movtery.zalithlauncher.components.UnpackComponentsTask
import com.movtery.zalithlauncher.components.jre.Jre
import com.movtery.zalithlauncher.components.jre.UnpackJnaTask
import com.movtery.zalithlauncher.components.jre.UnpackJreTask
import com.movtery.zalithlauncher.game.account.Account
import com.movtery.zalithlauncher.game.path.GamePathManager
import com.movtery.zalithlauncher.game.version.installed.Version
import com.movtery.zalithlauncher.game.version.installed.VersionsManager
import com.movtery.zalithlauncher.ui.activities.runGame
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

@Keep
object ZynovaBridge {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    /**
     * 用上游启动引擎启动指定版本。
     * @param gamesDir Rust 侧使用的游戏根目录（含 versions/libraries/assets）
     * @param versionName 版本 ID（如 1.20.1）
     * @param username 当前账号名
     * @param uuid 当前账号 UUID（带连字符）
     */
    @Keep
    @JvmStatic
    fun launchGame(
        context: Context,
        gamesDir: String,
        versionName: String,
        username: String,
        uuid: String,
    ): Boolean {
        val app = context.applicationContext
        scope.launch {
            try {
                toast(app, "正在准备启动环境…")
                try {
                    selectGamePath(gamesDir)
                } catch (e: Throwable) {
                    Log.w("ZynovaBridge", "切换游戏目录失败，沿用默认目录", e)
                }
                ensureRuntimes(app)
                val version = findVersion(versionName)
                    ?: throw IllegalStateException("未找到版本 $versionName（请先在版本管理中安装）")
                version.offlineAccountLogin = true
                val safeUuid = uuid.ifBlank { "00000000-0000-0000-0000-000000000000" }
                val account = Account(
                    uniqueUUID = safeUuid,
                    username = username.ifBlank { "Steve" },
                    profileId = safeUuid,
                    accessToken = "0",
                )
                // 必须用 Activity context（applicationContext 调 startActivity 会抛
                // "Calling startActivity() from outside of an Activity context requires the
                // FLAG_ACTIVITY_NEW_TASK flag"）。
                withContext(Dispatchers.Main) {
                    runGame(context, version, account)
                }
            } catch (e: Throwable) {
                toast(app, "启动失败: ${e.message ?: e.javaClass.simpleName}")
            }
        }
        return true
    }

    /** 由 Rust 侧在需要「所有文件访问」权限时调用（主线程打开授权页，带备用入口）。 */
    @Keep
    @JvmStatic
    fun openStorageSettings(context: Context) {
        val app = context.applicationContext
        Handler(Looper.getMainLooper()).post {
            val attempts = listOf(
                Intent(
                    Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                    Uri.parse("package:${app.packageName}")
                ),
                Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)
            )
            for (intent in attempts) {
                val ok = runCatching {
                    intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    app.startActivity(intent)
                }.isSuccess
                if (ok) return@post
            }
            Toast.makeText(app, "无法打开「所有文件访问」设置页", Toast.LENGTH_LONG).show()
        }
    }

    private fun toast(app: Context, msg: String) {
        Handler(Looper.getMainLooper()).post {
            runCatching { Toast.makeText(app, msg, Toast.LENGTH_LONG).show() }
        }
    }

    /** 把上游启动器的游戏目录切到 Rust 侧同一个目录。 */
    private suspend fun selectGamePath(gamesDir: String) {
        val target = File(gamesDir).absolutePath
        GamePathManager.reloadPath()
        GamePathManager.waitForRefresh()
        if (!GamePathManager.containsPath(target)) {
            runCatching { GamePathManager.addNewPath("ZyNova Rust", target) }
            GamePathManager.waitForRefresh()
        }
        val item = GamePathManager.gamePathData.value.firstOrNull {
            File(it.path).absolutePath == target
        }
        if (item != null && GamePathManager.getCurrentPath() != target) {
            runCatching { GamePathManager.saveCurrentPath(item.id) }
            GamePathManager.waitForRefresh()
        }
    }

    /**
     * 解包内置组件（LWJGL / authlib-injector 等）、JRE 与 JNA——与上游启动页相同的任务集；
     * 单个失败不影响其它。
     */
    private suspend fun ensureRuntimes(app: Context) {
        for (component in Components.entries) {
            try {
                val task = UnpackComponentsTask(app, component)
                if (!task.isCheckFailed() && task.checkState() != InstallableItem.State.FINISHED) {
                    task.run()
                }
            } catch (e: Throwable) {
                Log.w("ZynovaBridge", "解包组件 ${component.component} 失败", e)
            }
        }
        for (jre in Jre.entries) {
            try {
                val task = UnpackJreTask(app, jre)
                if (!task.isCheckFailed() && task.checkState() != InstallableItem.State.FINISHED) {
                    task.run()
                }
            } catch (e: Throwable) {
                Log.w("ZynovaBridge", "解包运行时 ${jre.jreName} 失败", e)
            }
        }
        try {
            val jna = UnpackJnaTask(app)
            if (!jna.isCheckFailed() && jna.checkState() != InstallableItem.State.FINISHED) {
                jna.run()
            }
        } catch (e: Throwable) {
            Log.w("ZynovaBridge", "解包 JNA 失败", e)
        }
    }

    private suspend fun findVersion(versionName: String): Version? {
        for (i in 0 until 30) {
            VersionsManager.refresh("ZynovaBridge")
            VersionsManager.waitForRefresh()
            val found = VersionsManager.versions.value.firstOrNull {
                it.getVersionName() == versionName
            }
            if (found != null) return found
            delay(200)
        }
        return null
    }
}
