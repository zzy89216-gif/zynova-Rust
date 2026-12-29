// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 项目与上游链接集中管理：关于页、文档、更新检查共用，避免散落各处。

// ---- 本项目 ----

/// Android 应用包名（区别于上游 ZalithLauncher / ZyNova）。
pub const ANDROID_PACKAGE: &str = "com.zzy89216.zynovarust";
/// 应用显示名。
pub const APP_NAME: &str = "ZyNova Rust";
/// 公共存储里的根目录名（/sdcard/ZyNovaRust，与上游 UI 的 PUBLIC_GAME_DIR_NAME 一致）。
pub const PUBLIC_DIR_NAME: &str = "ZyNovaRust";

pub const REPO_URL: &str = "https://github.com/zzy89216-gif/zynova-Rust";
pub const RELEASES_API: &str = "https://api.github.com/repos/zzy89216-gif/zynova-Rust/releases";
pub const RELEASES_LATEST_API: &str =
    "https://api.github.com/repos/zzy89216-gif/zynova-Rust/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/zzy89216-gif/zynova-Rust/releases";
pub const ISSUES_URL: &str = "https://github.com/zzy89216-gif/zynova-Rust/issues";

// ---- 上游与参考（GPL-3.0，致谢见 docs/CREDITS.md）----

pub const UPSTREAM_ZYNOVA: &str = "https://github.com/zzy89216-gif/zynova";
pub const UPSTREAM_ZYNOVA_SITE: &str = "https://zynova-launcher.pages.dev/";
pub const UPSTREAM_ZALITH2: &str = "https://github.com/ZalithLauncher/ZalithLauncher2";
pub const UPSTREAM_ZALITH2_SITE: &str = "https://www.zalithlauncher.cn/";
pub const UPSTREAM_POJAV: &str = "https://github.com/PojavLauncherTeam/PojavLauncher";
pub const UPSTREAM_TERRACOTTA: &str = "https://github.com/burningtnt/Terracotta";

// ---- 渲染器 ----

pub const RENDERER_MOBILEGLUES: &str = "https://github.com/MobileGL-Dev/MobileGlue";
pub const RENDERER_IRONIZED_ZINK: &str = "https://github.com/GoyDevv/IronizedZink";
pub const RENDERER_LTW: &str = "https://github.com/layou233/LTWRendererPlugin";

// ---- 社区与支持 ----

pub const COMMUNITY_DISCORD: &str = "https://discord.gg/dbHTApYNYJ";
pub const COMMUNITY_X: &str = "https://x.com/ZyNovaProject";
pub const SUPPORT_AFDIAN: &str = "https://afdian.com/a/hizzy";

// ---- 资源平台 ----

pub const RESOURCE_MODRINTH: &str = "https://modrinth.com/";
pub const RESOURCE_CURSEFORGE: &str = "https://www.curseforge.com/";

/// 关于页用的分组链接（标题 + (名称, 地址) 列表）。
pub struct LinkGroup {
    pub title: &'static str,
    pub items: &'static [(&'static str, &'static str)],
}

pub const ABOUT_LINKS: &[LinkGroup] = &[
    LinkGroup {
        title: "本项目",
        items: &[
            ("GitHub 仓库", REPO_URL),
            ("版本发布", RELEASES_PAGE),
            ("问题反馈", ISSUES_URL),
        ],
    },
    LinkGroup {
        title: "上游与参考",
        items: &[
            ("ZyNova（原版）", UPSTREAM_ZYNOVA),
            ("ZyNova 官网", UPSTREAM_ZYNOVA_SITE),
            ("ZalithLauncher2", UPSTREAM_ZALITH2),
            ("ZalithLauncher2 官网", UPSTREAM_ZALITH2_SITE),
            ("PojavLauncher", UPSTREAM_POJAV),
            ("Terracotta 联机", UPSTREAM_TERRACOTTA),
        ],
    },
    LinkGroup {
        title: "渲染器",
        items: &[
            ("MobileGlues", RENDERER_MOBILEGLUES),
            ("Ironized Zink", RENDERER_IRONIZED_ZINK),
            ("LTW", RENDERER_LTW),
        ],
    },
    LinkGroup {
        title: "社区",
        items: &[
            ("ZyNova Discord", COMMUNITY_DISCORD),
            ("ZyNova X（推特）", COMMUNITY_X),
            ("爱发电赞助", SUPPORT_AFDIAN),
        ],
    },
    LinkGroup {
        title: "资源平台",
        items: &[
            ("Modrinth", RESOURCE_MODRINTH),
            ("CurseForge", RESOURCE_CURSEFORGE),
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_valid() {
        for group in ABOUT_LINKS {
            for (name, url) in group.items {
                assert!(url.starts_with("https://"), "{name} 的链接必须是 https");
            }
        }
    }

    #[test]
    fn upstream_repos_present() {
        let all: Vec<&str> = ABOUT_LINKS
            .iter()
            .flat_map(|g| g.items.iter().map(|(_, u)| *u))
            .collect();
        assert!(all.contains(&UPSTREAM_ZYNOVA));
        assert!(all.contains(&UPSTREAM_ZALITH2));
        assert!(all.contains(&REPO_URL));
    }
}
