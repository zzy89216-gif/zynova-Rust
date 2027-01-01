#!/usr/bin/env python3
"""在 CI 工作区对 vendored 的上游源码（upstream/zynova，GPL-3.0 原样导入）打补丁。

用法: patch_upstream.py <upstream_root> <repo_root> <rust_so_path>

主要做：
1. gradle.properties：启动器显示名 / 版本号改成 ZyNova Rust 当前版；
2. build.gradle.kts：应用包名改为 com.zzy89216.zynovarust，限制 ABI 为 arm64-v8a，NDK 对齐 r30；
3. AndroidManifest.xml：保留上游 SplashActivity 为入口，注册 Rust NativeActivity 为开发面；
4. 放入 Kotlin 桥接类（RustCore/RustConfig/RustDownload/RustGame/RustAccount/RustResource/ZynovaBridge）与 Rust 的 arm64 动态库；
5. 本地化：跳过地区门、公有游戏目录改 ZyNovaRust、品牌链接指向本项目；
6. 设置单元/下载/清单等调用点接到 Rust 底层（M2-M5）；
7. 许可证 GPL-3.0 + 第7条 a-f 附加条款注入应用内：关于页合规
   板块、许可证全文页（raw 资源 = 仓库 LICENSE）；不走初始条款三页
   与年龄验证，启动直达主页。
"""
import pathlib
import re
import shutil
import sys

upstream = pathlib.Path(sys.argv[1]).resolve()
repo = pathlib.Path(sys.argv[2]).resolve()
rust_so = pathlib.Path(sys.argv[3]).resolve()

module = upstream / "modules" / "ZalithLauncher"
# 上游源码三棵树（28.9.0 起）：ZyNova / ZalithLauncher2-Modified / ZalithLauncher2-Original
src_trees = [upstream / "modules" / "ZyNova" / "ZalithLauncher" / "java",
             upstream / "modules" / "ZalithLauncher2-Modified" / "ZalithLauncher" / "java",
             upstream / "modules" / "ZalithLauncher2-Original" / "ZalithLauncher" / "java"]
def find_src(rel):
    for tree in src_trees:
        cand = tree / "com" / "movtery" / "zalithlauncher" / rel
        if cand.exists(): return cand
    raise SystemExit(f"[patch] 三棵树中未找到源文件: {rel}")
java_root = src_trees[0] / "com" / "movtery" / "zalithlauncher"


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
text = re.sub(r"^launcher_version_code=.*$", "launcher_version_code=15", text, flags=re.M)
text = re.sub(r"^launcher_version_name=.*$", "launcher_version_name=0.2.8", text, flags=re.M)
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
bridge_dst = java_root / "bridge" / "ZynovaBridge.kt"
bridge_dst.parent.mkdir(parents=True, exist_ok=True)
shutil.copyfile(bridge_src, bridge_dst)

# Rust 底层服务入口（架构反转 v0.2.0）：注入 RustCore.kt
rustcore_src = repo / "android" / "bridge" / "RustCore.kt"
rustcore_dst = java_root / "bridge" / "RustCore.kt"
shutil.copyfile(rustcore_src, rustcore_dst)

# M2 配置存储 Rust 化：注入 RustConfig.kt，并把 String/Boolean 设置单元
# 接到 Rust KvStore（读：Rust 优先、MMKV 回退播种；写：双写，Rust 为准）
rustconfig_src = repo / "android" / "bridge" / "RustConfig.kt"
rustconfig_dst = java_root / "bridge" / "RustConfig.kt"
shutil.copyfile(rustconfig_src, rustconfig_dst)

