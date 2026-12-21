#!/usr/bin/env python3
"""在 CI 工作区对 vendored 的上游源码（upstream/zynova，GPL-3.0 原样导入）打补丁。

用法: patch_upstream.py <upstream_root> <repo_root> <rust_so_path>

主要做：
1. gradle.properties：启动器显示名 / 版本号改成 ZyNova Rust 当前版；
2. build.gradle.kts：应用包名改为 com.zzy89216.zynovarust，限制 ABI 为 arm64-v8a，NDK 对齐 r30；
3. AndroidManifest.xml：保留上游 SplashActivity 为入口，注册 Rust NativeActivity 为开发面；
4. 放入 Kotlin 桥接类（RustCore/RustConfig/RustDownload/RustGame/RustAccount/RustResource/ZynovaBridge）与 Rust 的 arm64 动态库；
5. 本地化：跳过首启引导、公有游戏目录改 ZyNovaRust、品牌链接指向本项目；
6. 设置单元/下载/清单等调用点接到 Rust 底层（M2-M5）。
"""
import pathlib
import re
import shutil
import sys

upstream = pathlib.Path(sys.argv[1]).resolve()
repo = pathlib.Path(sys.argv[2]).resolve()
rust_so = pathlib.Path(sys.argv[3]).resolve()

module = upstream / "modules" / "ZalithLauncher"


def replace_once(path: pathlib.Path, old: str, new: str) -> None:
    text = path.read_text(encoding="utf-8")
    if old not in text:
        raise SystemExit(f"[patch] 未找到要替换的内容: {path}: {old[:60]!r}")
    path.write_text(text.replace(old, new, 1), encoding="utf-8")


# ---- 1) gradle.properties ----
props = module / "gradle.properties"
text = props.read_text(encoding="utf-8")
text = re.sub(r"^launcher_name=.*$", "launcher_name=ZyNova Rust", text, flags=re.M)
text = re.sub(r"^launcher_app_name=.*$", "launcher_app_name=ZyNova Rust", text, flags=re.M)
text = re.sub(r"^launcher_short_name=.*$", "launcher_short_name=ZyNova Rust", text, flags=re.M)
text = re.sub(
    r"^url_home=.*$",
    "url_home=https://github.com/zzy89216-gif/zynova-Rust",
    text,
    flags=re.M,
)
text = re.sub(r"^launcher_app_name=.*$", "launcher_app_name=ZyNova Rust", text, flags=re.M)
text = re.sub(r"^launcher_short_name=.*$", "launcher_short_name=ZyNova Rust", text, flags=re.M)
text = re.sub(r"^launcher_version_code=.*$", "launcher_version_code=12", text, flags=re.M)
text = re.sub(r"^launcher_version_name=.*$", "launcher_version_name=0.2.5", text, flags=re.M)
props.write_text(text, encoding="utf-8")

# ---- 2) build.gradle.kts ----
build = module / "build.gradle.kts"
text = build.read_text(encoding="utf-8")
text = text.replace('val zynovaPackageName = "com.zynova.launcher"',
                    'val zynovaPackageName = "com.zzy89216.zynovarust"')
anchor = '        buildConfigField("boolean", "DISABLE_INTEGRITY", disableIntegrity.toString())\n'
if anchor not in text:
    raise SystemExit("[patch] defaultConfig 锚点缺失")
text = text.replace(anchor, anchor + '''

        // 只打 arm64-v8a（Rust 端只提供 arm64 动态库）
        ndk {
            abiFilters += listOf("arm64-v8a")
        }
''', 1)
# NDK 对齐 rust-skia 预编译库的 clang 21 工具链（r30 = 30.0.16248370），
# 其 libc++_shared 才有 skia 预编译对象引用的 __ndk1 新符号
old_ndk = 'ndkVersion = "25.2.9519653"'
new_ndk = 'ndkVersion = "30.0.16248370"'
if old_ndk in text:
    text = text.replace(old_ndk, new_ndk, 1)
elif new_ndk not in text:
    raise SystemExit("[patch] 未找到 ndkVersion 行，无法对齐 NDK 版本")
build.write_text(text, encoding="utf-8")

# ---- 3) AndroidManifest.xml ----
# 架构反转（v0.2.0）：上游 ZyNova UI 直接作为应用入口（SplashActivity 保留 LAUNCHER），
# NativeActivity（Rust/Slint）降级为开发面，仅注册不作为入口。底层业务经 JNI 逐步 Rust 化。
manifest = module / "src" / "main" / "AndroidManifest.xml"
text = manifest.read_text(encoding="utf-8")
native_activity = '''        <!-- ZyNova Rust：Rust/Slint 界面作为启动入口 -->
        <activity
            android:name="android.app.NativeActivity"
            android:label="ZyNova Rust"
            android:exported="true"
            android:configChanges="keyboardHidden|orientation|screenSize|smallestScreenSize|screenLayout|keyboard|navigation|uiMode"
            android:windowSoftInputMode="adjustResize"
            android:theme="@android:style/Theme.Black.NoTitleBar.Fullscreen"
            android:hardwareAccelerated="true">
            <meta-data
                android:name="android.app.lib_name"
                android:value="zynova_android" />
        </activity>

        <activity
            android:name=".ui.activities.SplashActivity"'''
text = text.replace('''        <activity
            android:name=".ui.activities.SplashActivity"''', native_activity, 1)
manifest.write_text(text, encoding="utf-8")

# ---- 4) 桥接类 + Rust .so ----
bridge_src = repo / "android" / "bridge" / "ZynovaBridge.kt"
bridge_dst = module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher" / "bridge" / "ZynovaBridge.kt"
bridge_dst.parent.mkdir(parents=True, exist_ok=True)
shutil.copyfile(bridge_src, bridge_dst)

# Rust 底层服务入口（架构反转 v0.2.0）：注入 RustCore.kt
rustcore_src = repo / "android" / "bridge" / "RustCore.kt"
rustcore_dst = module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher" / "bridge" / "RustCore.kt"
shutil.copyfile(rustcore_src, rustcore_dst)

# M2 配置存储 Rust 化：注入 RustConfig.kt，并把 String/Boolean 设置单元
# 接到 Rust KvStore（读：Rust 优先、MMKV 回退播种；写：双写，Rust 为准）
rustconfig_src = repo / "android" / "bridge" / "RustConfig.kt"
rustconfig_dst = module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher" / "bridge" / "RustConfig.kt"
shutil.copyfile(rustconfig_src, rustconfig_dst)

unit_dir = module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher" / "setting" / "unit"

string_unit = unit_dir / "StringSettingUnit.kt"
text = string_unit.read_text(encoding="utf-8")
if "RustConfig" not in text:
    replace_once(
        string_unit,
        "import com.movtery.zalithlauncher.setting.launcherMMKV",
        "import com.movtery.zalithlauncher.bridge.RustConfig\n"
        "import com.movtery.zalithlauncher.setting.launcherMMKV",
    )
    replace_once(
        string_unit,
        """    override fun getValue(): String {
        return launcherMMKV().getString(key ,defaultValue)!!
            .also { state = it }
    }""",
        """    override fun getValue(): String {
        // ZyNova Rust M2：Rust 配置存储优先；无值时回退 MMKV 并播种进 Rust
        RustConfig.getString(key)?.let {
            state = it
            return it
        }
        val mmkv = launcherMMKV()
        return mmkv.getString(key ,defaultValue)!!
            .also {
                state = it
                // 仅播种真实存过的值，默认值不落盘（保留改默认值的余地）
                if (mmkv.containsKey(key)) RustConfig.putString(key, it)
            }
    }""",
    )
    replace_once(
        string_unit,
        """    override fun saveValue(v: String): String {
        launcherMMKV().putString(key, v).apply()
        return v
    }""",
        """    override fun saveValue(v: String): String {
        // ZyNova Rust M2：双写，Rust 为准，MMKV 作回滚兜底
        RustConfig.putString(key, v)
        launcherMMKV().putString(key, v).apply()
        return v
    }""",
    )
    print("[patch] StringSettingUnit 已接入 Rust 配置存储（M2）")

