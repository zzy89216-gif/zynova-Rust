/*
 * ZyNova Rust 与上游启动引擎之间的桥接类。
 *
 * 由 Rust 侧（zynova-platform 的 JNI 调用）通过类名
 * `com.movtery.zalithlauncher.bridge.ZynovaBridge` 静态调用 `launchGame`。
 * 放在 com.movtery.zalithlauncher.bridge 包下，以复用上游 proguard 的 keep 规则。
 */
package com.movtery.zalithlauncher.bridge

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.annotation.Keep
import com.movtery.zalithlauncher.components.InstallableItem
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
                selectGamePath(gamesDir)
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
                withContext(Dispatchers.Main) {
                    runGame(app, version, account)
                }
            } catch (e: Throwable) {
                toast(app, "启动失败: ${e.message ?: e.javaClass.simpleName}")
            }
        }
        return true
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

    /** 解包内置 JRE 与 JNA（与上游启动页走同一套任务）。 */
    private suspend fun ensureRuntimes(app: Context) {
        for (jre in Jre.entries) {
            val task = UnpackJreTask(app, jre)
            if (!task.isCheckFailed() && task.checkState() != InstallableItem.State.FINISHED) {
                task.run()
            }
        }
        val jna = UnpackJnaTask(app)
        if (!jna.isCheckFailed() && jna.checkState() != InstallableItem.State.FINISHED) {
            jna.run()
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
