// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! ZyNova Rust 的 Android 入口。
//!
//! 由 cargo-apk 打包为 APK（NativeActivity）。启动顺序：
//! 1. 取出 JVM 与 Activity 引用，注册平台桥（路径 / SAF / 通知）；
//! 2. 初始化 Slint 安卓后端；
//! 3. 进入应用主流程（与桌面共用 zynova_app::run）。

#[cfg(target_os = "android")]
use slint::android::android_activity::AndroidApp;

/// Android 入口（NativeActivity 会自动调用）。
#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: AndroidApp) {
    // panic 钩子：panic 信息写 logcat（此时 tracing 还没初始化）。
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        eprintln!("ZYNOVA-RUST PANIC: {info}");
        default_hook(info);
    }));

    // 1) 在 Slint 接管前先取出 JVM / Activity，注册平台桥。
    // android-activity 0.6 通过裸指针暴露（两者都是 JNI 全局引用，不能 Drop）：
    //   vm_as_ptr -> JavaVM，activity_as_ptr -> Activity。
    let Some(vm) = (unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }).ok() else {
        eprintln!("ZYNOVA-RUST: 无法获取 JVM");
        return;
    };
    let activity_obj = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr().cast()) };
    let Ok(mut env) = vm.attach_current_thread_permanently() else {
        eprintln!("ZYNOVA-RUST: 无法附着 JVM 线程");
        return;
    };
    let Ok(activity_ref) = env.new_global_ref(&activity_obj) else {
        eprintln!("ZYNOVA-RUST: 无法创建 Activity 全局引用");
        return;
    };
    zynova_platform::android::register(vm, activity_ref);

    // 应用私有目录 → Paths；有「所有文件访问」权限时游戏根目录走公共存储
    // /storage/emulated/0/ZyNovaRust（本项目独立目录，不与上游共用文件夹）。
    let base = match zynova_platform::current().app_base_dir() {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("ZYNOVA-RUST: 获取应用目录失败（走默认路径）: {e}");
            None
        }
    };
    if let Err(e) = zynova_app::init_paths(base) {
        eprintln!("ZYNOVA-RUST: 初始化应用目录失败: {e}");
        return;
    }
    // 首次启动引导授予「所有文件访问」权限（写入公共游戏目录需要）
    let _ = zynova_platform::current().ensure_external_storage();

    // 2) Slint 安卓后端
    if let Err(e) = slint::android::init(app) {
        eprintln!("ZYNOVA-RUST: Slint Android 初始化失败: {e}");
        return;
    }

    // 3) 进入应用主流程
    zynova_app::run();
}

// ============================================================================
// Rust 底层服务 JNI 导出（架构反转 v0.2.0：上游 UI 直接调用 Rust 核心）
// ============================================================================

use std::sync::OnceLock;

static APP_JVM: OnceLock<jni::JavaVM> = OnceLock::new();

/// M2：键值配置存储（上游设置单元经 JNI 读写，逐步接管 MMKV）。
static CONFIG_KV: OnceLock<zynova_config::KvStore> = OnceLock::new();

/// 上游应用启动时调用：保存 JVM，初始化底层目录（App 私有目录）。
#[no_mangle]
pub extern "system" fn Java_com_movtery_zalithlauncher_bridge_RustCore_nativeInit(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    context: jni::objects::JObject,
) -> jni::sys::jboolean {
    let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        jni_init_common(&mut env, &context)
    }))
    .unwrap_or(false);
    if ok {
        1
    } else {
        0
    }
}