bool_unit = unit_dir / "BooleanSettingUnit.kt"
text = bool_unit.read_text(encoding="utf-8")
if "RustConfig" not in text:
    replace_once(
        bool_unit,
        "import com.movtery.zalithlauncher.setting.launcherMMKV",
        "import com.movtery.zalithlauncher.bridge.RustConfig\n"
        "import com.movtery.zalithlauncher.setting.launcherMMKV",
    )
    replace_once(
        bool_unit,
        """    override fun getValue(): Boolean {
        return launcherMMKV().getBoolean(key, defaultValue)
            .also { state = it }
    }""",
        """    override fun getValue(): Boolean {
        // ZyNova Rust M2：Rust 配置存储优先；无值时回退 MMKV 并播种进 Rust
        RustConfig.getBoolean(key)?.let {
            state = it
            return it
        }
        val mmkv = launcherMMKV()
        return mmkv.getBoolean(key, defaultValue)
            .also {
                state = it
                // 仅播种真实存过的值，默认值不落盘（保留改默认值的余地）
                if (mmkv.containsKey(key)) RustConfig.putBoolean(key, it)
            }
    }""",
    )
    replace_once(
        bool_unit,
        """    override fun saveValue(v: Boolean): Boolean {
        launcherMMKV().putBoolean(key, v).apply()
        return v
    }""",
        """    override fun saveValue(v: Boolean): Boolean {
        // ZyNova Rust M2：双写，Rust 为准，MMKV 作回滚兜底
        RustConfig.putBoolean(key, v)
        launcherMMKV().putBoolean(key, v).apply()
        return v
    }""",
    )
    print("[patch] BooleanSettingUnit 已接入 Rust 配置存储（M2）")

# M2 补齐：Int / Long / Float / Enum 设置单元同样接入 Rust 配置存储
def patch_numeric_unit(filename, type_name, mmkv_get, mmkv_put, rust_get, rust_put, coerce):
    unit = unit_dir / filename
    text = unit.read_text(encoding="utf-8")
    if "RustConfig" in text:
        return
    replace_once(
        unit,
        "import com.movtery.zalithlauncher.setting.launcherMMKV",
        "import com.movtery.zalithlauncher.bridge.RustConfig\n"
        "import com.movtery.zalithlauncher.setting.launcherMMKV",
    )
    replace_once(
        unit,
        f"""    override fun getValue(): {type_name} {{
        return launcherMMKV().{mmkv_get}(key, defaultValue){coerce}
            .also {{ state = it }}
    }}""",
        f"""    override fun getValue(): {type_name} {{
        // ZyNova Rust M2：Rust 配置存储优先；无值时回退 MMKV 并播种进 Rust
        RustConfig.{rust_get}(key)?.let {{
            val value = it{coerce}
            state = value
            return value
        }}
        val mmkv = launcherMMKV()
        return mmkv.{mmkv_get}(key, defaultValue){coerce}
            .also {{
                state = it
                if (mmkv.containsKey(key)) RustConfig.{rust_put}(key, it)
            }}
    }}""",
    )
    replace_once(
        unit,
        f"""        return v.coerceIn(valueRange).also {{ value ->
            launcherMMKV().{mmkv_put}(key, value).apply()
        }}""",
        f"""        return v.coerceIn(valueRange).also {{ value ->
            // ZyNova Rust M2：双写，Rust 为准，MMKV 作回滚兜底
            RustConfig.{rust_put}(key, value)
            launcherMMKV().{mmkv_put}(key, value).apply()
        }}""",
    )
    print(f"[patch] {filename} 已接入 Rust 配置存储（M2）")


patch_numeric_unit(
    "IntSettingUnit.kt", "Int", "getInt", "putInt", "getInt", "putInt",
    "\n            .coerceIn(valueRange)",
)
patch_numeric_unit(
    "LongSettingUnit.kt", "Long", "getLong", "putLong", "getLong", "putLong", "",
)
patch_numeric_unit(
    "FloatSettingUnit.kt", "Float", "getFloat", "putFloat", "getFloat", "putFloat", "",
)

enum_unit = unit_dir / "EnumSettingUnit.kt"
text = enum_unit.read_text(encoding="utf-8")
if "RustConfig" not in text:
    replace_once(
        enum_unit,
        "import com.movtery.zalithlauncher.setting.launcherMMKV",
        "import com.movtery.zalithlauncher.bridge.RustConfig\n"
        "import com.movtery.zalithlauncher.setting.launcherMMKV",
    )
    replace_once(
        enum_unit,
        """    override fun getValue(): E {
        val valueString: String = launcherMMKV().getString(key, defaultValue.name)!!
        return (getEnum(valueString) ?: defaultValue)
            .also { state = it }
    }""",
        """    override fun getValue(): E {
        // ZyNova Rust M2：Rust 配置存储优先；无值时回退 MMKV 并播种进 Rust
        RustConfig.getString(key)?.let { rustValue ->
            getEnum(rustValue)?.let {
                state = it
                return it
            }
        }
        val mmkv = launcherMMKV()
        val valueString: String = mmkv.getString(key, defaultValue.name)!!
        return (getEnum(valueString) ?: defaultValue)
            .also {
                state = it
                if (mmkv.containsKey(key)) RustConfig.putString(key, it.name)
            }
    }""",
    )
    replace_once(
        enum_unit,
        """    override fun saveValue(v: E): E {
        launcherMMKV().putString(key, v.name).apply()
        return v
    }""",
        """    override fun saveValue(v: E): E {
        // ZyNova Rust M2：双写，Rust 为准，MMKV 作回滚兜底
        RustConfig.putString(key, v.name)
        launcherMMKV().putString(key, v.name).apply()
        return v
    }""",
    )
    print("[patch] EnumSettingUnit 已接入 Rust 配置存储（M2）")

# M3 下载引擎 Rust 化：注入 RustDownload.kt，单文件与批量下载优先走 Rust 引擎，
# 失败回退上游 Kotlin 引擎（测试注入 client 时不走 Rust，保持上游测试语义）
rustdl_src = repo / "android" / "bridge" / "RustDownload.kt"
rustdl_dst = module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher" / "bridge" / "RustDownload.kt"
shutil.copyfile(rustdl_src, rustdl_dst)

dl_engine = (
    module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher"
    / "game" / "download" / "engine" / "DownloadEngine.kt"
)
text = dl_engine.read_text(encoding="utf-8")
if "RustDownload" not in text:
    replace_once(
        dl_engine,
        "        if (request.expectedSize > 0) stats.registerFile(request.expectedSize)",
        """        // ZyNova Rust M3：优先 Rust 下载引擎，失败回退上游 Kotlin 引擎
        var rustRegistered = false
        if (client == null) {
            var rustBytes = 0L
            try {
                if (request.expectedSize > 0) {
                    stats.registerFile(request.expectedSize)
                    rustRegistered = true
                }
                com.movtery.zalithlauncher.bridge.RustDownload.downloadFile(
                    urls = request.urls,
                    targetFile = request.targetFile,
                    sha1 = request.sha1,
                    expectedSize = request.expectedSize,
                    onBytesDelta = { delta ->
                        rustBytes += delta
                        stats.addBytes(delta)
                        sizeCallback(delta)
                    }
                )
                stats.markFileFinished()
                return
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                // 回退上游引擎：撤销 Rust 侧已计入的字节，避免重复计数
                if (rustBytes > 0) stats.addBytes(-rustBytes)
                android.util.Log.w("RustDownload", "Rust 下载失败，回退上游引擎: " + e.message)
            }
        }

        if (!rustRegistered && request.expectedSize > 0) stats.registerFile(request.expectedSize)""",
    )
    print("[patch] DownloadEngine 已接入 Rust 下载引擎（M3）")

batch_dl = (
    module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher"
    / "game" / "download" / "engine" / "BatchDownloader.kt"
)
text = batch_dl.read_text(encoding="utf-8")
if "RustDownload" not in text:
    replace_once(
        batch_dl,
        """        var lastError: Throwable? = null
        repeat(retryRounds + 1) {
            try {
                FileDownloader(""",
        """        var lastError: Throwable? = null
        // ZyNova Rust M3：批量下载优先 Rust 引擎，失败回退上游 FileDownloader
        if (clientOverride == null) {
            var rustBytes = 0L
            try {
                com.movtery.zalithlauncher.bridge.RustDownload.downloadFile(
                    urls = request.urls,
                    targetFile = request.targetFile,
                    sha1 = request.sha1,
                    expectedSize = request.expectedSize,
                    onBytesDelta = { delta ->
                        rustBytes += delta
                        stats.addBytes(delta)
                    }
                )
                onFileSuccess?.invoke(request)
                stats.markFileFinished()
                unfinished.remove(request.targetFile.absolutePath)
                return
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (rustBytes > 0) stats.addBytes(-rustBytes)
                Logger.warning(TAG, "Rust 下载失败，回退上游引擎: " + request.targetFile.name)
            }
        }
        repeat(retryRounds + 1) {
            try {
                FileDownloader(""",
    )
    print("[patch] BatchDownloader 已接入 Rust 下载引擎（M3）")

