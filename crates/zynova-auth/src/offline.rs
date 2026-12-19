//! 离线账号：玩家 UUID 派生与档案。
//!
//! UUID 规则与 Minecraft（Java 版）离线模式一致：
//! 对 `OfflinePlayer:<name>` 取 MD5，然后把第 7 字节高 4 位置为 `3`
//! （version 3）、第 9 字节高 2 位置为 `10`（IETF variant）。
//! 注意 Java 端没有引入任何 namespace，因此这里手工置位，
//! 而不是用 `uuid` crate 的 v3（MD5 + namespace）。

use md5::{Digest, Md5};
use uuid::Uuid;
use zynova_core::{CoreError, CoreResult};

/// 离线账号档案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// 账号 ID（本地唯一标识，随机生成，与玩家 UUID 无关）。
    pub id: String,
    /// 玩家名（已去除首尾空白）。
    pub name: String,
    /// 按 Minecraft 离线规则派生的玩家 UUID。
    pub uuid: Uuid,
}

/// 按 Minecraft 离线模式规则，由玩家名派生玩家 UUID。
///
/// 同名玩家永远得到同一个 UUID；不同大小写的名字得到不同 UUID。
pub fn offline_uuid(name: &str) -> Uuid {
    let mut hasher = Md5::new();
    hasher.update(b"OfflinePlayer:");
    hasher.update(name.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest);
    // version 3：第 7 字节（下标 6）高 4 位 = 0011
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    // IETF variant：第 9 字节（下标 8）高 2 位 = 10
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

/// 创建离线账号档案。
///
/// 玩家名会先去除首尾空白；空白名字报错（不限制长度与字符集，
/// 由调用方按需校验）。
pub fn create_profile(name: &str) -> CoreResult<Profile> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::auth("玩家名不能为空"));
    }
    Ok(Profile {
        id: Uuid::new_v4().to_string(),
        name: trimmed.to_string(),
        uuid: offline_uuid(trimmed),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 期望值由独立实现（Python hashlib）预先算出，避免循环自证。
    #[test]
    fn known_vectors() {
        assert_eq!(
            offline_uuid("Notch").to_string(),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
        assert_eq!(
            offline_uuid("Herobrine").to_string(),
            "25966168-dc9c-360c-8f32-ed022bfa1070"
        );
        assert_eq!(
            offline_uuid("中文玩家").to_string(),
            "57a658e9-7fc7-3f30-9ea9-f9a698780975"
        );
    }

    #[test]
    fn version_and_variant_bits() {
        let u = offline_uuid("Steve");
        // version 字段 = 3
        assert_eq!(u.get_version_num(), 3);
        // variant 高 2 位 = 10（RFC 4122 / IETF）
        assert_eq!(u.get_variant(), uuid::Variant::RFC4122);
    }

    #[test]
    fn deterministic_and_matches_manual_md5() {
        let name = "Alex_玩家1";
        assert_eq!(offline_uuid(name), offline_uuid(name));
        // 用另一条代码路径手工重算：MD5 + 手工置位
        let mut hasher = Md5::new();
        hasher.update("OfflinePlayer:");
        hasher.update(name.as_bytes());
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&hasher.finalize());
        bytes[6] = (bytes[6] >> 4 << 4) | 0x30; // 高 4 位置为 3
        bytes[8] = (bytes[8] << 2 >> 2) | 0x80; // 高 2 位置为 10
        assert_eq!(offline_uuid(name), Uuid::from_bytes(bytes));
    }

    #[test]
    fn different_names_differ() {
        assert_ne!(offline_uuid("Steve"), offline_uuid("Alex"));
        assert_ne!(offline_uuid("Steve"), offline_uuid("steve"));
    }

    #[test]
    fn create_profile_trims_and_rejects_empty() {
        let profile = create_profile("  Steve  ").unwrap();
        assert_eq!(profile.name, "Steve");
        assert_eq!(profile.uuid, offline_uuid("Steve"));
        assert!(!profile.id.is_empty());
        assert!(create_profile("   ").is_err());
        assert!(create_profile("").is_err());
    }
}
