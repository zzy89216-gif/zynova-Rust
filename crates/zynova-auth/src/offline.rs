// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 离线账号：按 Minecraft 官方规则生成离线 UUID 与玩家档案。

use md5::{Digest, Md5};
use uuid::Uuid;
use zynova_core::{CoreError, CoreResult};

/// 离线 UUID 计算时的玩家名前缀（与 Minecraft Java 版离线规则一致）。
const OFFLINE_PLAYER_PREFIX: &[u8] = b"OfflinePlayer:";

/// 按 Minecraft 离线规则计算玩家游戏 UUID。
///
/// 与 Java 版 `UUID.nameUUIDFromBytes(("OfflinePlayer:" + name).getBytes(UTF_8))` 完全一致：
/// 对 `OfflinePlayer:<名字>` 的 UTF-8 字节取 MD5，再把 version 位置 3（MD5 哈希）、
/// variant 置为 IETF RFC 4122。
///
/// 注意：Java 端计算时没有使用任何 RFC 命名空间，因此这里用 `md-5` 手工计算，
/// 不能使用 `Uuid::new_v3`（那会额外哈希一个 16 字节命名空间前缀，结果不同）。
pub fn offline_game_uuid(name: &str) -> Uuid {
    let mut hasher = Md5::new();
    hasher.update(OFFLINE_PLAYER_PREFIX);
    hasher.update(name.as_bytes());
    let digest: [u8; 16] = hasher.finalize().into();
    let mut bytes = digest;
    // version 3（MD5 哈希）：第 7 字节（下标 6）高 4 位置为 0011
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    // variant IETF：第 9 字节（下标 8）最高 2 位置为 10
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

/// 离线玩家档案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// 账号唯一 ID（存储主键）。离线账号直接使用游戏 UUID，
    /// 同名玩家重复添加时天然幂等（更新而非新建）。
    pub id: String,
    /// 玩家名。
    pub name: String,
    /// 游戏 UUID（带连字符小写）。
    pub uuid: String,
}

/// 创建离线玩家档案。玩家名不能为空（忽略首尾空白）。
pub fn offline_profile(name: &str) -> CoreResult<Profile> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::auth("离线玩家名不能为空"));
    }
    let uuid = offline_game_uuid(trimmed);
    let uuid_str = uuid.to_string();
    Ok(Profile {
        id: uuid_str.clone(),
        name: trimmed.to_string(),
        uuid: uuid_str,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用 md5sum 工具预先校验过的手工向量（与 Java 端 nameUUIDFromBytes 一致）。
    const NOTCH_MD5: [u8; 16] = [
        0xb5, 0x0a, 0xd3, 0x85, 0x82, 0x9d, 0xa1, 0x41, 0xa2, 0x16, 0x7e, 0x7d, 0x75, 0x39, 0xba,
        0x7f,
    ];

    #[test]
    fn matches_manual_md5_vectors() {
        // 与测试内独立的「手工 md5 + 位运算」路径对比
        assert_eq!(
            offline_game_uuid("Notch").to_string(),
            manual_uuid(NOTCH_MD5)
        );
        // 与 md5sum 工具计算、再按 Java 位规则换算的固定值对比
        assert_eq!(
            offline_game_uuid("Notch").to_string(),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
        assert_eq!(
            offline_game_uuid("Steve").to_string(),
            "5627dd98-e6be-3c21-b8a8-e92344183641"
        );
        assert_eq!(
            offline_game_uuid("小明").to_string(),
            "e1fa999f-d9e9-3419-bc01-2f51157a00e5"
        );
    }

    #[test]
    fn bit_pattern_and_determinism() {
        let uuid = offline_game_uuid("Notch");
        let bytes = uuid.as_bytes();
        assert_eq!(bytes[6] >> 4, 0x3, "version 必须是 3（MD5）");
        assert_eq!(bytes[8] >> 6, 0b10, "variant 必须是 IETF RFC 4122");
        assert_eq!(uuid.get_version_num(), 3);
        // 同名确定性；玩家名大小写敏感
        assert_eq!(offline_game_uuid("Notch"), offline_game_uuid("Notch"));
        assert_ne!(offline_game_uuid("Notch"), offline_game_uuid("notch"));
        assert_ne!(offline_game_uuid("Notch"), offline_game_uuid("Alex"));
    }

    #[test]
    fn profile_fields() {
        let profile = offline_profile("  Steve ").unwrap();
        assert_eq!(profile.name, "Steve");
        assert_eq!(profile.uuid, "5627dd98-e6be-3c21-b8a8-e92344183641");
        assert_eq!(profile.id, profile.uuid);
        assert!(offline_profile("   ").is_err());
    }

    /// 测试内独立复现位规则：从手工 MD5 摘要构造期望的 UUID 字符串，
    /// 避免与实现共享同一段代码（交叉验证）。
    fn manual_uuid(digest: [u8; 16]) -> String {
        let mut bytes = digest;
        bytes[6] = (bytes[6] & 0x0f) | 0x30;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        )
    }
}