# M4 版本/实例 Rust 化：注入 RustGame.kt，版本清单优先经 Rust 拉取+缓存
rustgame_src = repo / "android" / "bridge" / "RustGame.kt"
rustgame_dst = module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher" / "bridge" / "RustGame.kt"
shutil.copyfile(rustgame_src, rustgame_dst)

mc_versions = (
    module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher"
    / "game" / "versioninfo" / "MinecraftVersions.kt"
)
text = mc_versions.read_text(encoding="utf-8")
if "RustGame" not in text:
    replace_once(
        mc_versions,
        """            withRetry("MinecraftVersions", maxRetries = 2) {
                val rawJson = fetchStringFromUrls(URL_MINECRAFT_VERSION_REPOS.mapBMCLMirrorUrls())""",
        """            withRetry("MinecraftVersions", maxRetries = 2) {
                // ZyNova Rust M4：版本清单优先经 Rust 拉取+缓存，失败回退上游
                val rawJson = com.movtery.zalithlauncher.bridge.RustGame.manifestJson(force = true)
                    ?: fetchStringFromUrls(URL_MINECRAFT_VERSION_REPOS.mapBMCLMirrorUrls())""",
    )
    print("[patch] MinecraftVersions 已接入 Rust 版本清单（M4）")

# M5 账号/资源 Rust 化：注入 RustAccount.kt / RustResource.kt；
# 账号保存时镜像进 Rust 账号仓（离线账号按用户名同步，失败不影响上游流程）
for bridge_name in ("RustAccount.kt", "RustResource.kt"):
    shutil.copyfile(
        repo / "android" / "bridge" / bridge_name,
        module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher" / "bridge" / bridge_name,
    )

accounts_mgr = (
    module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher"
    / "game" / "account" / "AccountsManager.kt"
)
text = accounts_mgr.read_text(encoding="utf-8")
if "RustAccount" not in text:
    replace_once(
        accounts_mgr,
        """            accountDao.saveAccount(account)
            Logger.info(TAG, "Saved account: ${account.username}")""",
        """            accountDao.saveAccount(account)
            Logger.info(TAG, "Saved account: ${account.username}")
            // ZyNova Rust M5：镜像进 Rust 账号仓（离线账号；失败不影响上游流程）
            runCatching {
                if (account.accountType == AccountType.LOCAL.tag) {
                    com.movtery.zalithlauncher.bridge.RustAccount.addOfflineJson(account.username)
                }
            }""",
    )
    print("[patch] AccountsManager 已镜像账号到 Rust 账号仓（M5）")

# ZLApplication.onCreate 里挂上 Rust 初始化（super.onCreate 之后第一件事）
zlapp = module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher" / "ZLApplication.kt"
text = zlapp.read_text(encoding="utf-8")
if "RustCore.init(this)" not in text:
    anchor = "        super.onCreate()"
    if anchor not in text:
        raise SystemExit("[patch] 未找到 ZLApplication.onCreate 的 super 调用")
    text = text.replace(
        anchor,
        anchor + "\n\n        // ZyNova Rust：加载 Rust 底层服务（配置/下载/实例等逐步由 Rust 接管）\n"
                + "        com.movtery.zalithlauncher.bridge.RustCore.init(this)",
        1,
    )
    zlapp.write_text(text, encoding="utf-8")

so_dst_dir = module / "src" / "main" / "jniLibs" / "arm64-v8a"
so_dst_dir.mkdir(parents=True, exist_ok=True)
shutil.copyfile(rust_so, so_dst_dir / "libzynova_android.so")

# ---- 4.5) 品牌指向 / 首启引导 / 公有目录（上游 UI 直用后的本地化）----
# 关于页与各处链接指向本项目仓库
url_mgr = module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher" / "path" / "UrlManager.kt"
text = url_mgr.read_text(encoding="utf-8")
old_url = 'const val URL_PROJECT: String = "https://github.com/zzy89216-gif/ZyNova"'
new_url = 'const val URL_PROJECT: String = "https://github.com/zzy89216-gif/zynova-Rust"'
if old_url in text:
    text = text.replace(old_url, new_url, 1)
    url_mgr.write_text(text, encoding="utf-8")

# 公有游戏目录改名，避免与上游原版 App 的 /storage/emulated/0/ZyNova 冲突
path_mgr = module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher" / "path" / "PathManager.kt"
text = path_mgr.read_text(encoding="utf-8")
old_dir = 'const val PUBLIC_GAME_DIR_NAME = "ZyNova"'
new_dir = 'const val PUBLIC_GAME_DIR_NAME = "ZyNovaRust"'
if old_dir in text:
    text = text.replace(old_dir, new_dir, 1)
    path_mgr.write_text(text, encoding="utf-8")

# 跳过首启引导（地区门 + 年龄/条款 Onboarding）——本项目面向已明确同意的用户
main_activity = module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher" / "ui" / "activities" / "MainActivity.kt"
text = main_activity.read_text(encoding="utf-8")
if "RegionGate.isAllowed()) {" in text:
    text = text.replace(
        "if (!com.movtery.zalithlauncher.onboarding.RegionGate.isAllowed()) {",
        "if (false) { // ZyNova Rust：跳过地区门",
        1,
    )
if "mutableStateOf(!OnboardingState.needsOnboarding())" in text:
    text = text.replace(
        "androidx.compose.runtime.mutableStateOf(!OnboardingState.needsOnboarding())",
        "androidx.compose.runtime.mutableStateOf(true) // ZyNova Rust：跳过首启引导",
        1,
    )
# 移除数据迁移页：本项目是新项目，无上游老用户数据要迁，启动直达主页
# （上游 needsMigration 在私有目录有残留时每次启动都弹迁移完成页）
if "GameDirMigration.needsMigration()" in text:
    text = text.replace(
        "mutableStateOf(com.movtery.zalithlauncher.path.GameDirMigration.needsMigration())",
        "mutableStateOf(false) // ZyNova Rust：移除迁移页，启动直达主页",
        1,
    )
main_activity.write_text(text, encoding="utf-8")
print("[patch] 已跳过首启引导并移除数据迁移页")

# ---- 4.6) 全局液态玻璃（ZyNova Rust 视觉身份）----
# 上游默认：背景模糊关（0）、玻璃强度 2、首页按钮透明材质——玻璃感很弱。
# 本项目默认开启全局液态玻璃：背景统一模糊 + 更强玻璃渐变/高光描边 +
# 背景暗色遮罩保文字对比度。只调默认值与玻璃组件参数，用户仍可在设置里改。
java_root = module / "src" / "main" / "java" / "com" / "movtery" / "zalithlauncher"

all_settings = java_root / "setting" / "AllSettings.kt"
replace_once(
    all_settings,
    'val launcherBackgroundOpacity = intSetting("launcherBackgroundOpacity", 80, 20..100)',
    'val launcherBackgroundOpacity = intSetting("launcherBackgroundOpacity", 28, 20..100)',
)
replace_once(
    all_settings,
    'val backgroundBlur = intSetting("backgroundBlur", 0, 0..40)',
    'val backgroundBlur = intSetting("backgroundBlur", 28, 0..40)',
)
replace_once(
    all_settings,
    'val codexGlassStrength = intSetting("codexGlassStrength", 2, 2..16)',
    'val codexGlassStrength = intSetting("codexGlassStrength", 12, 2..16)',
)
replace_once(
    all_settings,
    'val homeButtonMaterial = enumSetting("homeButtonMaterial", HomeButtonMaterial.Transparent)',
    'val homeButtonMaterial = enumSetting("homeButtonMaterial", HomeButtonMaterial.LiquidGlass)',
)
print("[patch] 液态玻璃默认值已开启（模糊 28 / 强度 12 / 卡片灰底不透明度 28 / 首页按钮液态玻璃）")

