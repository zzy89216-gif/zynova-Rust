// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 启动规则求值。
//!
//! 实现 Mojang 版本 JSON 中 `rules` 字段的判定语义：
//! - 规则为空：无条件允许；
//! - 有规则时按顺序求值，**最后一条命中的规则**决定 allow / disallow；
//! - 所有规则都未命中：视为拒绝（带规则的条目必须被显式允许，与原版启动器一致，
//!   例如 macOS 专用的 `-XstartOnFirstThread` 不会出现在 Linux 上）；
//! - OS 名：`android` 与其它类 Unix 平台统一按 `linux` 处理；
//! - OS 架构：统一归一化为 `aarch64` / `x86_64`（另支持 `x86` / `arm`）；
//! - 特性（features）：规则声明的每个特性都必须与给定值一致才算命中该规则。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// 特性开关集合（如 `is_demo_user`、`has_custom_resolution`）。
pub type Features = BTreeMap<String, bool>;

/// 规则动作。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleAction {
    /// 允许。
    #[default]
    Allow,
    /// 拒绝。
    Disallow,
}

/// 规则中的 OS 匹配条件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsSpec {
    /// OS 名（linux / windows / osx）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 架构（aarch64 / x86_64 / x86 / arm）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
}

/// 单条规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// 动作。
    pub action: RuleAction,
    /// OS 条件（缺省表示不限制平台）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<OsSpec>,
    /// 特性条件（缺省表示不依赖特性；声明的全部特性命中才算命中该规则）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<BTreeMap<String, bool>>,
}

/// 参与规则求值的平台上下文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsContext {
    /// OS 名（linux / windows / osx；android 归入 linux）。
    pub name: String,
    /// 架构（aarch64 / x86_64 / x86 / arm）。
    pub arch: String,
}

impl OsContext {
    /// 构造指定平台上下文（测试与桥接层注入用）。
    pub fn new(name: impl Into<String>, arch: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            arch: arch.into(),
        }
    }

    /// 探测当前运行平台：macOS → osx，Windows → windows，
    /// 其余（linux / android 等）一律按 linux 处理；架构归一化为
    /// aarch64 / x86_64 / x86 / arm。
    pub fn current() -> Self {
        let name = if cfg!(target_os = "macos") {
            "osx"
        } else if cfg!(target_os = "windows") {
            "windows"
        } else {
            // linux / android 及其它类 Unix 平台统一按 linux 处理
            "linux"
        };
        let arch = if cfg!(target_arch = "aarch64") {
            "aarch64"
        } else if cfg!(target_arch = "x86") {
            "x86"
        } else if cfg!(target_arch = "arm") {
            "arm"
        } else {
            "x86_64"
        };
        Self::new(name, arch)
    }
}

/// 规则求值：返回 `true` 表示允许。
///
/// 空规则集无条件允许；否则按顺序求值，最后一条命中的规则决定结果；
/// 没有任何规则命中时拒绝（见模块文档）。
pub fn evaluate(rules: &[Rule], os: &OsContext, features: &Features) -> bool {
    if rules.is_empty() {
        return true;
    }
    let mut allowed = false;
    for rule in rules {
        if rule_applies(rule, os, features) {
            allowed = matches!(rule.action, RuleAction::Allow);
        }
    }
    allowed
}

/// 判断单条规则在当前平台与特性下是否命中。
fn rule_applies(rule: &Rule, os: &OsContext, features: &Features) -> bool {
    if let Some(spec) = &rule.os {
        if let Some(name) = spec.name.as_deref() {
            if !name.eq_ignore_ascii_case(os.name.as_str()) {
                return false;
            }
        }
        if let Some(arch) = spec.arch.as_deref() {
            if !arch.eq_ignore_ascii_case(os.arch.as_str()) {
                return false;
            }
        }
    }
    if let Some(required) = &rule.features {
        for (key, want) in required {
            let got = features.get(key).copied().unwrap_or(false);
            if got != *want {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(action: RuleAction, name: Option<&str>, arch: Option<&str>) -> Rule {
        Rule {
            action,
            os: (name.is_some() || arch.is_some()).then_some(OsSpec {
                name: name.map(String::from),
                arch: arch.map(String::from),
            }),
            features: None,
        }
    }

    #[test]
    fn empty_rules_allow_everything() {
        let os = OsContext::new("linux", "aarch64");
        assert!(evaluate(&[], &os, &Features::new()));
    }

    #[test]
    fn os_name_matching() {
        let linux = OsContext::new("linux", "x86_64");
        let win = OsContext::new("windows", "x86_64");
        let allow_linux = vec![rule(RuleAction::Allow, Some("linux"), None)];
        assert!(evaluate(&allow_linux, &linux, &Features::new()));
        assert!(!evaluate(&allow_linux, &win, &Features::new()));
        // 未命中任何规则 → 默认拒绝（osx 上下文同样被拒）
        let osx = OsContext::new("osx", "x86_64");
        assert!(!evaluate(&allow_linux, &osx, &Features::new()));
    }

    #[test]
    fn arch_matching() {
        let arm = OsContext::new("linux", "aarch64");
        let x64 = OsContext::new("linux", "x86_64");
        let allow_arm = vec![rule(RuleAction::Allow, None, Some("aarch64"))];
        assert!(evaluate(&allow_arm, &arm, &Features::new()));
        assert!(!evaluate(&allow_arm, &x64, &Features::new()));
    }

    #[test]
    fn features_allow_and_deny() {
        let os = OsContext::new("linux", "x86_64");
        let mut features = Features::new();
        let demo_rule = Rule {
            action: RuleAction::Allow,
            os: None,
            features: Some(BTreeMap::from([("is_demo_user".into(), true)])),
        };
        // 特性未开启：规则不命中 → 默认拒绝
        assert!(!evaluate(std::slice::from_ref(&demo_rule), &os, &features));
        // 特性开启：允许
        features.insert("is_demo_user".into(), true);
        assert!(evaluate(std::slice::from_ref(&demo_rule), &os, &features));
    }

    #[test]
    fn last_matching_rule_wins() {
        let os = OsContext::new("linux", "x86_64");
        // 先无条件 allow，再对 osx disallow：Linux 上允许，osx 上拒绝
        let rules = vec![
            rule(RuleAction::Allow, None, None),
            rule(RuleAction::Disallow, Some("osx"), None),
        ];
        assert!(evaluate(&rules, &os, &Features::new()));
        let osx = OsContext::new("osx", "aarch64");
        assert!(!evaluate(&rules, &osx, &Features::new()));
        // 两个 allow 规则：后者（linux）命中 → 允许
        let double = vec![
            rule(RuleAction::Allow, Some("osx"), None),
            rule(RuleAction::Allow, Some("linux"), None),
        ];
        assert!(evaluate(&double, &os, &Features::new()));
    }

    #[test]
    fn rule_serde_tolerant() {
        let json = r#"{"action":"allow","os":{"name":"linux"},"unknown":1}"#;
        let r: Rule = serde_json::from_str(json).unwrap();
        assert_eq!(r.action, RuleAction::Allow);
        assert_eq!(r.os.as_ref().and_then(|o| o.name.as_deref()), Some("linux"));
    }
}