fn jni_init_common(env: &mut jni::JNIEnv, context: &jni::objects::JObject) -> bool {
    // 保存 JVM（后续任意线程可 attach）
    let vm = match env.get_java_vm() {
        Ok(vm) => vm,
        Err(e) => {
            eprintln!("ZYNOVA-RUST: get_java_vm 失败: {e:?}");
            return false;
        }
    };
    let _ = APP_JVM.set(vm);

    // 取 App 私有目录作为 Rust 底层根目录（filesDir/files）
    let files_dir = (|| -> Option<String> {
        let f = env
            .call_method(context, "getFilesDir", "()Ljava/io/File;", &[])
            .ok()?
            .l()
            .ok()?;
        let s = env
            .call_method(&f, "getAbsolutePath", "()Ljava/lang/String;", &[])
            .ok()?
            .l()
            .ok()?;
        let jstr: jni::objects::JString = s.into();
        env.get_string(&jstr).ok().map(|x| x.to_string_lossy().into_owned())
    })()
    .unwrap_or_default();

    if files_dir.is_empty() {
        eprintln!("ZYNOVA-RUST: 无法确定应用目录");
        return false;
    }

    // 初始化 Rust 路径体系（幂等：已初始化则复用）
    if zynova_core::Paths::global().is_none() {
        if let Err(e) = zynova_core::Paths::init(Some(std::path::PathBuf::from(files_dir))) {
            eprintln!("ZYNOVA-RUST: Paths 初始化失败: {e}");
            return false;
        }
    }
    // M2：初始化键值配置存储（App 私有目录 config/kv.toml）
    if CONFIG_KV.get().is_none() {
        if let Some(paths) = zynova_core::Paths::global() {
            let kv_path = paths.config_dir().join("kv.toml");
            match zynova_config::KvStore::load_or_create(&kv_path) {
                Ok(store) => {
                    eprintln!("ZYNOVA-RUST: 配置存储就绪（{} 个键）", store.len());
                    let _ = CONFIG_KV.set(store);
                }
                Err(e) => eprintln!("ZYNOVA-RUST: 配置存储初始化失败: {e}"),
            }
        }
    }
    // M3 起：后台预热 Rust 服务（下载引擎/数据库等），不阻塞 UI 启动
    std::thread::spawn(|| match zynova_app::ensure_services() {
        Ok(_) => eprintln!("ZYNOVA-RUST: 服务层就绪"),
        Err(e) => eprintln!("ZYNOVA-RUST: 服务层初始化失败: {e}"),
    });
    eprintln!("ZYNOVA-RUST: 底层初始化完成");
    true
}

/// 读取一个配置键；不存在或存储未就绪时返回 null（Kotlin 侧回退 MMKV）。
#[no_mangle]
pub extern "system" fn Java_com_movtery_zalithlauncher_bridge_RustCore_nativeConfigGet<
    'local,
>(
    mut env: jni::JNIEnv<'local>,
    _class: jni::objects::JClass<'local>,
    key: jni::objects::JString<'local>,
) -> jni::sys::jstring {
    let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let key: String = env.get_string(&key).ok()?.into();
        CONFIG_KV.get()?.get(&key)
    }))
    .ok()
    .flatten();
    match value {
        Some(v) => env
            .new_string(v)
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    }
}

/// 写入一个配置键并持久化；成功返回 true。
#[no_mangle]
pub extern "system" fn Java_com_movtery_zalithlauncher_bridge_RustCore_nativeConfigSet<
    'local,
>(
    mut env: jni::JNIEnv<'local>,
    _class: jni::objects::JClass<'local>,
    key: jni::objects::JString<'local>,
    value: jni::objects::JString<'local>,
) -> jni::sys::jboolean {
    let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let key: String = match env.get_string(&key) {
            Ok(s) => s.into(),
            Err(_) => return false,
        };
        let value: String = match env.get_string(&value) {
            Ok(s) => s.into(),
            Err(_) => return false,
        };
        match CONFIG_KV.get() {
            Some(store) => match store.set(&key, &value) {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("ZYNOVA-RUST: 配置写入失败（{key}）: {e}");
                    false
                }
            },
            None => false,
        }
    }))
    .unwrap_or(false);
    if ok {
        1
    } else {
        0
    }
}

/// 返回 Rust 底层版本。
#[no_mangle]
pub extern "system" fn Java_com_movtery_zalithlauncher_bridge_RustCore_nativeVersion<
    'local,