# 卡片玻璃：三段渐变（顶部高光更亮）+ 更清晰的描边 + 顶部 1dp 高光线
launcher_elements = java_root / "ui" / "screens" / "content" / "elements" / "LauncherElements.kt"
replace_once(
    launcher_elements,
    """    val dark = isLauncherInDarkTheme()
    val base = if (dark) Color.White else Color.Black
    val edge = base.copy(alpha = if (dark) 0.10f else 0.08f)

    return this.drawBehind {
        drawRect(
            brush = Brush.verticalGradient(
                listOf(base.copy(alpha = strength), base.copy(alpha = strength * 0.45f))
            )
        )
        drawRect(color = edge, style = Stroke(width = 1.dp.toPx()))
    }""",
    """    val dark = isLauncherInDarkTheme()
    val base = if (dark) Color.White else Color.Black

    return this.drawBehind {
        // ZyNova Rust 液态玻璃 v3：白 10% 叠层打底，颜色不发灰
        drawRect(color = Color.White.copy(alpha = if (dark) 0.10f else 0.16f))
        // 顶部高光 → 中部通透 → 底部收暗，模拟玻璃厚度与折射层次
        drawRect(
            brush = Brush.verticalGradient(
                0f to base.copy(alpha = strength * 1.15f),
                0.4f to base.copy(alpha = strength * 0.35f),
                1f to Color.Black.copy(alpha = if (dark) 0.06f else 0.03f)
            )
        )
        // 1dp 亮边：整圈高光描边带出厚感，顶部最亮
        drawRect(
            color = Color.White.copy(alpha = if (dark) 0.50f else 0.60f),
            style = Stroke(width = 1.dp.toPx())
        )
        drawRect(
            color = Color.White.copy(alpha = if (dark) 0.55f else 0.8f),
            size = androidx.compose.ui.geometry.Size(size.width, 1.dp.toPx())
        )
        // 边缘折射：左右边缘微彩色色散线（左青右品红），液态感来源
        drawRect(
            color = Color(0xFF7FD4FF).copy(alpha = 0.20f),
            size = androidx.compose.ui.geometry.Size(1.5.dp.toPx(), size.height)
        )
        drawRect(
            color = Color(0xFFFF9AD5).copy(alpha = 0.18f),
            topLeft = androidx.compose.ui.geometry.Offset(size.width - 1.5.dp.toPx(), 0f),
            size = androidx.compose.ui.geometry.Size(1.5.dp.toPx(), size.height)
        )
        // 底部内侧暗边：玻璃下沿的阴影厚度
        drawRect(
            color = Color.Black.copy(alpha = if (dark) 0.22f else 0.10f),
            topLeft = androidx.compose.ui.geometry.Offset(0f, size.height - 1.dp.toPx()),
            size = androidx.compose.ui.geometry.Size(size.width, 1.dp.toPx())
        )
    }""",
)

# 背景层加渐变遮罩：壁纸再亮，压在上面的文字也保持对比度
replace_once(
    launcher_elements,
    """                viewModel.isImage -> {
                    BackgroundImage(
                        modifier = Modifier.fillMaxSize(),
                        imageFile = viewModel.backgroundFile,
                        refreshTrigger = viewModel.refreshTrigger
                    )
                }
            }
        }
    }
}""",
    """                viewModel.isImage -> {
                    BackgroundImage(
                        modifier = Modifier.fillMaxSize(),
                        imageFile = viewModel.backgroundFile,
                        refreshTrigger = viewModel.refreshTrigger
                    )
                }
            }
        }
        // ZyNova Rust：背景渐变遮罩（上浅下深），保证玻璃卡片与文字对比度
        val dark = isLauncherInDarkTheme()
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(
                    Brush.verticalGradient(
                        listOf(
                            Color.Black.copy(alpha = if (dark) 0.03f else 0.02f),
                            Color.Black.copy(alpha = if (dark) 0.24f else 0.10f)
                        )
                    )
                )
        )
    }
}""",
)
print("[patch] 卡片玻璃渐变/高光/背景遮罩已增强")

# 默认背景：无自设壁纸时用大块柔和色团（深蓝+粉紫，水面/云朵感），
# 玻璃才有东西可折射；自设壁纸时不覆盖。壁纸叠加饱和度增强，颜色不发灰。
replace_once(
    launcher_elements,
    "        if (viewModel.isValid) {",
    """        if (!viewModel.isValid) {
            // ZyNova Rust 默认液态背景：大海+沙丘大块柔和色团，主色海蓝+沙金
            val darkBg = isLauncherInDarkTheme()
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(
                        Brush.verticalGradient(
                            listOf(
                                if (darkBg) Color(0xFF0F3D63) else Color(0xFFDCE9FF),
                                if (darkBg) Color(0xFF0B2A44) else Color(0xFFF3E4F5)
                            )
                        )
                    )
                    .drawBehind {
                        drawRect(
                            brush = Brush.radialGradient(
                                colors = listOf(
                                    Color(0xFF2FA8E0).copy(alpha = if (darkBg) 0.75f else 0.45f),
                                    Color.Transparent
                                ),
                                center = androidx.compose.ui.geometry.Offset(size.width * 0.15f, size.height * 0.1f),
                                radius = size.maxDimension * 0.75f
                            )
                        )
                        drawRect(
                            brush = Brush.radialGradient(
                                colors = listOf(
                                    Color(0xFF7FE3D4).copy(alpha = if (darkBg) 0.45f else 0.32f),
                                    Color.Transparent
                                ),
                                center = androidx.compose.ui.geometry.Offset(size.width * 0.9f, size.height * 0.35f),
                                radius = size.maxDimension * 0.7f
                            )
                        )
                        drawRect(
                            brush = Brush.radialGradient(
                                colors = listOf(
                                    Color(0xFFF2C078).copy(alpha = if (darkBg) 0.50f else 0.38f),
                                    Color.Transparent
                                ),
                                center = androidx.compose.ui.geometry.Offset(size.width * 0.45f, size.height * 1.05f),
                                radius = size.maxDimension * 0.8f
                            )
                        )
                    }
            )
        }
        if (viewModel.isValid) {""",
)
# 壁纸饱和度增强（1.55 倍），配合模糊避免发灰
replace_once(
    launcher_elements,
    "import androidx.compose.ui.graphics.Brush",
    "import androidx.compose.ui.graphics.Brush\n"
    "import androidx.compose.ui.graphics.ColorFilter\n"
    "import androidx.compose.ui.graphics.ColorMatrix",
)
replace_once(
    launcher_elements,
    """    AsyncImage(
        modifier = modifier,
        model = request,
        imageLoader = imageLoader,
        contentDescription = null,
        contentScale = ContentScale.Crop
    )""",
    """    AsyncImage(
        modifier = modifier,
        model = request,
        imageLoader = imageLoader,
        contentDescription = null,
        contentScale = ContentScale.Crop,
        // ZyNova Rust：饱和度增强，模糊后颜色不发灰
        colorFilter = ColorFilter.colorMatrix(ColorMatrix().apply { setToSaturation(1.7f) })
    )""",
)
# 模糊半径上限提高：默认可达 36dp，低端机 16dp
replace_once(
    launcher_elements,
    "    val cap = if (Runtime.getRuntime().availableProcessors() <= 4) 12 else 24",
    "    val cap = if (Runtime.getRuntime().availableProcessors() <= 4) 16 else 36",
)
print("[patch] 默认柔和彩色背景 + 壁纸饱和度 + 模糊上限已增强")

# 顶栏/胶囊导航/迷你播放器的 codexGlass 同步增强
codex_glass = java_root / "ui" / "components" / "CodexGlass.kt"
replace_once(
    codex_glass,
    "    strength: Float = 0.08f,",
    "    strength: Float = 0.10f,",
)
replace_once(
    codex_glass,
    """    val top = base.copy(alpha = strength)
    val bottom = base.copy(alpha = strength * 0.45f)
    val borderColor = base.copy(alpha = if (dark) 0.10f else 0.08f)

    return this
        .clip(shape)
        .background(Brush.verticalGradient(listOf(top, bottom)))
        .border(borderWidth, borderColor, shape)""",
    """    val borderColor = Color.White.copy(alpha = if (dark) 0.50f else 0.60f)

    return this
        .clip(shape)
        .background(
            Brush.verticalGradient(
                0f to base.copy(alpha = strength * 1.4f),
                0.45f to base.copy(alpha = strength * 0.7f),
                1f to base.copy(alpha = strength * 0.25f)
            )
        )
        .border(borderWidth, borderColor, shape)""",
)
print("[patch] codexGlass（顶栏/导航/播放器）已增强")