unit_dir = find_src("setting/unit/StringSettingUnit.kt").parent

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
        //MMKV 里存了 null/损坏值时 getString 可能返回 null：退回默认值，绝不 !! 崩启动路径
        return (launcherMMKV().getString(key, defaultValue) ?: defaultValue)
            .also { state = it }
    }""",
        """    override fun getValue(): String {
        // ZyNova Rust M2：Rust 配置存储优先；无值时回退 MMKV 并播种进 Rust
        RustConfig.getString(key)?.let {
            state = it
            return it
        }
        val mmkv = launcherMMKV()
        return (mmkv.getString(key, defaultValue) ?: defaultValue)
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
        val valueString: String = launcherMMKV().getString(key, defaultValue.name) ?: defaultValue.name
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
        val valueString: String = mmkv.getString(key, defaultValue.name) ?: defaultValue.name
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
rustdl_dst = java_root / 'bridge' / 'RustDownload.kt'
shutil.copyfile(rustdl_src, rustdl_dst)

dl_engine = find_src("game/download/engine/DownloadEngine.kt")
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

batch_dl = find_src("game/download/engine/BatchDownloader.kt")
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
rustgame_dst = java_root / 'bridge' / 'RustGame.kt'
shutil.copyfile(rustgame_src, rustgame_dst)

mc_versions = find_src("game/versioninfo/MinecraftVersions.kt")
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

# 启动引擎接缝：LWJGL 版本探测优先经 Rust 自有实现，失败回退 vendored Kotlin 逻辑
launch_args = find_src("game/launch/LaunchArgs.kt")
text = launch_args.read_text(encoding="utf-8")
if "RustGame.lwjglVersion" not in text:
    replace_once(
        launch_args,
        """fun detectLwjglVersion(manifest: GameManifest): Int {
    for (lib in manifest.libraries) {""",
        """fun detectLwjglVersion(manifest: GameManifest): Int {
    // ZyNova Rust 启动引擎接缝：LWJGL 版本探测走 Rust 自有实现，失败回退下方原逻辑
    com.movtery.zalithlauncher.bridge.RustGame
        .lwjglVersion(manifest.libraries.mapNotNull { it.name })
        ?.let { return it }
    for (lib in manifest.libraries) {""",
    )
    print("[patch] LaunchArgs LWJGL 探测已接入 Rust（启动引擎接缝）")

# 启动/下载接缝：库坐标转本地路径优先经 Rust 自有实现，失败/特殊库回退 vendored
dl_utils = find_src("game/download/game/_DownloadUtils.Game.kt")
text = dl_utils.read_text(encoding="utf-8")
if "RustGame.libraryPath" not in text:
    replace_once(
        dl_utils,
        """fun getLibraryPath(
    original: String,
    baseFolder: String? = null
): String {
    val components = parseLibraryComponents(original)""",
        """fun getLibraryPath(
    original: String,
    baseFolder: String? = null
): String {
    // ZyNova Rust 启动/下载接缝：库路径规则走 Rust 自有实现，
    // 坐标非法/OptiFine 特殊库/Rust 不可用时回退下方原逻辑
    com.movtery.zalithlauncher.bridge.RustGame
        .libraryPath(original, baseFolder)
        ?.let { return it }
    val components = parseLibraryComponents(original)""",
    )
    print("[patch] getLibraryPath 已接入 Rust（启动/下载接缝）")

# 版本解析接缝：语义版本比较优先经 Rust 自有实现，失败回退 vendored
base_dl = find_src("game/version/download/BaseMinecraftDownloader.kt")
text = base_dl.read_text(encoding="utf-8")
if "RustGame.compareSemanticVersion" not in text:
    replace_once(
        base_dl,
        """private fun compareSemanticVersion(a: String, b: String): Int {
    fun parse(version: String): List<Int> {""",
        """private fun compareSemanticVersion(a: String, b: String): Int {
    // ZyNova Rust 版本解析接缝：语义版本比较走 Rust 自有实现，失败回退下方原逻辑
    com.movtery.zalithlauncher.bridge.RustGame
        .compareSemanticVersion(a, b)
        ?.let { return it }
    fun parse(version: String): List<Int> {""",
    )
    print("[patch] compareSemanticVersion 已接入 Rust（版本解析接缝）")

# 启动引擎接缝：LWJGL jar 排序优先经 Rust 自有实现，失败回退 vendored
launch_args = find_src("game/launch/LaunchArgs.kt")
text = launch_args.read_text(encoding="utf-8")
if "RustGame.lwjglJarOrder" not in text:
    replace_once(
        launch_args,
        """    private fun lwjglJarOrder(name: String, versionDir: String, isLwjgl2: Boolean): Int = when (name) {""",
        """    private fun lwjglJarOrder(name: String, versionDir: String, isLwjgl2: Boolean): Int {
        // ZyNova Rust 启动引擎接缝：LWJGL jar 排序走 Rust 自有实现，失败回退下方原逻辑
        com.movtery.zalithlauncher.bridge.RustGame
            .lwjglJarOrder(name, versionDir)
            ?.let { return it }
        return when (name) {""",
    )
    replace_once(
        launch_args,
        """        "lwjgl-lwjglx.jar" -> 3 // 桥接层放最后，仅 LWJGL2 使用
        else -> 2
    }""",
        """            "lwjgl-lwjglx.jar" -> 3 // 桥接层放最后，仅 LWJGL2 使用
            else -> 2
        }
    }""",
    )
    print("[patch] lwjglJarOrder 已接入 Rust（启动引擎接缝）")

# 启动引擎接缝：JRE 主版本解析优先经 Rust 自有实现，失败回退 vendored
runtimes_manager = find_src("game/multirt/RuntimesManager.kt")
text = runtimes_manager.read_text(encoding="utf-8")
if "RustGame.javaMajorVersion" not in text:
    replace_once(
        runtimes_manager,
        """                    val versionParts = javaVersion.split('.')
                    val majorVersion = if (versionParts.first() == "1") {
                        versionParts.getOrNull(1)?.toIntOrNull() ?: 0
                    } else {
                        versionParts.first().toIntOrNull() ?: 0
                    }""",
        """                    // ZyNova Rust 启动引擎接缝：JRE 主版本解析走 Rust，失败回退原逻辑
                    val majorVersion = com.movtery.zalithlauncher.bridge.RustGame
                        .javaMajorVersion(javaVersion)
                        ?: run {
                            val versionParts = javaVersion.split('.')
                            if (versionParts.first() == "1") {
                                versionParts.getOrNull(1)?.toIntOrNull() ?: 0
                            } else {
                                versionParts.first().toIntOrNull() ?: 0
                            }
                        }""",
    )
    print("[patch] javaMajorVersion 已接入 Rust（启动引擎接缝）")

# 启动引擎接缝：启动参数拆分优先经 Rust 自有实现，失败回退 vendored
launch_args = find_src("game/launch/LaunchArgs.kt")
text = launch_args.read_text(encoding="utf-8")
if "RustGame.splitLaunchArgs" not in text:
    replace_once(
        launch_args,
        """    private fun splitAndFilterEmpty(arg: String): Array<String> {
        val list: MutableList<String> = ArrayList()""",
        """    private fun splitAndFilterEmpty(arg: String): Array<String> {
        // ZyNova Rust 启动引擎接缝：参数拆分走 Rust，失败回退原逻辑
        com.movtery.zalithlauncher.bridge.RustGame
            .splitLaunchArgs(arg)
            ?.let { return it }
        val list: MutableList<String> = ArrayList()""",
    )
    print("[patch] splitLaunchArgs 已接入 Rust（启动引擎接缝）")

# 启动引擎接缝第七至九块：module path / Base64 判定 / options 解析优先 Rust
launch_args = find_src("game/launch/LaunchArgs.kt")
text = launch_args.read_text(encoding="utf-8")
if "RustGame.modulePath" not in text:
    replace_once(
        launch_args,
        """    private fun findModulePath(jvmArgs: List<String>): List<File> {
        val values = mutableListOf<String>()""",
        """    private fun findModulePath(jvmArgs: List<String>): List<File> {
        com.movtery.zalithlauncher.bridge.RustGame
            .modulePath(jvmArgs)
            ?.let { paths -> return paths.map(::File) }
        val values = mutableListOf<String>()""",
    )
    print("[patch] modulePath 已接入 Rust（启动引擎接缝）")
text = launch_args.read_text(encoding="utf-8")
if "RustGame.shouldDisableBase64Intrinsics" not in text:
    replace_once(
        launch_args,
        """fun Runtime.shouldDisableBase64Intrinsics(): Boolean {
    val arch = arch ?: return false""",
        """fun Runtime.shouldDisableBase64Intrinsics(): Boolean {
    com.movtery.zalithlauncher.bridge.RustGame
        .shouldDisableBase64Intrinsics(arch, javaVersion, versionString)
        ?.let { return it }
    val arch = arch ?: return false""",
    )
    print("[patch] base64Intrinsics 已接入 Rust（启动引擎接缝）")

mc_options = find_src("game/launch/MCOptions.kt")
text = mc_options.read_text(encoding="utf-8")
if "RustGame.parseMcOptions" not in text:
    replace_once(
        mc_options,
        """            val newMap = optionsFile.readLines()""",
        """            val newMap = com.movtery.zalithlauncher.bridge.RustGame
                .parseMcOptions(optionsFile.readText())
                ?: optionsFile.readLines()""",
    )
    print("[patch] parseMcOptions 已接入 Rust（启动引擎接缝）")

# 启动引擎接缝第十至十二块：module-info 模块名 / ${} 占位符替换 /
# 带引号参数拆分优先 Rust，失败回退 vendored
launch_args = find_src("game/launch/LaunchArgs.kt")
text = launch_args.read_text(encoding="utf-8")
if ".moduleName(bytes)" not in text:
    replace_once(
        launch_args,
        """    private fun readModuleName(bytes: ByteArray): String? = runCatching {
        val buffer = ByteBuffer.wrap(bytes)""",
        """    private fun readModuleName(bytes: ByteArray): String? {
        com.movtery.zalithlauncher.bridge.RustGame
            .moduleName(bytes)
            ?.let { return it }
        return runCatching {
        val buffer = ByteBuffer.wrap(bytes)""",
    )
    replace_once(
        launch_args,
        """        null
    }.getOrNull()

    /**
     * 跳过字段或方法结构""",
        """        null
        }.getOrNull()
    }

    /**
     * 跳过字段或方法结构""",
    )
    print("[patch] moduleName 已接入 Rust（启动引擎接缝）")

string_utils = find_src("utils/string/StringUtils.kt")
text = string_utils.read_text(encoding="utf-8")
if ".insertJSONValueList(args, keyValueMap)" not in text:
    replace_once(
        string_utils,
        """fun insertJSONValueList(args: Array<String>, keyValueMap: Map<String, String>) =
    args.map {""",
        """fun insertJSONValueList(args: Array<String>, keyValueMap: Map<String, String>): Array<String> {
    com.movtery.zalithlauncher.bridge.RustGame
        .insertJSONValueList(args, keyValueMap)
        ?.let { return it }
    return args.map {""",
    )
    replace_once(
        string_utils,
        """    }.toTypedArray()

fun String.splitPreservingQuotes""",
        """    }.toTypedArray()
}

fun String.splitPreservingQuotes""",
    )
    print("[patch] insertJSONValueList 已接入 Rust（启动引擎接缝）")
text = string_utils.read_text(encoding="utf-8")
if ".splitPreservingQuotes(this, delimiter)" not in text:
    replace_once(
        string_utils,
        """fun String.splitPreservingQuotes(delimiter: Char = ' '): List<String> {
    val result = mutableListOf<String>()""",
        """fun String.splitPreservingQuotes(delimiter: Char = ' '): List<String> {
    com.movtery.zalithlauncher.bridge.RustGame
        .splitPreservingQuotes(this, delimiter)
        ?.let { return it }
    val result = mutableListOf<String>()""",
    )
    print("[patch] splitPreservingQuotes 已接入 Rust（启动引擎接缝）")


text = string_utils.read_text(encoding="utf-8")
if ".tokenize(str, vars)" not in text:
    replace_once(string_utils,
        "fun tokenize(str: String, vars: Map<String, String>? = null): List<String> {\n    if (str.isBlank()) return emptyList()",
        "fun tokenize(str: String, vars: Map<String, String>? = null): List<String> {\n    com.movtery.zalithlauncher.bridge.RustGame.tokenize(str, vars)?.let { return it }\n    if (str.isBlank()) return emptyList()")
    print("[patch] tokenize 已接入 Rust")
text = string_utils.read_text(encoding="utf-8")
if ".decodeUnicode(input)" not in text:
    replace_once(string_utils,
        "fun decodeUnicode(input: String): String {\n    val regex",
        "fun decodeUnicode(input: String): String {\n    com.movtery.zalithlauncher.bridge.RustGame.decodeUnicode(input)?.let { return it }\n    val regex")
    print("[patch] decodeUnicode 已接入 Rust")
text = string_utils.read_text(encoding="utf-8")
if ".stripColorCodes(this)" not in text:
    replace_once(string_utils,
        "fun String.stripColorCodes(): String {\n    return replace",
        "fun String.stripColorCodes(): String {\n    com.movtery.zalithlauncher.bridge.RustGame.stripColorCodes(this)?.let { return it }\n    return replace")
    print("[patch] stripColorCodes 已接入 Rust")

# 启动引擎接缝第十六至十八块：extractUntilCharacter / containsChinese /
# LevCalculator.calc 优先 Rust，失败回退 vendored
text = string_utils.read_text(encoding="utf-8")
if ".extractUntilCharacter(this, whatFor, terminator)" not in text:
    replace_once(
        string_utils,
        """fun String.extractUntilCharacter(whatFor: String, terminator: Char): String? {
    var whatForStart = indexOf(whatFor)""",
        """fun String.extractUntilCharacter(whatFor: String, terminator: Char): String? {
    com.movtery.zalithlauncher.bridge.RustGame
        .extractUntilCharacter(this, whatFor, terminator)
        ?.let { return it }
    var whatForStart = indexOf(whatFor)""",
    )
    print("[patch] extractUntilCharacter 已接入 Rust（启动引擎接缝）")
text = string_utils.read_text(encoding="utf-8")
if ".containsChinese(this)" not in text:
    replace_once(
        string_utils,
        """fun String?.containsChinese(): Boolean {
    if (this == null || this.isEmpty()) {""",
        """fun String?.containsChinese(): Boolean {
    com.movtery.zalithlauncher.bridge.RustGame
        .containsChinese(this)
        ?.let { return it }
    if (this == null || this.isEmpty()) {""",
    )
    print("[patch] containsChinese 已接入 Rust（启动引擎接缝）")
text = string_utils.read_text(encoding="utf-8")
if ".levenshtein(a.toString(), b.toString())" not in text:
    replace_once(
        string_utils,
        """        fun calc(a: CharSequence, b: CharSequence): Int {
            if (lev.isEmpty()""",
        """        fun calc(a: CharSequence, b: CharSequence): Int {
            com.movtery.zalithlauncher.bridge.RustGame
                .levenshtein(a.toString(), b.toString())
                ?.let { return it }
            if (lev.isEmpty()""",
    )
    print("[patch] LevCalculator.calc 已接入 Rust（启动引擎接缝）")

# 加载器安装接缝第十九至二十二块：ForgeBuildVersion 解析 / NeoForge 版本
# 解析与 baseUrl / Fabric·Quilt profile 与 Forge 安装器下载 URL 拼装 /
# Forge 安装 token 替换，优先 Rust，失败回退 vendored。
# 下载、解压、安装处理器执行与真机安装仍为 vendored 原逻辑。
forge_build_version = find_src("game/addons/modloader/forgelike/ForgeBuildVersion.kt")
text = forge_build_version.read_text(encoding="utf-8")
if ".forgeBuildVersion(versionString)" not in text:
    replace_once(
        forge_build_version,
        """        fun parse(versionString: String): ForgeBuildVersion {
            val parts = versionString.split('.', '-').mapNotNull { it.toIntOrNull() }""",
        """        fun parse(versionString: String): ForgeBuildVersion {
            com.movtery.zalithlauncher.bridge.RustGame
                .forgeBuildVersion(versionString)
                ?.let { normalized ->
                    val p = normalized.split('.').map { it.toInt() }
                    if (p.size == 4) return ForgeBuildVersion(p[0], p[1], p[2], p[3])
                }
            val parts = versionString.split('.', '-').mapNotNull { it.toIntOrNull() }""",
    )
    print("[patch] ForgeBuildVersion.parse 已接入 Rust（加载器安装接缝）")

neoforge_version = find_src("game/addons/modloader/forgelike/neoforge/NeoForgeVersion.kt")
text = neoforge_version.read_text(encoding="utf-8")
if ".neoForgeVersionInfo(rawVersion" not in text:
    replace_once(
        neoforge_version,
        """    val baseUrl: String
        get() {
            val packageName = if (isLegacyForge) "forge" else "neoforge""",
        """    val baseUrl: String
        get() {
            com.movtery.zalithlauncher.bridge.RustGame
                .neoForgeVersionInfo(rawVersion, isLegacyForge)
                ?.let { return it[3] }
            val packageName = if (isLegacyForge) "forge" else "neoforge""",
    )
    replace_once(
        neoforge_version,
        """private fun parseVersion(rawVersion: String): ForgeBuildVersion {
    return when {""",
        """private fun parseVersion(rawVersion: String): ForgeBuildVersion {
    com.movtery.zalithlauncher.bridge.RustGame
        .neoForgeVersionInfo(rawVersion, false)
        ?.let { return ForgeBuildVersion.parse(it[0]) }
    return when {""",
    )
    replace_once(
        neoforge_version,
        """private fun parseVersionName(rawVersion: String): String {
    return if (rawVersion.contains("1.20.1")) {""",
        """private fun parseVersionName(rawVersion: String): String {
    com.movtery.zalithlauncher.bridge.RustGame
        .neoForgeVersionInfo(rawVersion, false)
        ?.let { return it[1] }
    return if (rawVersion.contains("1.20.1")) {""",
    )
    replace_once(
        neoforge_version,
        """private fun parseInherit(rawVersion: String): String {
    return when {""",
        """private fun parseInherit(rawVersion: String): String {
    com.movtery.zalithlauncher.bridge.RustGame
        .neoForgeVersionInfo(rawVersion, false)
        ?.let { return it[2] }
    return when {""",
    )
    print("[patch] NeoForgeVersion 解析/baseUrl 已接入 Rust（加载器安装接缝）")

fabric_like_version = find_src("game/addons/modloader/fabriclike/FabricLikeVersion.kt")
text = fabric_like_version.read_text(encoding="utf-8")
if ".fabricLikeProfileUrl(loaderUrl, inherit, version)" not in text:
    replace_once(
        fabric_like_version,
        """    val loaderJsonUrl: String =
        "$loaderUrl/${""",
        """    val loaderJsonUrl: String =
        com.movtery.zalithlauncher.bridge.RustGame
            .fabricLikeProfileUrl(loaderUrl, inherit, version)
            ?: "$loaderUrl/${""",
    )
    print("[patch] FabricLike loaderJsonUrl 已接入 Rust（加载器安装接缝）")

forge_versions = find_src("game/addons/modloader/forgelike/forge/ForgeVersions.kt")
text = forge_versions.read_text(encoding="utf-8")
if ".forgeInstallerUrl(" not in text:
    replace_once(
        forge_versions,
        """    fun getDownloadUrl(version: ForgeVersion) =
        "$FORGE_FILE_URL/${version.inherit}-${version.fileVersion}/forge-${version.inherit}-${version.fileVersion}-${version.category}.${version.fileExtension}""",
        """    fun getDownloadUrl(version: ForgeVersion): String =
        com.movtery.zalithlauncher.bridge.RustGame.forgeInstallerUrl(
            FORGE_FILE_URL,
            version.inherit,
            version.fileVersion,
            version.category,
            version.fileExtension
        ) ?: "$FORGE_FILE_URL/${version.inherit}-${version.fileVersion}/forge-${version.inherit}-${version.fileVersion}-${version.category}.${version.fileExtension}""",
    )
    print("[patch] Forge getDownloadUrl 已接入 Rust（加载器安装接缝）")

forge_like_utils = find_src("game/download/game/forge/_ForgeLikeUtils.kt")
text = forge_like_utils.read_text(encoding="utf-8")
if ".forgeReplaceTokens(tokens, value)" not in text:
    replace_once(
        forge_like_utils,
        """private fun replaceTokens(tokens: Map<String, String>, value: String): String {
    val buf = StringBuilder()""",
        """private fun replaceTokens(tokens: Map<String, String>, value: String): String {
    com.movtery.zalithlauncher.bridge.RustGame
        .forgeReplaceTokens(tokens, value)
        ?.let { return it }
    val buf = StringBuilder()""",
    )
    print("[patch] Forge replaceTokens 已接入 Rust（加载器安装接缝）")


# 加载器安装接缝第二十三至二十七块：Forge 分支解析 / 首选文件选择 /
# NeoForge 无效版本判定 / OptiFine 真实版本名 / Forge HTML MD5 提取，
# 优先 Rust，失败回退 vendored。版本列表网络拉取与安装执行仍 vendored。
forge_version = find_src("game/addons/modloader/forgelike/forge/ForgeVersion.kt")
text = forge_version.read_text(encoding="utf-8")
if ".forgeVersionBuild(version, branch, inherit)" not in text:
    replace_once(
        forge_version,
        """private fun parseVersion(version: String, branch: String?, inherit: String): ForgeBuildVersion {
    val specialVersions""",
        """private fun parseVersion(version: String, branch: String?, inherit: String): ForgeBuildVersion {
    com.movtery.zalithlauncher.bridge.RustGame
        .forgeVersionBuild(version, branch, inherit)
        ?.let { return ForgeBuildVersion.parse(it) }
    val specialVersions""",
    )
    print("[patch] ForgeVersion.parseVersion 已接入 Rust（加载器安装接缝）")

text = forge_versions.read_text(encoding="utf-8")
if ".forgePreferredFile(" not in text:
    replace_once(
        forge_versions,
        """    private fun determinePreferredFile(files: List<ForgeVersionToken.ForgeFile>): Pair<String?, String> {
        var hash: String? = null""",
        """    private fun determinePreferredFile(files: List<ForgeVersionToken.ForgeFile>): Pair<String?, String> {
        com.movtery.zalithlauncher.bridge.RustGame
            .forgePreferredFile(files.map { Triple(it.category, it.format, it.hash) })
            ?.let { return it }
        var hash: String? = null""",
    )
    for func, marker, category in (
        ("parseInstaller", "installer.jar", "installer"),
        ("parseUniversal", "universal.zip", "universal"),
        ("parseClient", "client.zip", "client"),
    ):
        replace_once(
            forge_versions,
            f"""    private fun {func}(html: String): Pair<String, String>? {{
        val section = html.substringAfter("{marker}")""",
            f"""    private fun {func}(html: String): Pair<String, String>? {{
        com.movtery.zalithlauncher.bridge.RustGame
            .forgeHtmlMd5(html, "{marker}")
            ?.let {{ return "{category}" to it }}
        val section = html.substringAfter("{marker}")""",
        )
    print("[patch] Forge determinePreferredFile/HTML MD5 已接入 Rust（加载器安装接缝）")

neoforge_maven = find_src(
    "game/addons/modloader/forgelike/neoforge/models/NeoForgeMergeableMaven.kt"
)
text = neoforge_maven.read_text(encoding="utf-8")
if ".neoForgeVersionInvalid(versionId)" not in text:
    replace_once(
        neoforge_maven,
        """    fun isVersionInvalid(versionId: String): Boolean {
        val cantDownload""",
        """    fun isVersionInvalid(versionId: String): Boolean {
        com.movtery.zalithlauncher.bridge.RustGame
            .neoForgeVersionInvalid(versionId)
            ?.let { return it }
        val cantDownload""",
    )
    print("[patch] NeoForge isVersionInvalid 已接入 Rust（加载器安装接缝）")

optifine_version = find_src("game/addons/modloader/optifine/OptiFineVersion.kt")
text = optifine_version.read_text(encoding="utf-8")
if ".optiFineRealVersion(displayName, inherit)" not in text:
    replace_once(
        optifine_version,
        """    val realVersion: String
        get() = displayName.removePrefix(inherit).trim()""",
        """    val realVersion: String
        get() = com.movtery.zalithlauncher.bridge.RustGame
            .optiFineRealVersion(displayName, inherit)
            ?: displayName.removePrefix(inherit).trim()""",
    )
    print("[patch] OptiFine realVersion 已接入 Rust（加载器安装接缝）")

# 加载器安装接缝第二十八至三十二块：Cleanroom 安装器链接 / OptiFine
# 官网与 BMCLAPI 名称解析 / OptiFine adloadx 下载链接提取 / Forge HTML
# 版本元信息，优先 Rust，失败回退 vendored。版本列表网络拉取、日期
# 解析与安装执行仍 vendored。
cleanroom_version = find_src("game/addons/modloader/cleanroom/CleanroomVersion.kt")
text = cleanroom_version.read_text(encoding="utf-8")
if ".cleanroomInstallerUrl(version)" not in text:
    replace_once(
        cleanroom_version,
        """    val installerUrl: String
        get() = "https://hmcl-dev.github.io/metadata/cleanroom/files/cleanroom-$version-installer.jar\"""",
        """    val installerUrl: String
        get() = com.movtery.zalithlauncher.bridge.RustGame
            .cleanroomInstallerUrl(version)
            ?: "https://hmcl-dev.github.io/metadata/cleanroom/files/cleanroom-$version-installer.jar\"""",
    )
    print("[patch] Cleanroom installerUrl 已接入 Rust（加载器安装接缝）")

optifine_versions = find_src("game/addons/modloader/optifine/OptiFineVersions.kt")
text = optifine_versions.read_text(encoding="utf-8")
if ".optiFineOfficialNames(" not in text:
    replace_once(
        optifine_versions,
        """            for (i in names.indices) {
                ensureActive()
""",
        """            for (i in names.indices) {
                ensureActive()

                val rustNames = com.movtery.zalithlauncher.bridge.RustGame
                    .optiFineOfficialNames(jars[i], dates[i], forges[i])
                if (rustNames != null) {
                    versions.add(
                        OptiFineVersion(
                            displayName = rustNames[0]!!,
                            fileName = rustNames[1]!!,
                            version = rustNames[2]!!,
                            inherit = rustNames[3]!!,
                            releaseDate = rustNames[4]!!,
                            forgeVersion = rustNames[5],
                            isPreview = rustNames[6] == "true"
                        )
                    )
                    continue
                }
""",
    )
    replace_once(
        optifine_versions,
        """                tokens.map { token ->
                    val nameDisplay""",
        """                tokens.map { token ->
                    val rustNames = com.movtery.zalithlauncher.bridge.RustGame
                        .optiFineBmclNames(token.mcVersion, token.type, token.patch, token.forge)
                    if (rustNames != null) {
                        return@map OptiFineVersion(
                            displayName = rustNames[0]!!,
                            fileName = token.fileName,
                            version = rustNames[1]!!,
                            inherit = token.mcVersion,
                            releaseDate = "",
                            forgeVersion = rustNames[2],
                            isPreview = rustNames[3] == "true"
                        )
                    }
                    val nameDisplay""",
    )
    replace_once(
        optifine_versions,
        '''            val html = response.safeBodyAsText()

            val match = Regex("""downloadx\\?f=[^"'<>]+""").find(html)''',
        '''            val html = response.safeBodyAsText()

            val rustDownloadUrl = com.movtery.zalithlauncher.bridge.RustGame
                .optiFineDownloadUrl(html)
            if (rustDownloadUrl != null) return@withContext rustDownloadUrl
            val match = Regex("""downloadx\\?f=[^"'<>]+""").find(html)''',
    )
    print("[patch] OptiFine 名称解析/下载链接已接入 Rust（加载器安装接缝）")

text = forge_versions.read_text(encoding="utf-8")
if ".forgeHtmlVersionMeta(html)" not in text:
    replace_once(
        forge_versions,
        r'''            val name = Regex("""(?<=\D)\d+(\.\d+)+""").find(html)?.value ?: return null
            //                      <i class="promo-latest  fa" aria-hidden="true"></i>     <i class="promo-recommended  fa" aria-hidden="true"></i>
            val isRecommended = html.contains("promo-latest  fa" /* 最新推荐标签 */) || html.contains("promo-recommended  fa" /* 推荐标签 */)
            val branch = Regex("""(?<=-$name-)[^-"]+(?=-[a-z]+\.[a-z]{3})""").find(html)?.value
            val timeStr = Regex("""(?<="download-time" title=")[^"]+""").find(html)?.value ?: return null''',
        r'''            val rustMeta = com.movtery.zalithlauncher.bridge.RustGame
                .forgeHtmlVersionMeta(html)
            val name = rustMeta?.get(0)
                ?: Regex("""(?<=\D)\d+(\.\d+)+""").find(html)?.value ?: return null
            //                      <i class="promo-latest  fa" aria-hidden="true"></i>     <i class="promo-recommended  fa" aria-hidden="true"></i>
            val isRecommended = rustMeta?.let { it[3] == "true" }
                ?: (html.contains("promo-latest  fa" /* 最新推荐标签 */) || html.contains("promo-recommended  fa" /* 推荐标签 */))
            val branch = if (rustMeta != null) rustMeta[1]
                else Regex("""(?<=-$name-)[^-"]+(?=-[a-z]+\.[a-z]{3})""").find(html)?.value
            val timeStr = rustMeta?.get(2)
                ?: Regex("""(?<="download-time" title=")[^"]+""").find(html)?.value ?: return null''',
    )
    print("[patch] Forge HTML 版本元信息已接入 Rust（加载器安装接缝）")

# M5 账号/资源 Rust 化：注入 RustAccount.kt / RustResource.kt；
# 账号保存时镜像进 Rust 账号仓（离线账号按用户名同步，失败不影响上游流程）
for bridge_name in ("RustAccount.kt", "RustResource.kt"):
    shutil.copyfile(
        repo / "android" / "bridge" / bridge_name,
        java_root / "bridge" / bridge_name,
    )

accounts_mgr = find_src("game/account/AccountsManager.kt")
text = accounts_mgr.read_text(encoding="utf-8")
if "RustAccount" not in text:
    replace_once(
        accounts_mgr,
        """            accountDao.saveAccount(stored)
            Logger.info(TAG, "Saved account: ${account.username}")""",
        """            accountDao.saveAccount(stored)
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
zlapp = find_src('ZLApplication.kt')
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
url_mgr = find_src('path/UrlManager.kt')
text = url_mgr.read_text(encoding="utf-8")
old_url = 'const val URL_PROJECT: String = "https://github.com/zzy89216-gif/ZyNova"'
new_url = 'const val URL_PROJECT: String = "https://github.com/zzy89216-gif/zynova-Rust"'
if old_url in text:
    text = text.replace(old_url, new_url, 1)
    url_mgr.write_text(text, encoding="utf-8")

# 公有游戏目录改名，避免与上游原版 App 的 /storage/emulated/0/ZyNova 冲突
path_mgr = find_src('path/PathManager.kt')
text = path_mgr.read_text(encoding="utf-8")
old_dir = 'const val PUBLIC_GAME_DIR_NAME = "ZyNova"'
new_dir = 'const val PUBLIC_GAME_DIR_NAME = "ZyNovaRust"'
if old_dir in text:
    text = text.replace(old_dir, new_dir, 1)
    path_mgr.write_text(text, encoding="utf-8")

# 地区门跳过（本项目不做地区封锁）；初始条款三页与年龄验证一并跳过：
# 本项目不需要走开头的条款和年龄验证，启动直达主页（许可证见关于页）。
main_activity = find_src('ui/activities/MainActivity.kt')
text = main_activity.read_text(encoding="utf-8")
if "if (!com.movtery.zalithlauncher.onboarding.RegionGate.isAllowed()) {" not in text:
    raise SystemExit("[patch] 未找到 RegionGate 锚点，无法跳过地区门")
text = text.replace(
    "if (!com.movtery.zalithlauncher.onboarding.RegionGate.isAllowed()) {",
    "if (false) { // ZyNova Rust：跳过地区门",
    1,
)
if "mutableStateOf(!OnboardingState.needsOnboarding())" not in text:
    raise SystemExit("[patch] 未找到 onboarding 入口锚点（needsOnboarding），无法跳过初始条款/年龄验证")
# 移除数据迁移页：本项目是新项目，无上游老用户数据要迁，启动直达主页
# （上游 needsMigration 在私有目录有残留时每次启动都弹迁移完成页）
if "GameDirMigration.needsMigration()" in text:
    text = text.replace(
        "mutableStateOf(com.movtery.zalithlauncher.path.GameDirMigration.needsMigration())",
        "mutableStateOf(false) // ZyNova Rust：移除迁移页，启动直达主页",
        1,
    )
# 跳过初始条款三页与年龄验证：onboardingDone 恒为 true
text = text.replace(
    "mutableStateOf(!OnboardingState.needsOnboarding())",
    "mutableStateOf(true) // ZyNova Rust：不走初始条款与年龄验证，启动直达主页",
    1,
)
main_activity.write_text(text, encoding="utf-8")
print("[patch] 已跳过地区门、初始条款三页、年龄验证并移除数据迁移页")
# onboardingIsMinor 默认 true 会误拦中国区用户（跳过年龄验证后无人写入）：默认改 false
all_settings = find_src("setting/AllSettings.kt")
_s = all_settings.read_text(encoding="utf-8")
_s2 = _s.replace('boolSetting("onboardingIsMinor", true)', 'boolSetting("onboardingIsMinor", false)')
if _s2 == _s and 'boolSetting("onboardingIsMinor", false)' not in _s:
    raise SystemExit("[patch] onboardingIsMinor 锚点缺失")
all_settings.write_text(_s2, encoding="utf-8")
# 公告/插件工坊全部通道改指本仓库，不拉上游源。
# 上游每条链有多个镜像（镜像站 / GitHub Pages / jsDelivr / raw / API 兜底），
# 只改 raw 一条会让应用优先拉到原版公告与原版插件索引，必须整链替换；
# 本仓库对应文件：announcement.json、plugins/index.json（根目录供
# jsDelivr/raw/API，website/ 下副本供 GitHub Pages，两处须同步修改）。
_channel_replacements = [
    ("announcement/AnnouncementManager.kt", [
        ("https://zynova-launcher.pages.dev/announcement.json",
         "https://zzy89216-gif.github.io/zynova-Rust/announcement.json"),
        ("https://zzy89216-gif.github.io/ZyNova/announcement.json",
         "https://cdn.jsdelivr.net/gh/zzy89216-gif/zynova-Rust@main/announcement.json"),
        ("https://cdn.jsdelivr.net/gh/zzy89216-gif/ZyNova@main/announcement.json",
         "https://raw.githubusercontent.com/zzy89216-gif/zynova-Rust/main/announcement.json"),
        ("https://raw.githubusercontent.com/zzy89216-gif/ZyNova/main/announcement.json",
         "https://cdn.jsdelivr.net/gh/zzy89216-gif/zynova-Rust@main/website/announcement.json"),
        ("https://api.github.com/repos/zzy89216-gif/ZyNova/contents/announcement.json?ref=main",
         "https://api.github.com/repos/zzy89216-gif/zynova-Rust/contents/announcement.json?ref=main"),
    ]),
    ("plugin/PluginWorkshop.kt", [
        ("https://zynova-launcher.pages.dev/plugins/index.json",
         "https://zzy89216-gif.github.io/zynova-Rust/plugins/index.json"),
        ("https://zzy89216-gif.github.io/ZyNova/plugins/index.json",
         "https://cdn.jsdelivr.net/gh/zzy89216-gif/zynova-Rust@main/plugins/index.json"),
        ("https://cdn.jsdelivr.net/gh/zzy89216-gif/ZyNova@main/plugins/index.json",
         "https://raw.githubusercontent.com/zzy89216-gif/zynova-Rust/main/plugins/index.json"),
        ("https://raw.githubusercontent.com/zzy89216-gif/ZyNova/main/plugins/index.json",
         "https://cdn.jsdelivr.net/gh/zzy89216-gif/zynova-Rust@main/website/plugins/index.json"),
        ("https://api.github.com/repos/zzy89216-gif/ZyNova/contents/$LISTINGS_DIR?ref=main",
         "https://api.github.com/repos/zzy89216-gif/zynova-Rust/contents/$LISTINGS_DIR?ref=main"),
    ]),
]
# 顺序替换会让后一条的新地址与前一条的旧地址撞名（jsDelivr/raw 链式），
# 先全部换成占位符再落新地址，避免二次命中把链改乱。
for _rel, _pairs in _channel_replacements:
    _f = find_src(_rel); _x = _f.read_text(encoding="utf-8")
    for _i, (_old, _new) in enumerate(_pairs):
        if _old in _x:
            _x = _x.replace(_old, f"@@ZYRUST_CHANNEL_{_i}@@")
        elif _new not in _x:
            raise SystemExit(f"[patch] {_rel} 通道锚点缺失: {_old}")
    for _i, (_old, _new) in enumerate(_pairs):
        _x = _x.replace(f"@@ZYRUST_CHANNEL_{_i}@@", _new)
    # 守门：通道文件里不许再留任何指向上游原版的地址，下次同步漏改直接报错
    for _bad in ("zynova-launcher.pages.dev", "github.io/ZyNova",
                 "gh/zzy89216-gif/ZyNova@", "zzy89216-gif/ZyNova/main",
                 "repos/zzy89216-gif/ZyNova/"):
        if _bad in _x:
            raise SystemExit(f"[patch] {_rel} 仍残留上游通道地址: {_bad}")
    _f.write_text(_x, encoding="utf-8")
print("[patch] onboardingIsMinor 默认已改 false，公告/工坊全部通道已改指本仓库")

# ---- 4.6) 品牌字样对齐 ZyNova Rust（上游 UI 文案批量替换）----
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

# 更新检查必须查本项目 Release，不能查上游原版（否则会提示装原版）；
# latest 与含 prerelease 的列表两条都要改，只改 latest 会在当前版本
# 高于最新正式版时去原版仓库查列表、把原版更新推给本应用用户。
replace_once(
    url_mgr,
    'const val URL_ZY_NOVA_RELEASE_LATEST: String = "https://api.github.com/repos/zzy89216-gif/ZyNova/releases/latest"',
    'const val URL_ZY_NOVA_RELEASE_LATEST: String = "https://api.github.com/repos/zzy89216-gif/zynova-Rust/releases/latest"',
)
replace_once(
    url_mgr,
    'const val URL_ZY_NOVA_RELEASES_LIST: String = "https://api.github.com/repos/zzy89216-gif/ZyNova/releases?per_page=30"',
    'const val URL_ZY_NOVA_RELEASES_LIST: String = "https://api.github.com/repos/zzy89216-gif/zynova-Rust/releases?per_page=30"',
)
# 守门：UrlManager 不许再留指向上游原版仓库的地址（URL_PROJECT 已在
# 4.5 改指本仓库，许可证/声明/Release 页都由它派生）
if "zzy89216-gif/ZyNova" in url_mgr.read_text(encoding="utf-8"):
    raise SystemExit("[patch] UrlManager 仍残留上游原版仓库地址")

pass  # java_root 已在三棵树定义处设定

# Kotlin 可见文案 / UA / 日志中的原版品牌逐处对齐
brand_replacements = [
    ("viewmodel/AIChatViewModel.kt", "你是 ZyNova 启动器内置的 AI 助手", "你是 ZyNova Rust 启动器内置的 AI 助手"),
    ("ai/audit/AIAuditLog.kt", "ZyNova AI Agent 写操作审计日志", "ZyNova Rust AI Agent 写操作审计日志"),
    ("game/link/hongshi/HongshiNodes.kt", '"ZyNova-Launcher-Hongshi"', '"ZyNovaRust-Hongshi"'),
    ("utils/security/IntegrityHooks.kt", '"User-Agent", "ZyNova"', '"User-Agent", "ZyNovaRust"'),
    ("setting/SettingDescriptions.kt", "用默认名 ZyNova", "用默认名 ZyNova Rust"),
    ("ui/activities/PiracyWarningActivity.kt", '"https://github.com/zzy89216-gif/ZyNova"', '"https://github.com/zzy89216-gif/zynova-Rust"'),
    ("ui/activities/PiracyWarningActivity.kt", '"github.com/zzy89216-gif/zynova"', '"github.com/zzy89216-gif/zynova-Rust"'),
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
upgrade_vm = find_src("viewmodel/LauncherUpgradeViewModel.kt")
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

# ---- 4.7) 许可证 GPL-3.0 + 第7条 a-f 附加条款注入应用内 ----
# 两处界面：①关于页「开源与合规」板块 ②许可证全文页（raw 资源）。
# ③初始条款三页与年龄验证不走（MainActivity 补丁已跳过）。
# 所有锚点缺失一律报错，不静默跳过。

# ③ 初始条款三页与年龄验证：本项目不走开头条款/年龄验证（见 MainActivity 补丁，
#    onboardingDone 恒为 true，启动直达主页）；许可证在关于页可查（①②）。

# ② 许可证全文页：raw 资源直接取仓库 LICENSE（附加条款 + GPL-3.0 原文），
#    与仓库文件单一事实源，永不漂移
license_src = repo / "LICENSE"
if not license_src.is_file():
    raise SystemExit("[patch] 仓库根目录 LICENSE 不存在，无法注入应用内许可证全文")
shutil.copyfile(license_src, res_root / "raw" / "gpl_license.txt")
print("[patch] 应用内许可证全文已注入 res/raw/gpl_license.txt（源自仓库 LICENSE）")

# ① 关于页「开源与合规」板块文案（values / 简体 / 繁体三处字符串资源）
about_string_replacements = [
    (
        "values/strings.xml",
        '<string name="about_compliance_summary">This app is open source under GPL-3.0. Bundled third-party components keep their own licences — every one of them is listed below.</string>',
        '<string name="about_compliance_summary">This app is distributed under GPL-3.0 with Section 7(a)-(f) Additional Terms: everyone may use it under GPL-3.0 with Section 7(a)-(f) Additional Terms (warranty/liability, legal notices, origin marking, name publicity, trademarks, indemnification). A third-party modified version must not include "zynovalauncher" or "ZNL" or any confusingly similar name, and must prominently state on its start page or main interface that it is an unofficial modified version of ZyNova. Official releases published by the ZyNova maintainer are not unofficial modified versions. Bundled upstream/third-party components keep their own licences — every one of them is listed below.</string>',
    ),
    (
        "values/strings.xml",
        '<string name="about_compliance_license_text">GPL-3.0 text</string>',
        '<string name="about_compliance_license_text">GPL-3.0 第7条 a-f text</string>',
    ),
    (
        "values/strings.xml",
        '<string name="about_launcher_unofficial_notice">ZyNova Rust is an unofficial modified version of ZalithLauncher2, independently maintained by zzy, and is not an official release.</string>',
        '<string name="about_launcher_unofficial_notice">ZyNova Rust is the official Rust edition of ZyNova, maintained by zzy, the ZyNova maintainer. Relative to ZalithLauncher2 it is an unofficial derivative and not an official ZalithLauncher2 release.</string>',
    ),
    (
        "values-zh-rCN/strings.xml",
        '<string name="about_compliance_summary">本应用是开源软件，按 GPL-3.0 分发；随包内置的第三方组件各自适用其许可证，下面逐项可查。</string>',
        '<string name="about_compliance_summary">本应用按 GPL-3.0 + 第7条 a-f 附加条款分发：任何人均可按 GPL-3.0 + 第7条 a-f 附加条款使用。第三方修改版本不得在名称中包含“zynovalauncher”或缩写“ZNL”及相近混淆名称，必须在启动页或主界面明显标注“是zynova非官方修改版”；由 ZyNova 官方维护者发布的官方版不属于非官方修改版。随包内置的上游/第三方组件各自适用其原许可证，下面逐项可查。</string>',
    ),
    (
        "values-zh-rCN/strings.xml",
        '<string name="about_compliance_license_text">GPL-3.0 全文</string>',
        '<string name="about_compliance_license_text">GPL-3.0 第7条 a-f 全文</string>',
    ),
    (
        "values-zh-rCN/strings.xml",
        '<string name="about_launcher_unofficial_notice">ZyNova Rust 是 ZalithLauncher2 的非官方修改版本，由 zzy 独立维护，并非官方发布。</string>',
        '<string name="about_launcher_unofficial_notice">ZyNova Rust 是 ZyNova 官方 Rust 版，由 ZyNova 官方维护者 zzy 维护；相对 ZalithLauncher2 为非官方衍生，并非 ZalithLauncher2 官方发布。</string>',
    ),
    (
        "values-zh-rTW/strings.xml",
        '<string name="about_compliance_summary">本應用是開源軟體，按 GPL-3.0 分發；隨包內建的第三方元件各自適用其許可證，下面逐項可查。</string>',
        '<string name="about_compliance_summary">本應用按 GPL-3.0 + 第7条 a-f 附加条款分發：任何人均可按 GPL-3.0 + 第7条 a-f 附加条款使用。第三方修改版本不得在名稱中包含「zynovalauncher」或縮寫「ZNL」及相近混淆名稱，必須在啟動頁或主介面明顯標註「是zynova非官方修改版」；由 ZyNova 官方維護者發布的官方版不屬於非官方修改版。隨包內建的上游/第三方元件各自適用其原許可證，下面逐項可查。</string>',
    ),
    (
        "values-zh-rTW/strings.xml",
        '<string name="about_compliance_license_text">GPL-3.0 全文</string>',
        '<string name="about_compliance_license_text">GPL-3.0 第7条 a-f 全文</string>',
    ),
    (
        "values-zh-rTW/strings.xml",
        '<string name="about_launcher_unofficial_notice">ZyNova Rust 是 ZalithLauncher2 的非官方修改版本，由 zzy 獨立維護，並非官方釋出。</string>',
        '<string name="about_launcher_unofficial_notice">ZyNova Rust 是 ZyNova 官方 Rust 版，由 ZyNova 官方維護者 zzy 維護；相對 ZalithLauncher2 為非官方衍生，並非 ZalithLauncher2 官方釋出。</string>',
    ),
]
for rel, old, new in about_string_replacements:
    _path = res_root / rel; _text = _path.read_text(encoding="utf-8")
    if old in _text:
        _path.write_text(_text.replace(old, new, 1), encoding="utf-8")
    else:
        _name = re.search(r'name="([^"]+)"', old).group(1)
        _text2, _n = re.subn(r'<string name="' + _name + r'">.*?</string>', new.replace("\\", "\\\\"), _text, count=1)
        if _n == 0: raise SystemExit(f"[patch] 未找到字符串资源 {_name} in {rel}")
        _path.write_text(_text2, encoding="utf-8")
print("[patch] 关于页合规板块文案已更新为 GPL-3.0 第7条 a-f（英/简/繁）")

# ①-b 关于页许可证按钮改为打开应用内全文页（离线可读完整附加条款 + GPL 原文），
#     不再只跳浏览器链接
about_screen = find_src("ui/screens/content/settings/AboutInfoScreen.kt")
_about = about_screen.read_text(encoding="utf-8")
if "Button(onClick = { openLink(URL_ZY_NOVA_LICENSE) }) {" in _about:
    about_screen.write_text(_about.replace("Button(onClick = { openLink(URL_ZY_NOVA_LICENSE) }) {", "Button(onClick = { openLicense(R.raw.gpl_license) }) { // ZyNova Rust：应用内 GPL-3.0 第7条 a-f 全文", 1), encoding="utf-8")
else:
    print("[patch] 警告：关于页许可证按钮锚点已变化，跳过（许可证全文已注入 raw）")
# 第三方声明按钮指向本仓库实际存在的致谢文档（上游 THIRD_PARTY_NOTICES.md 不在本仓库）
replace_once(
    url_mgr,
    'const val URL_ZY_NOVA_NOTICES: String = "$URL_PROJECT/blob/main/meta/THIRD_PARTY_NOTICES.md"',
    'const val URL_ZY_NOVA_NOTICES: String = "$URL_PROJECT/blob/main/docs/CREDITS.md"',
)
print("[patch] 关于页许可证按钮已改为应用内 GPL-3.0 第7条 a-f 全文页")

# ②-b 依赖库列表首项加入本应用自身条目，许可证页可从列表直达全文
libraries = find_src("library/_Libraries.kt")
replace_once(
    libraries,
    "val libraryData = listOf(\n",
    "val libraryData = listOf(\n"
    '    LibraryInfo("ZyNova Rust（本应用）", "Copyright © 2026 ZyNova contributors", '
    'License("GPL-3.0 with Section 7(a)-(f) Additional Terms", R.raw.gpl_license), '
    '"https://github.com/zzy89216-gif/zynova-Rust"),\n',
)
print("[patch] 依赖库列表已加入本应用 GPL-3.0 第7条 a-f 条目")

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


# ---- 6) Discord 游戏状态（实验性）----
# 与原版 ZyNova 同一套：官方 Social SDK 安卓免认证 Rich Presence，
# 显示 Playing ZyNova Launcher + Minecraft 版本 + 时长，按钮跳官网与
# GitHub；服务器地址默认不显示。SDK 本体不进仓库，CI 注入
# libs/discord_partner_sdk.aar，未注入时功能自动关闭、构建照常。
# vendored 同步到含本功能的原版后，本节锚点若已存在则跳过对应注入。
discord_src = repo / "android" / "discord"
discord_dst = java_root / "discord"
discord_dst.mkdir(parents=True, exist_ok=True)
shutil.copyfile(discord_src / "DiscordPresence.kt", discord_dst / "DiscordPresence.kt")
shutil.copyfile(discord_src / "discord_bridge.cpp", module / "src" / "main" / "jni" / "discord_bridge.cpp")
for src_name, res_dir in [
    ("strings_discord_zh.xml", "values-zh-rCN"),
    ("strings_discord_en.xml", "values"),
    ("strings_discord_ja.xml", "values-ja"),
]:
    dst = module / "src" / "main" / "res" / res_dir / "strings_discord.xml"
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(discord_src / src_name, dst)

all_settings = find_src("setting/AllSettings.kt")
if "discordPresenceEnabled" not in all_settings.read_text(encoding="utf-8"):
    replace_once(
        all_settings,
        '    val showFPS = boolSetting("showFPS", true)',
        "    /** Discord 游戏状态（实验性）：默认开，可关；没装 Discord 自动跳过。 */\n"
        '    val discordPresenceEnabled = boolSetting("discordPresenceEnabled", true)\n\n'
        "    /** Discord 状态里是否显示服务器地址。默认关，保护隐私。 */\n"
        '    val discordPresenceShowServer = boolSetting("discordPresenceShowServer", false)\n\n'
        '    val showFPS = boolSetting("showFPS", true)',
    )

settings_screen = find_src("ui/screens/content/settings/LauncherSettingsScreen.kt")
if "discordPresenceEnabled" not in settings_screen.read_text(encoding="utf-8"):
    replace_once(
        settings_screen,
        "            //启动器背景设置板块",
        """            //Discord 游戏状态（实验性）
            AnimatedItem(scope) { yOffset ->
                SettingsCardColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .offset { IntOffset(x = 0, y = yOffset.roundToPx()) }
                ) {
                    SwitchSettingsCard(
                        modifier = Modifier.fillMaxWidth(),
                        position = CardPosition.Top,
                        unit = AllSettings.discordPresenceEnabled,
                        title = stringResource(R.string.settings_discord_presence_title),
                        summary = stringResource(R.string.settings_discord_presence_summary),
                    )

                    SwitchSettingsCard(
                        modifier = Modifier.fillMaxWidth(),
                        position = CardPosition.Bottom,
                        unit = AllSettings.discordPresenceShowServer,
                        title = stringResource(R.string.settings_discord_presence_server_title),
                        summary = stringResource(R.string.settings_discord_presence_server_summary),
                    )
                }
            }

            //启动器背景设置板块""",
    )