>(
    env: jni::JNIEnv<'local>,
    _class: jni::objects::JClass<'local>,
) -> jni::sys::jstring {
    env.new_string(concat!("zynova-rust/", env!("CARGO_PKG_VERSION")))
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// M3-M5 通用桥接入口：method + JSON 入参 → JSON 出参。
/// 业务实现在 zynova_app::bridge_api，本函数只做 JNI 字符串转换与 panic 隔离。
#[no_mangle]
pub extern "system" fn Java_com_movtery_zalithlauncher_bridge_RustCore_nativeBridgeCall<
    'local,
>(
    mut env: jni::JNIEnv<'local>,
    _class: jni::objects::JClass<'local>,
    method: jni::objects::JString<'local>,
    arg: jni::objects::JString<'local>,
) -> jni::sys::jstring {
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let method: String = env
            .get_string(&method)
            .map(Into::into)
            .unwrap_or_default();
        let arg: String = env.get_string(&arg).map(Into::into).unwrap_or_default();
        bridge_dispatch(&method, &arg)
    }))
    .unwrap_or_else(|_| "{\"error\":\"Rust 桥接内部错误\"}".to_string());
    env.new_string(out)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn bridge_dispatch(method: &str, arg: &str) -> String {
    use zynova_app::bridge_api as api;
    match method {
        "download.enqueue" => api::download_enqueue(arg),
        "download.status" => api::download_status(arg),
        "download.snapshot" => {
            let limit = arg.parse::<usize>().unwrap_or(150);
            api::download_snapshot(limit)
        }
        "download.cancel" => api::download_cancel(arg),
        "download.pause" => api::download_pause(arg),
        "download.resume" => api::download_resume(arg),
        "game.manifest" => api::game_manifest(arg == "true"),
        "game.lwjglVersion" => api::game_lwjgl_version(arg),
        "game.libraryPath" => api::game_library_path(arg),
        "game.compareSemanticVersion" => api::game_compare_semantic_version(arg),
        "game.lwjglJarOrder" => api::game_lwjgl_jar_order(arg),
        "game.javaMajorVersion" => api::game_java_major_version(arg),
        "game.splitLaunchArgs" => api::game_split_launch_args(arg),
        "game.modulePath" => api::game_module_path(arg),
        "game.base64Intrinsics" => api::game_base64_intrinsics(arg),
        "game.parseMcOptions" => api::game_parse_mc_options(arg),
        "game.moduleName" => api::game_module_name(arg),
        "game.insertJsonValues" => api::game_insert_json_values(arg),
        "game.splitPreservingQuotes" => api::game_split_preserving_quotes(arg),
        "game.tokenize" => api::game_tokenize(arg),
        "game.decodeUnicode" => api::game_decode_unicode(arg),
        "game.stripColorCodes" => api::game_strip_color_codes(arg),
        "game.extractUntilCharacter" => api::game_extract_until_character(arg),
        "game.containsChinese" => api::game_contains_chinese(arg),
        "game.levenshtein" => api::game_levenshtein(arg),
        "game.forgeBuildVersion" => api::game_forge_build_version(arg),
        "game.neoForgeVersionInfo" => api::game_neoforge_version_info(arg),
        "game.fabricLikeProfileUrl" => api::game_fabric_like_profile_url(arg),
        "game.forgeInstallerUrl" => api::game_forge_installer_url(arg),
        "game.forgeReplaceTokens" => api::game_forge_replace_tokens(arg),
        "game.forgeVersionBuild" => api::game_forge_version_build(arg),
        "game.forgePreferredFile" => api::game_forge_preferred_file(arg),
        "game.neoForgeVersionInvalid" => api::game_neoforge_version_invalid(arg),
        "game.optiFineRealVersion" => api::game_optifine_real_version(arg),
        "game.forgeHtmlMd5" => api::game_forge_html_md5(arg),
        "game.cleanroomInstallerUrl" => api::game_cleanroom_installer_url(arg),
        "game.optiFineOfficialNames" => api::game_optifine_official_names(arg),
        "game.optiFineBmclNames" => api::game_optifine_bmcl_names(arg),
        "game.optiFineDownloadUrl" => api::game_optifine_download_url(arg),
        "game.forgeHtmlVersionMeta" => api::game_forge_html_version_meta(arg),
        "game.install" => api::game_install(arg),
        "instance.list" => api::instance_list(arg),
        "instance.create" => api::instance_create(arg),
        "instance.delete" => api::instance_delete(arg),
        "instance.config" => api::instance_config(arg),
        "account.list" => api::account_list(),
        "account.addOffline" => api::account_add_offline(arg),
        "account.remove" => api::account_remove(arg),
        "account.setCurrent" => api::account_set_current(arg),
        "account.microsoftDeviceCode" => api::account_microsoft_device_code(arg),
        "account.microsoftPoll" => api::account_microsoft_poll(arg),
        "account.authlibLogin" => api::account_authlib_login(arg),
        "resource.searchModrinth" => api::resource_search_modrinth(arg),
        "resource.modrinthVersions" => api::resource_modrinth_versions(arg),
        "resource.installModrinth" => api::resource_install_modrinth(arg),
        "resource.searchCurseForge" => api::resource_search_curseforge(arg),
        "resource.installCurseForge" => api::resource_install_curseforge(arg),
        _ => format!("{{\"error\":\"未知桥接方法: {method}\"}}"),
    }
}