# 胶囊导航弹动感（参考 Apple Music 液态玻璃导航）：选中胶囊弹性形变拉伸，
# 切换时 spring 过冲回弹，选中底色换白色玻璃 + 亮边
top_bar = java_root / "ui" / "screens" / "main" / "LauncherTopBar.kt"
replace_once(
    top_bar,
    "import androidx.compose.animation.core.animateDpAsState",
    "import androidx.compose.animation.core.animateDpAsState\n"
    "import androidx.compose.animation.core.animateFloatAsState\n"
    "import androidx.compose.animation.core.spring\n"
    "import androidx.compose.animation.expandHorizontally\n"
    "import androidx.compose.animation.shrinkHorizontally\n"
    "import androidx.compose.foundation.border\n"
    "import androidx.compose.ui.graphics.graphicsLayer",
)
replace_once(
    top_bar,
    """    val horizontalPadding by animateDpAsState(
        targetValue = if (selected) 12.dp else 10.dp,
        label = "capsuleItemPadding"
    )

    Row(
        modifier = Modifier
            .clip(RoundedCornerShape(22.dp))
            .background(
                if (selected) MaterialTheme.colorScheme.primary.copy(alpha = 0.14f)
                else Color.Transparent
            )
            .clickable(onClick = onClick)
            .padding(horizontal = horizontalPadding, vertical = 8.dp),""",
    """    // ZyNova Rust：弹性形变——选中时胶囊拉伸过冲再回弹，液态弹动感
    val horizontalPadding by animateDpAsState(
        targetValue = if (selected) 14.dp else 10.dp,
        animationSpec = spring(dampingRatio = 0.55f, stiffness = 380f),
        label = "capsuleItemPadding"
    )
    val capsuleScale by animateFloatAsState(
        targetValue = if (selected) 1.07f else 1f,
        animationSpec = spring(dampingRatio = 0.45f, stiffness = 320f),
        label = "capsuleItemScale"
    )

    Row(
        modifier = Modifier
            .graphicsLayer {
                scaleX = capsuleScale
                scaleY = 2f - capsuleScale
            }
            .clip(RoundedCornerShape(22.dp))
            .background(
                if (selected) Color.White.copy(alpha = 0.24f)
                else Color.Transparent
            )
            .border(
                width = 1.dp,
                color = if (selected) Color.White.copy(alpha = 0.55f) else Color.Transparent,
                shape = RoundedCornerShape(22.dp)
            )
            .clickable(onClick = onClick)
            .padding(horizontal = horizontalPadding, vertical = 8.dp),""",
)
replace_once(
    top_bar,
    "        AnimatedVisibility(visible = selected) {",
    """        AnimatedVisibility(
            visible = selected,
            enter = expandHorizontally(spring(dampingRatio = 0.6f, stiffness = 380f)) + fadeIn(),
            exit = shrinkHorizontally(spring(dampingRatio = 0.8f, stiffness = 500f)) + fadeOut()
        ) {""",
)
print("[patch] 胶囊导航弹性形变已加入")

# 全局覆盖：默认液态背景也算「背景可见」，否则无自设壁纸时所有卡片/表面
# 被判定不透明，玻璃全被盖住（设置页一片纯色灰的根源）
bg_vm = java_root / "viewmodel" / "BackgroundViewModel.kt"
replace_once(
    bg_vm,
    "        get() = isValid && (isImage || (isVideo && BackgroundVideoController.firstFrameRendered))",
    "        // ZyNova Rust：无自设壁纸时有默认液态彩色背景，同样算可见，\n"
    "        // 全局卡片/侧边栏/对话框保持半透明玻璃而非纯色\n"
    "        get() = !isValid || isImage || (isVideo && BackgroundVideoController.firstFrameRendered)",
)
# 设置侧边栏：选中指示器换白色玻璃
settings_screen = java_root / "ui" / "screens" / "content" / "SettingsScreen.kt"
replace_once(
    settings_screen,
    "import androidx.compose.material3.NavigationRailItem",
    "import androidx.compose.material3.NavigationRailItem\n"
    "import androidx.compose.material3.NavigationRailItemDefaults\n"
    "import androidx.compose.ui.graphics.Color",
)
replace_once(
    settings_screen,
    """            NavigationRailItem(
                selected = settingsScreenKey == item.key,""",
    """            NavigationRailItem(
                colors = NavigationRailItemDefaults.colors(
                    indicatorColor = Color.Transparent
                ),
                selected = settingsScreenKey == item.key,""",
)
# 对话框表面：半透明玻璃底色（原 cardColor(false) 纯色）
dialogs = java_root / "ui" / "components" / "Dialogs.kt"
text = dialogs.read_text(encoding="utf-8")
n_dialog = text.count("color = cardColor(false)")
if n_dialog:
    dialogs.write_text(text.replace("color = cardColor(false)", "color = cardColor(true)"), encoding="utf-8")
print(f"[patch] 对话框玻璃底色：{n_dialog} 处")
# Rail 选中胶囊：白色玻璃 + 弹性扩散
simple_rail = java_root / "ui" / "components" / "_SimpleRail.kt"
replace_once(
    simple_rail,
    "    backgroundColor: Color = MaterialTheme.colorScheme.secondaryContainer,",
    "    backgroundColor: Color = Color.White.copy(alpha = 0.26f),",
)
replace_once(
    simple_rail,
    "        animationSpec = tween(durationMillis = 300, easing = FastOutSlowInEasing),",
    "        animationSpec = androidx.compose.animation.core.spring(dampingRatio = 0.55f, stiffness = 320f),",
)
print("[patch] 全局玻璃覆盖：默认背景可见/侧边栏/对话框/Rail 已对齐")

# 字体：全局无衬线现代字体（用户反馈字体扁/不好看）。
# 上游字阶未指定 fontFamily，走系统默认，部分机型默认字体偏扁/衬线感；
# 显式锁定 FontFamily.SansSerif（Roboto / Noto Sans CJK），标题字重提到 Bold。
type_kt = java_root / "ui" / "theme" / "Type.kt"
replace_once(
    type_kt,
    "import androidx.compose.ui.text.font.FontWeight",
    "import androidx.compose.ui.text.font.FontFamily\n"
    "import androidx.compose.ui.text.font.FontWeight",
)
# 所有字阶 copy(...) 注入 fontFamily；正文三阶原本直接引用 materialBase，改 copy 注入
text = type_kt.read_text(encoding="utf-8")
text = text.replace("fontWeight = FontWeight.SemiBold,", "fontFamily = FontFamily.SansSerif,\n        fontWeight = FontWeight.Bold,")
text = text.replace("labelLarge = materialBase.labelLarge.copy(fontWeight = FontWeight.SemiBold)",
                    "labelLarge = materialBase.labelLarge.copy(fontFamily = FontFamily.SansSerif, fontWeight = FontWeight.Bold)")
text = text.replace("labelMedium = materialBase.labelMedium.copy(fontWeight = FontWeight.SemiBold)",
                    "labelMedium = materialBase.labelMedium.copy(fontFamily = FontFamily.SansSerif, fontWeight = FontWeight.Bold)")
text = text.replace("labelSmall = materialBase.labelSmall.copy(fontWeight = FontWeight.Medium)",
                    "labelSmall = materialBase.labelSmall.copy(fontFamily = FontFamily.SansSerif, fontWeight = FontWeight.Medium)")
for style in ("bodyLarge", "bodyMedium", "bodySmall"):
    text = text.replace(f"{style} = materialBase.{style},",
                        f"{style} = materialBase.{style}.copy(fontFamily = FontFamily.SansSerif),")
# 经典字阶同样锁定无衬线
styles = ["displayLarge","displayMedium","displaySmall","headlineLarge","headlineMedium","headlineSmall",
          "titleLarge","titleMedium","titleSmall","bodyLarge","bodyMedium","bodySmall",
          "labelLarge","labelMedium","labelSmall"]
classic = "val ClassicTypography: Typography = Typography(\n" + ",\n".join(
    f"    {st} = materialBase.{st}.copy(fontFamily = FontFamily.SansSerif)" for st in styles) + "\n)"
text = text.replace("val ClassicTypography: Typography = Typography()", classic)
type_kt.write_text(text, encoding="utf-8")
print("[patch] 全局无衬线字体已锁定（SansSerif + 标题 Bold）")