vm_activity = find_src("ui/activities/VMActivity.kt")
vm_text = vm_activity.read_text(encoding="utf-8")
if "DiscordPresence" not in vm_text:
    replace_once(
        vm_activity,
        "import com.movtery.zalithlauncher.coroutine.DataBridge",
        "import com.movtery.zalithlauncher.coroutine.DataBridge\n"
        "import com.movtery.zalithlauncher.discord.DiscordPresence",
    )
    replace_once(
        vm_activity,
        """        if (!sessionReady) {
            finish()
            return
        }
""",
        """        if (!sessionReady) {
            finish()
            return
        }

        //Discord 游戏状态（实验性）：失败/没装 Discord 都安静跳过，不影响启动
        if (intent.getBooleanExtra(INTENT_RUN_GAME, false)) {
            val config = runCatching {
                intent.extras?.getParcelableSafely(INTENT_GAME_CONFIG, LaunchConfig::class.java)
            }.getOrNull()
            DiscordPresence.startGame(
                activity = this,
                minecraftVersion = config?.version?.getMinecraftVersionOrNull(),
                serverIp = config?.version?.getServerIp()
            )
        }
""",
    )
    replace_once(
        vm_activity,
        """    override fun onDestroy() {
        //先停心跳再清标记""",
        """    override fun onDestroy() {
        //退出游戏回发呆状态（不要 stop 清状态：onDestroy 在 MainActivity.onResume
        //之后执行，清掉会把刚要挂的发呆状态一起抹掉；关应用由 MainActivity 清）
        DiscordPresence.backToIdle()
        //先停心跳再清标记""",
    )

