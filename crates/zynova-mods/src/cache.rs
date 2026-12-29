// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 平台响应缓存：包装 `zynova-storage` 的 `resource_cache` 表。
//!
//! 平台的搜索 / 详情 / 版本列表等响应按 `source + remote_id` 存取；
//! 是否过期由查询时传入的 `now` 与 TTL 决定（惰性过期，不主动清理）。
//! 客户端把原始响应文本存入缓存，命中后走与网络路径相同的解析函数。

use serde::{de::DeserializeOwned, Serialize};
use zynova_core::{CoreError, CoreResult};
use zynova_storage::Database;

/// Modrinth 响应缓存使用的 `source` 标识。
pub const SOURCE_MODRINTH: &str = "modrinth";
/// CurseForge 响应缓存使用的 `source` 标识。
pub const SOURCE_CURSEFORGE: &str = "curseforge";
/// 平台响应默认 TTL：30 分钟。
pub const DEFAULT_TTL_MILLIS: i64 = 30 * 60 * 1000;

/// 读缓存：命中且未过期时反序列化为 `T`。
///
/// 缓存载荷损坏（反序列化失败）按未命中处理，调用方会回源重新拉取。
pub fn get_cached<T: DeserializeOwned>(
    db: &Database,
    source: &str,
    remote_id: &str,
    max_age_millis: i64,
    now: i64,
) -> Option<T> {
    let payload = db
        .cache_get(source, remote_id, max_age_millis, now)
        .ok()??;
    serde_json::from_str(&payload).ok()
}

/// 写缓存：把 `value` 序列化后按 `fetched_at = now` 存入。
pub fn put_cached<T: Serialize>(
    db: &Database,
    source: &str,
    remote_id: &str,
    value: &T,
    now: i64,
) -> CoreResult<()> {
    let payload = serde_json::to_string(value)
        .map_err(|e| CoreError::storage(format!("缓存载荷序列化失败: {e}")))?;
    db.cache_put(source, remote_id, &payload, now)
}

/// 为一次查询生成稳定的缓存键：`路径?k=v&k=v`（参数按名称排序，顺序无关）。
pub fn cache_key(path: &str, pairs: &[(String, String)]) -> String {
    let mut parts: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
    parts.sort();
    format!("{path}?{}", parts.join("&"))
}

/// 把响应体截断到 200 字符，避免错误信息撑爆日志与 UI。
pub(crate) fn truncate_for_error(text: &str) -> String {
    if text.chars().count() <= 200 {
        return text.to_string();
    }
    let head: String = text.chars().take(200).collect();
    format!("{head}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Payload {
        hits: Vec<String>,
    }

    #[test]
    fn ttl_hits_within_and_misses_after() {
        let db = Database::open_in_memory().unwrap();
        let value = Payload {
            hits: vec!["sodium".to_string()],
        };
        put_cached(&db, SOURCE_MODRINTH, "search:x", &value, 1_000).unwrap();

        // TTL 边界内命中（now - fetched_at == max_age 时仍有效）
        let got: Option<Payload> = get_cached(
            &db,
            SOURCE_MODRINTH,
            "search:x",
            DEFAULT_TTL_MILLIS,
            1_000 + DEFAULT_TTL_MILLIS,
        );
        assert_eq!(got, Some(value));

        // 超过 TTL 视为过期
        let got: Option<Payload> = get_cached(
            &db,
            SOURCE_MODRINTH,
            "search:x",
            DEFAULT_TTL_MILLIS,
            1_000 + DEFAULT_TTL_MILLIS + 1,
        );
        assert!(got.is_none());
    }

    #[test]
    fn different_keys_do_not_collide() {
        let db = Database::open_in_memory().unwrap();
        let value = Payload { hits: vec![] };
        put_cached(&db, SOURCE_MODRINTH, "project:a", &value, 1_000).unwrap();
        let got: Option<Payload> =
            get_cached(&db, SOURCE_MODRINTH, "project:b", DEFAULT_TTL_MILLIS, 2_000);
        assert!(got.is_none());
        let got: Option<Payload> =
            get_cached(&db, SOURCE_MODRINTH, "project:a", DEFAULT_TTL_MILLIS, 2_000);
        assert!(got.is_some());
    }

    #[test]
    fn cache_key_is_order_insensitive() {
        let a = cache_key(
            "/search",
            &[
                ("a".to_string(), "1".to_string()),
                ("b".to_string(), "2".to_string()),
            ],
        );
        let b = cache_key(
            "/search",
            &[
                ("b".to_string(), "2".to_string()),
                ("a".to_string(), "1".to_string()),
            ],
        );
        assert_eq!(a, b);
        assert!(a.starts_with("/search?"));
    }

    #[test]
    fn truncate_keeps_char_boundaries() {
        let text = "啊".repeat(300);
        let out = truncate_for_error(&text);
        assert!(out.chars().count() == 201); // 200 + 省略号
        assert!(out.ends_with('…'));
        assert_eq!(truncate_for_error("short"), "short");
    }
}