# 自定义壁纸玻璃失效修复（v3）：
# 1) MainScreen 整屏 Surface 用 launcherBackgroundOpacity(旧默认 68%) 灰色盖住壁纸，
#    自定义壁纸被灰层闷死、玻璃全失效 → Surface alpha 降为该值的 45%。
# 2) 背景模糊被「不透明度>=100 就跳过」门控 → 去掉门控，模糊恒开。
# 3) 老用户 MMKV 里存着旧默认值（模糊 0 / 不透明度 68~100 / 玻璃强度 2），
#    只改默认值对他们无效 → 一次性迁移把旧默认值抬到玻璃参数。
# 4) 无壁纸时自适应 scrim 不应再压暗默认液态背景。
main_screen = java_root / "ui" / "screens" / "main" / "MainScreen.kt"
replace_once(
    main_screen,
    "        targetValue = if (isBackgroundVisible) launcherBackgroundOpacity else 1f,",
    "        // ZyNova Rust v3：整屏底色只留薄薄一层，壁纸/默认背景透出来给玻璃折射\n"
    "        targetValue = if (isBackgroundVisible) launcherBackgroundOpacity * 0.45f else 1f,",
)
replace_once(
    main_screen,
    "        !isBackgroundVisible -> 0f          //没有壁纸时不需要",
    "        LocalBackgroundViewModel.current?.isValid != true -> 0f // ZyNova Rust：默认液态背景不压 scrim",
)
replace_once(
    launcher_elements,
    "    if (blur <= 0 || AllSettings.launcherBackgroundOpacity.state >= 100) return this",
    "    if (blur <= 0) return this // ZyNova Rust：模糊不被不透明度门控，自定义壁纸同样实时模糊",
)
replace_once(
    all_settings,
    """    fun migrateAppearanceDefaults() {
        if (appearanceDefaultsMigrated.getValue()) return""",
    """    fun migrateAppearanceDefaults() {
        // ZyNova Rust v3 一次性迁移：老存档的旧默认值会让液态玻璃失效
        // （自定义壁纸时尤甚），把停在旧默认值上的项抬到玻璃参数
        if (!glassV3Migrated.getValue()) {
            runCatching {
                if (backgroundBlur.getValue() == 0) backgroundBlur.save(28)
                if (launcherBackgroundOpacity.getValue() >= 68) launcherBackgroundOpacity.save(28)
                if (codexGlassStrength.getValue() <= 2 || codexGlassStrength.getValue() == 8) codexGlassStrength.save(12)
                glassV3Migrated.save(true)
            }
        }
        if (appearanceDefaultsMigrated.getValue()) return""",
)
replace_once(
    all_settings,
    '    private val appearanceDefaultsMigrated = boolSetting("appearanceDefaultsMigrated", false)',
    '    private val appearanceDefaultsMigrated = boolSetting("appearanceDefaultsMigrated", false)\n'
    '    private val glassV3Migrated = boolSetting("glassV3Migrated", false)',
)
print("[patch] 自定义壁纸玻璃修复：Surface 薄层/模糊去门控/旧默认值迁移")

# 设置侧边栏滑动玻璃指示器（参考 Apple Music 选中胶囊滑动形变）：
# 一颗液态玻璃胶囊在侧边栏内 spring 过冲滑动跟随选中项，移动中拉伸形变；
# NavigationRailItem 自带指示器已关透明，避免双影。顶栏胶囊弹动同步加强。
replace_once(
    top_bar,
    "        targetValue = if (selected) 1.07f else 1f,",
    "        targetValue = if (selected) 1.10f else 1f,",
)
replace_once(
    settings_screen,
    "import androidx.compose.foundation.basicMarquee",
    "import androidx.compose.animation.core.animateFloatAsState\n"
    "import androidx.compose.animation.core.spring\n"
    "import androidx.compose.foundation.background\n"
    "import androidx.compose.foundation.basicMarquee\n"
    "import androidx.compose.foundation.border\n"
    "import androidx.compose.foundation.layout.size\n"
    "import androidx.compose.foundation.shape.RoundedCornerShape\n"
    "import androidx.compose.runtime.mutableStateMapOf\n"
    "import androidx.compose.runtime.remember\n"
    "import androidx.compose.ui.graphics.Brush\n"
    "import androidx.compose.ui.graphics.graphicsLayer\n"
    "import androidx.compose.ui.layout.onGloballyPositioned\n"
    "import androidx.compose.ui.layout.positionInParent\n"
    "import androidx.compose.ui.platform.LocalDensity",
)
text = settings_screen.read_text(encoding="utf-8")
start_marker = "    val scrollState = rememberScrollState()"
end_marker = "\n@Composable\nprivate fun NavigationUI("
i = text.index(start_marker)
j = text.index(end_marker)
new_tabmenu = """    val scrollState = rememberScrollState()
    // ZyNova Rust：滑动玻璃指示器——记录每项位置，胶囊 spring 过冲跟随选中项
    val itemBounds = remember { mutableStateMapOf<Int, Triple<Float, Float, Float>>() }
    val selectedIndex = settingItems.indexOfFirst { it.key == settingsScreenKey }
    val target = itemBounds[selectedIndex]
    val indicatorY by animateFloatAsState(
        targetValue = target?.first ?: 0f,
        animationSpec = spring(dampingRatio = 0.52f, stiffness = 300f),
        label = "sidebarIndicatorY"
    )
    val indicatorH by animateFloatAsState(
        targetValue = target?.second ?: 0f,
        animationSpec = spring(dampingRatio = 0.6f, stiffness = 340f),
        label = "sidebarIndicatorH"
    )
    Column(
        modifier = modifier
            .fadeEdge(scrollState)
            .width(IntrinsicSize.Min)
            .padding(start = 8.dp)
            .offset { IntOffset(x = xOffset.roundToPx(), y = 0) }
            .verticalScroll(scrollState),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        Box {
            if (target != null && indicatorH > 0f) {
                val density = LocalDensity.current
                val stretch = 1f + (kotlin.math.abs(indicatorY - target.first) / 260f).coerceAtMost(0.22f)
                Box(
                    modifier = Modifier
                        .offset {
                            IntOffset(
                                x = ((target.third - 60.dp.toPx()) / 2f).toInt(),
                                y = indicatorY.toInt()
                            )
                        }
                        .size(
                            width = 60.dp,
                            height = with(density) { indicatorH.toDp() }
                        )
                        .graphicsLayer {
                            scaleY = stretch
                            scaleX = 2f - stretch
                        }
                        .background(
                            Brush.verticalGradient(
                                listOf(
                                    Color.White.copy(alpha = 0.22f),
                                    Color.White.copy(alpha = 0.10f)
                                )
                            ),
                            RoundedCornerShape(28.dp)
                        )
                        .border(
                            width = 1.dp,
                            color = Color.White.copy(alpha = 0.50f),
                            shape = RoundedCornerShape(28.dp)
                        )
                )
            }
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                Spacer(modifier = Modifier.height(12.dp))
                settingItems.forEachIndexed { index, item ->
                    if (item.division) {
                        HorizontalDivider(
                            modifier = Modifier
                                .padding(vertical = 12.dp)
                                .fillMaxWidth(0.4f)
                                .alpha(0.4f),
                            color = MaterialTheme.colorScheme.onSurface
                        )
                    }
                    Box(
                        modifier = Modifier.onGloballyPositioned { coords ->
                            itemBounds[index] = Triple(
                                coords.positionInParent().y,
                                coords.size.height.toFloat(),
                                coords.size.width.toFloat()
                            )
                        }
                    ) {
                        NavigationRailItem(
                            colors = NavigationRailItemDefaults.colors(
                                indicatorColor = Color.Transparent
                            ),
                            selected = settingsScreenKey == item.key,
                            onClick = { navigateTo(item.key) },
                            icon = { item.icon() },
                            label = {
                                Text(
                                    modifier = Modifier.basicMarquee(iterations = Int.MAX_VALUE),
                                    text = stringResource(item.textRes),
                                    maxLines = 1,
                                    style = MaterialTheme.typography.labelMedium
                                )
                            }
                        )
                    }
                    Spacer(modifier = Modifier.height(8.dp))
                }
            }
        }
    }
}
"""
text = text[:i] + new_tabmenu + text[j:]
settings_screen.write_text(text, encoding="utf-8")
print("[patch] 设置侧边栏滑动玻璃指示器已加入")