# vendored 已含旧版注入时迁移调用名（start -> startGame、stop -> backToIdle）
vm_text = vm_activity.read_text(encoding="utf-8")
if "DiscordPresence.start(" in vm_text:
    vm_text = vm_text.replace("DiscordPresence.start(\n                context = this,",
                        "DiscordPresence.startGame(\n                activity = this,")
    vm_activity.write_text(vm_text, encoding="utf-8")
vm_text = vm_activity.read_text(encoding="utf-8")
if "DiscordPresence.stop()" in vm_text:
    vm_activity.write_text(
        vm_text.replace("DiscordPresence.stop()", "DiscordPresence.backToIdle()"),
        encoding="utf-8")

# 主界面发呆状态：MainActivity onResume 挂、关应用清
main_activity = find_src("ui/activities/MainActivity.kt")
main_text = main_activity.read_text(encoding="utf-8")
if "DiscordPresence" not in main_text:
    replace_once(
        main_activity,
        "import com.movtery.zalithlauncher.coroutine.Task\n",
        "import com.movtery.zalithlauncher.coroutine.Task\n"
        "import com.movtery.zalithlauncher.discord.DiscordPresence\n",
    )
    replace_once(
        main_activity,
        """    override fun onResume() {
        super.onResume()
        ControlManager.checkDefaultAndRefresh(this@MainActivity)""",
        """    override fun onResume() {
        super.onResume()
        //Discord 状态（实验性）：主界面/其他界面显示「正在 ZyNova Launcher 发呆」
        DiscordPresence.startIdle(this)
        ControlManager.checkDefaultAndRefresh(this@MainActivity)""",
    )
    replace_once(
        main_activity,
        """    override fun onDestroy() {
        //注销自己注册的插件代办处理器""",
        """    override fun onDestroy() {
        if (isFinishing) DiscordPresence.stop()
        //注销自己注册的插件代办处理器""",
    )

