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
    use zynova_platform::Platform;

    // 1) 在 Slint 接管前先取出 JVM / Activity，注册平台桥
    let vm = app.vm().clone();
    let activity_obj = app.native_activity().as_obj().to_owned();
    let env = vm
        .attach_current_thread_permanently()
        .and_then(|()| vm.get_env())
        .expect("无法附着 JVM 线程");
    let activity_ref = env
        .new_global_ref(&activity_obj)
        .expect("无法创建 Activity 全局引用");
    zynova_platform::android::register(vm, activity_ref);

    // 应用私有目录 → Paths（公共目录 zynova-Rust 由后续版本迁移策略处理）
    let base = zynova_platform::current().app_base_dir().ok();
    zynova_app::init_paths(base).expect("初始化应用目录失败");

    // 2) Slint 安卓后端
    slint::android::init(app).expect("Slint Android 初始化失败");

    // 3) 进入应用主流程
    zynova_app::run();
}