# 设置侧边栏抽屉交互（用户规格）：左边缘右滑呼出、左滑/点空白收起、
# 拖动 1:1 跟手可中途打断反向、松手按位置+速度判定、弹簧阻尼比 0.75
# 中低刚度轻微过冲、拖过最大宽度橡皮筋阻力、列表上下弹性回弹、
# 图标点击缩小 0.92 再弹回。面板保持液态玻璃（codexGlass）。
replace_once(
    settings_screen,
    "import androidx.compose.foundation.basicMarquee",
    "import androidx.compose.animation.core.Animatable\n"
    "import androidx.compose.animation.core.Spring\n"
    "import androidx.compose.foundation.basicMarquee\n"
    "import androidx.compose.foundation.clickable\n"
    "import androidx.compose.foundation.gestures.detectHorizontalDragGestures\n"
    "import androidx.compose.foundation.interaction.MutableInteractionSource\n"
    "import androidx.compose.foundation.interaction.collectIsPressedAsState\n"
    "import androidx.compose.runtime.mutableStateOf\n"
    "import androidx.compose.runtime.rememberCoroutineScope\n"
    "import androidx.compose.runtime.setValue\n"
    "import androidx.compose.ui.geometry.Offset\n"
    "import androidx.compose.ui.input.nestedscroll.NestedScrollConnection\n"
    "import androidx.compose.ui.input.nestedscroll.NestedScrollSource\n"
    "import androidx.compose.ui.input.nestedscroll.nestedScroll\n"
    "import androidx.compose.ui.input.pointer.pointerInput\n"
    "import androidx.compose.ui.input.pointer.util.VelocityTracker\n"
    "import androidx.compose.ui.unit.Velocity\n"
    "import com.movtery.zalithlauncher.ui.components.codexGlass\n"
    "import kotlinx.coroutines.Job\n"
    "import kotlinx.coroutines.launch\n"
    "import kotlin.math.roundToInt",
)
replace_once(
    settings_screen,
    "import androidx.compose.foundation.layout.Row\n",
    "",
)
# 布局：内容全宽，侧边栏改为覆盖式玻璃抽屉（原 Row 并排）
replace_once(
    settings_screen,
    """        Row(modifier = Modifier.fillMaxSize()) {
            TabMenu(
                modifier = Modifier.fillMaxHeight(),
                isVisible = isVisible,
                settingsScreenKey = backStackViewModel.settingsScreen.currentKey,
                navigateTo = { settingKey ->
                    key.backStack.navigateOnce(settingKey)
                }
            )
            NavigationUI(""",
    """        GlassSidebarDrawer(
            isVisible = isVisible,
            sidebar = {
                TabMenu(
                    modifier = Modifier.fillMaxHeight(),
                    isVisible = isVisible,
                    settingsScreenKey = backStackViewModel.settingsScreen.currentKey,
                    navigateTo = { settingKey ->
                        key.backStack.navigateOnce(settingKey)
                    }
                )
            }
        ) {
            NavigationUI(""",
)
replace_once(
    settings_screen,
    """                eventViewModel = eventViewModel,
                submitError = submitError,
                modifier = Modifier.fillMaxHeight()
            )
        }
    }
}""",
    """                eventViewModel = eventViewModel,
                submitError = submitError,
                modifier = Modifier.fillMaxSize()
            )
        }
    }
}

/**
 * ZyNova Rust 设置侧边栏玻璃抽屉。
 * 左边缘右滑呼出、左滑或点空白收起；拖动 1:1 跟手、可中途打断反向拖；
 * 松手按位置与滑动速度判定展开/收起；弹簧阻尼比 0.75、中低刚度，
 * 轻微过冲回弹；拖过最大宽度有橡皮筋阻力。
 */
@Composable
private fun GlassSidebarDrawer(
    isVisible: Boolean,
    sidebar: @Composable () -> Unit,
    content: @Composable () -> Unit
) {
    val density = LocalDensity.current
    // 面板可见宽 104dp，左侧多留 28dp 玻璃余量，弹簧过冲时不露底
    val panelWidthPx = with(density) { 104.dp.toPx() }
    val extraPx = with(density) { 28.dp.toPx() }
    val openPx = -extraPx
    val hiddenPx = -(panelWidthPx + extraPx)
    val offset = remember { Animatable(hiddenPx) }
    val scope = rememberCoroutineScope()
    var settleJob by remember { mutableStateOf<Job?>(null) }

    fun rubber(raw: Float): Float = when {
        // 拖过最大宽度：超出部分衰减，橡皮筋阻力
        raw > openPx -> openPx + (raw - openPx) * 0.35f
        raw < hiddenPx -> hiddenPx + (raw - hiddenPx) * 0.35f
        else -> raw
    }

    fun settle(velocity: Float) {
        settleJob?.cancel()
        val midpoint = (openPx + hiddenPx) / 2f
        val open = velocity > 500f || (velocity > -500f && offset.value > midpoint)
        settleJob = scope.launch {
            offset.animateTo(
                targetValue = if (open) openPx else hiddenPx,
                animationSpec = spring(
                    dampingRatio = 0.75f,
                    stiffness = Spring.StiffnessMediumLow
                ),
                initialVelocity = velocity
            )
        }
    }

    // 边缘区与面板共用同一套跟手拖动手势；新拖动打断正在进行的弹簧
    fun dragModifier(): Modifier = Modifier.pointerInput(panelWidthPx) {
        val tracker = VelocityTracker()
        detectHorizontalDragGestures(
            onDragStart = {
                settleJob?.cancel()
                tracker.resetTracking()
                scope.launch { offset.stop() }
            },
            onHorizontalDrag = { change, dragAmount ->
                tracker.addPosition(change.uptimeMillis, change.position)
                change.consume()
                scope.launch { offset.snapTo(rubber(offset.value + dragAmount)) }
            },
            onDragEnd = { settle(tracker.calculateVelocity().x) },
            onDragCancel = { settle(0f) }
        )
    }

    LaunchedEffect(isVisible) {
        if (!isVisible) {
            settleJob?.cancel()
            offset.snapTo(hiddenPx)
        }
    }

    val progress = ((offset.value - hiddenPx) / panelWidthPx).coerceIn(0f, 1f)

    Box(modifier = Modifier.fillMaxSize()) {
        content()

        // 空白遮罩：随展开进度渐显，点击收起
        if (progress > 0.01f) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color.Black.copy(alpha = 0.32f * progress))
                    .clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null
                    ) { settle(-1000f) }
            )
        }

        // 左边缘呼出手势区 + 玻璃小把手提示
        if (progress < 0.99f) {
            Box(
                modifier = Modifier
                    .align(Alignment.CenterStart)
                    .fillMaxHeight()
                    .width(28.dp)
                    .then(dragModifier())
            ) {
                if (progress < 0.05f) {
                    Box(
                        modifier = Modifier
                            .align(Alignment.CenterStart)
                            .padding(start = 4.dp)
                            .size(width = 5.dp, height = 72.dp)
                            .background(
                                Color.White.copy(alpha = 0.30f),
                                RoundedCornerShape(3.dp)
                            )
                            .border(
                                width = 1.dp,
                                color = Color.White.copy(alpha = 0.50f),
                                shape = RoundedCornerShape(3.dp)
                            )
                    )
                }
            }
        }

        // 液态玻璃面板本体：可左滑收起，同样 1:1 跟手
        Box(
            modifier = Modifier
                .align(Alignment.CenterStart)
                .fillMaxHeight()
                .width(132.dp)
                .offset { IntOffset(x = offset.value.roundToInt(), y = 0) }
                .codexGlass(
                    shape = RoundedCornerShape(topEnd = 28.dp, bottomEnd = 28.dp),
                    strength = 0.10f
                )
                .then(dragModifier())
                .padding(start = 28.dp)
        ) {
            sidebar()
        }
    }
}""",
)
# 列表上下弹性回弹：嵌套滚动捕获到顶/到底的溢出量，橡皮筋衰减后弹簧回位
replace_once(
    settings_screen,
    """    Column(
        modifier = modifier
            .fadeEdge(scrollState)""",
    """    // ZyNova Rust：列表到顶/到底弹性回弹（溢出量衰减跟手，松手弹簧回位）
    val overscrollY = remember { Animatable(0f) }
    val overscrollScope = rememberCoroutineScope()
    val overscrollConnection = remember {
        object : NestedScrollConnection {
            override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
                val current = overscrollY.value
                if (current != 0f && available.y * current < 0f) {
                    val consumedY = if (current > 0f) {
                        maxOf(available.y, -current)
                    } else {
                        minOf(available.y, -current)
                    }
                    overscrollScope.launch { overscrollY.snapTo(current + consumedY) }
                    return Offset(0f, consumedY)
                }
                return Offset.Zero
            }

            override fun onPostScroll(
                consumed: Offset,
                available: Offset,
                source: NestedScrollSource
            ): Offset {
                if (available.y != 0f) {
                    overscrollScope.launch {
                        val next = (overscrollY.value + available.y * 0.35f)
                            .coerceIn(-140f, 140f)
                        overscrollY.snapTo(next)
                    }
                    return Offset(0f, available.y)
                }
                return Offset.Zero
            }

            override suspend fun onPreFling(available: Velocity): Velocity {
                overscrollScope.launch {
                    overscrollY.animateTo(
                        0f,
                        spring(dampingRatio = 0.75f, stiffness = Spring.StiffnessMediumLow)
                    )
                }
                return Velocity.Zero
            }

            override suspend fun onPostFling(
                consumed: Velocity,
                available: Velocity
            ): Velocity {
                overscrollScope.launch {
                    overscrollY.animateTo(
                        0f,
                        spring(dampingRatio = 0.75f, stiffness = Spring.StiffnessMediumLow)
                    )
                }
                return Velocity.Zero
            }
        }
    }
    LaunchedEffect(scrollState.isScrollInProgress) {
        if (!scrollState.isScrollInProgress && overscrollY.value != 0f) {
            overscrollY.animateTo(
                0f,
                spring(dampingRatio = 0.75f, stiffness = Spring.StiffnessMediumLow)
            )
        }
    }
    Column(
        modifier = modifier
            .graphicsLayer { translationY = overscrollY.value }
            .nestedScroll(overscrollConnection)
            .fadeEdge(scrollState)""",
)
# 图标点击：轻微缩小 0.92 再弹簧弹回
replace_once(
    settings_screen,
    """                    Box(
                        modifier = Modifier.onGloballyPositioned { coords ->""",
    """                    val itemInteraction = remember { MutableInteractionSource() }
                    val itemPressed by itemInteraction.collectIsPressedAsState()
                    val itemScale by animateFloatAsState(
                        targetValue = if (itemPressed) 0.92f else 1f,
                        animationSpec = spring(dampingRatio = 0.55f, stiffness = 500f),
                        label = "sidebarItemPressScale"
                    )
                    Box(
                        modifier = Modifier
                            .graphicsLayer {
                                scaleX = itemScale
                                scaleY = itemScale
                            }
                            .onGloballyPositioned { coords ->""",
)
replace_once(
    settings_screen,
    """                            selected = settingsScreenKey == item.key,
                            onClick = { navigateTo(item.key) },""",
    """                            selected = settingsScreenKey == item.key,
                            interactionSource = itemInteraction,
                            onClick = { navigateTo(item.key) },""",
)
print("[patch] 设置侧边栏抽屉交互已加入（边缘呼出/跟手/弹簧/橡皮筋/弹性列表/图标按压）")