manifest_text = manifest.read_text(encoding="utf-8")
if "com.discord" not in manifest_text:
    replace_once(
        manifest,
        '<package android:name="net.kdt.pojavlaunch.ffmpeg"/>',
        '<package android:name="net.kdt.pojavlaunch.ffmpeg"/>\n'
        "        <!-- Discord 游戏状态：检测 Discord 是否已安装 -->\n"
        '        <package android:name="com.discord"/>',
    )

build_text = build.read_text(encoding="utf-8")
if "DISCORD_SDK_AVAILABLE" not in build_text:
    replace_once(
        build,
        """    externalNativeBuild {
        ndkBuild {
            path = file("src/main/jni/Android.mk")
        }
    }""",
        """    //Discord Social SDK（实验性游戏状态）：SDK 本体不进仓库，
    //官方构建由 CI 注入 libs/discord_partner_sdk.aar；没有时功能自动关闭。
    val discordSdkAar = file("libs/discord_partner_sdk.aar")
    val discordSdkAvailable = discordSdkAar.isFile
    defaultConfig {
        buildConfigField("boolean", "DISCORD_SDK_AVAILABLE", discordSdkAvailable.toString())
    }

    externalNativeBuild {
        ndkBuild {
            path = file("src/main/jni/Android.mk")
        }
    }""",
    )

android_mk = module / "src" / "main" / "jni" / "Android.mk"
mk_text = android_mk.read_text(encoding="utf-8")
if "zynova_discord" not in mk_text:
    android_mk.write_text(mk_text + """
# Discord 游戏状态原生桥（实验性）：仅官方构建注入 SDK 时编译。
ifneq ($(wildcard $(HERE_PATH)/../../../libs/discord_partner_sdk.aar),)
$(call import-module,prefab/discord_partner_sdk)
LOCAL_PATH := $(HERE_PATH)
include $(CLEAR_VARS)
LOCAL_MODULE := zynova_discord
LOCAL_SRC_FILES := discord_bridge.cpp
LOCAL_LDLIBS := -llog
LOCAL_SHARED_LIBRARIES := discord_partner_sdk
LOCAL_CPPFLAGS += -std=c++17 -fexceptions
include $(BUILD_SHARED_LIBRARY)
endif
""", encoding="utf-8")

proguard = module / "proguard-rules.pro"
pg_text = proguard.read_text(encoding="utf-8")
if "zalithlauncher.discord" not in pg_text:
    proguard.write_text(pg_text + "\n# Discord 游戏状态 JNI 桥\n-keep class com.movtery.zalithlauncher.discord.** { *; }\n", encoding="utf-8")

print("[patch] Discord 游戏状态（实验性）已注入")