# ---- 4.7) 品牌字样对齐 ZyNova Rust（上游 UI 文案批量替换）----
# 上游文案把本应用称作 ZyNova（原版名），与实际身份不符。规则：
# - 公有目录路径 /ZyNova → /ZyNovaRust
# - ZyNova Launcher / ZyNova → ZyNova Rust
# - 例外保留：ZyNova Discord（上游社区归属）、作者署名与 GPL 归属
res_root = module / "src" / "main" / "res"
brand_files = 0
brand_hits = 0
for strings_xml in sorted(res_root.glob("values*/strings*.xml")):
    text = strings_xml.read_text(encoding="utf-8")
    if "ZyNova" not in text:
        continue
    new = text
    # 防双重替换：先保护已正确的 ZyNovaRust，避免 ZyNova→ZyNova Rust 二次命中
    new = new.replace("ZyNovaRust", "@@ZYRUSTDIR@@")
    new = new.replace("ZyNova Discord", "@@ZYDISCORD@@")
    new = new.replace("ZyNova 的 Discord", "@@ZYDISCORD2@@")
    new = new.replace("/ZyNova/", "/@@ZYRUSTDIR@@/")
    new = new.replace("/ZyNova ", "/@@ZYRUSTDIR@@ ")
    new = new.replace("ZyNova Launcher", "@@ZYBRAND@@")
    new = new.replace("ZyNova", "ZyNova Rust")
    new = new.replace("@@ZYBRAND@@", "ZyNova Rust")
    new = new.replace("@@ZYRUSTDIR@@", "ZyNovaRust")
    new = new.replace("@@ZYDISCORD@@", "ZyNova Discord")
    new = new.replace("@@ZYDISCORD2@@", "ZyNova 的 Discord")
    if new != text:
        brand_hits += text.count("ZyNova")
        brand_files += 1
        strings_xml.write_text(new, encoding="utf-8")
print(f"[patch] 字符串资源品牌对齐：{brand_files} 个文件、约 {brand_hits} 处 ZyNova → ZyNova Rust")

# 更新检查必须查本项目 Release，不能查上游原版（否则会提示装原版）
replace_once(
    url_mgr,
    'const val URL_ZY_NOVA_RELEASE_LATEST: String = "https://api.github.com/repos/zzy89216-gif/ZyNova/releases/latest"',
    'const val URL_ZY_NOVA_RELEASE_LATEST: String = "https://api.github.com/repos/zzy89216-gif/zynova-Rust/releases/latest"',
)

# Kotlin 可见文案 / UA / 日志中的原版品牌逐处对齐
brand_replacements = [
    ("viewmodel/AIChatViewModel.kt", "你是 ZyNova 启动器内置的 AI 助手", "你是 ZyNova Rust 启动器内置的 AI 助手"),
    ("ai/audit/AIAuditLog.kt", "ZyNova AI Agent 写操作审计日志", "ZyNova Rust AI Agent 写操作审计日志"),
    ("game/link/hongshi/HongshiNodes.kt", '"ZyNova-Launcher-Hongshi"', '"ZyNovaRust-Hongshi"'),
    ("utils/security/IntegrityHooks.kt", '"User-Agent", "ZyNova"', '"User-Agent", "ZyNovaRust"'),
    ("setting/SettingDescriptions.kt", "用默认名 ZyNova", "用默认名 ZyNova Rust"),
    ("ui/activities/PiracyWarningActivity.kt", '"https://github.com/zzy89216-gif/ZyNova"', '"https://github.com/zzy89216-gif/zynova-Rust"'),
    ("ui/activities/PiracyWarningActivity.kt", 'text = "ZyNova Launcher"', 'text = "ZyNova Rust"'),
    ("ui/screens/content/settings/AboutExtras.kt", 'ClipData.newPlainText("ZyNova", text)', 'ClipData.newPlainText("ZyNova Rust", text)'),
]
for rel, old, new in brand_replacements:
    target = java_root / rel
    text = target.read_text(encoding="utf-8")
    if old in text:
        target.write_text(text.replace(old, new), encoding="utf-8")
        print(f"[patch] 品牌对齐 {rel}")
    else:
        print(f"[patch] 警告：{rel} 未找到品牌锚点 {old[:40]!r}，跳过")

# 升级日志文案
upgrade_vm = java_root / "viewmodel" / "LauncherUpgradeViewModel.kt"
text = upgrade_vm.read_text(encoding="utf-8")
upgrade_vm.write_text(text.replace("ZyNova update", "ZyNova Rust update").replace(
    "ZyNova is running", "ZyNova Rust is running").replace(
    "check for ZyNova updates", "check for ZyNova Rust updates"), encoding="utf-8")

# 法律/引导文案（虽已跳过首启引导，品牌仍对齐，避免任何入口露出原版名）
legal_files = 0
for legal in sorted((java_root / "onboarding").glob("*.kt")):
    text = legal.read_text(encoding="utf-8")
    if "ZyNova" in text:
        legal.write_text(
            text.replace("ZyNovaRust", "@@ZYRUSTDIR@@")
            .replace("ZyNova Launcher", "@@ZYBRAND@@")
            .replace("ZyNova", "ZyNova Rust")
            .replace("@@ZYBRAND@@", "ZyNova Rust")
            .replace("@@ZYRUSTDIR@@", "ZyNovaRust"),
            encoding="utf-8",
        )
        legal_files += 1
print(f"[patch] 法律/引导文案品牌对齐：{legal_files} 个文件")

# ---- 5) ndk-build C 代码兼容 NDK r30 ----
# NDK r30 的 sysroot 移除了 PAGE_SIZE 宏（16KB 页适配），改为运行时取真实页大小
nsbypass = module / "src" / "main" / "jni" / "driver_helper" / "nsbypass.c"
if nsbypass.exists():
    text = nsbypass.read_text(encoding="utf-8")
    if "_SC_PAGESIZE" not in text:
        anchor = "#include <elf.h>"
        if anchor not in text:
            raise SystemExit("[patch] nsbypass.c 锚点缺失")
        text = text.replace(anchor, anchor + '''

// NDK r30+ 的 sysroot 不再提供 PAGE_SIZE 宏，运行时取真实页大小（兼容 16KB 页设备）
#ifndef PAGE_SIZE
#define PAGE_SIZE sysconf(_SC_PAGESIZE)
#endif''', 1)
        nsbypass.write_text(text, encoding="utf-8")
        print("[patch] nsbypass.c 已适配 NDK r30")

awt_bridge = module / "src" / "main" / "jni" / "awt_bridge.c"
if awt_bridge.exists():
    text = awt_bridge.read_text(encoding="utf-8")
    fixed = text.replace(
        "ReleaseIntArrayElements(runtimeJNIEnvPtr_GRAPHICS, jreRgbArray, rgbArray, NULL);",
        "ReleaseIntArrayElements(runtimeJNIEnvPtr_GRAPHICS, jreRgbArray, rgbArray, 0);",
    )
    if fixed != text:
        awt_bridge.write_text(fixed, encoding="utf-8")
        print("[patch] awt_bridge.c 已修正 jint mode 参数（clang 21 拒绝 NULL 隐式转换）")
# 去掉其它 ABI 的预编译库（只发 arm64）
for abi in ("armeabi-v7a", "x86", "x86_64"):
    d = module / "src" / "main" / "jniLibs" / abi
    if d.is_dir():
        shutil.rmtree(d)

print("[patch] 上游已打好补丁：包名 com.zzy89216.zynovarust，NativeActivity 启动入口，arm64 + 桥接 + .so")
