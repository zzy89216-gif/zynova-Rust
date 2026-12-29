// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 认证相关错误码 → 中文用户可读信息。
//!
//! 覆盖三处来源：
//! - XSTS 的 `XErr` 数字错误码（[`xsts_message`]，兼容 11 位等价写法）；
//! - Microsoft OAuth 的 `error` 字符串错误码（[`microsoft_oauth_message`]）；
//! - authlib 验证服务器错误（HTTP 状态 + 服务器消息，[`authlib_error_message`]）。
//!
//! 约束：本模块产出的信息**绝不**包含令牌、密码或原始响应体。

/// XSTS 授权失败（`XErr`）→ 中文说明。
///
/// 错误码参考 Xbox Live 与社区整理（PrismarineJS / Zalith 同表）；
/// 部分服务端 / 文档会使用 11 位等价写法（如 `21489162333`），此处一并兼容。
pub fn xsts_message(xerr: i64) -> &'static str {
    match xerr {
        2148916227 => "该 Xbox 账号已被封禁。",
        2148916229 => "该 Xbox 账号当前受限，无法登录。",
        2148916233 | 21489162333 => {
            "该账号还没有 Xbox 档案（常见于儿童账号或未创建 Xbox 资料），请先在 Xbox 上完成资料创建。"
        }
        2148916234 => "该账号尚未同意 Xbox 服务条款，请先完成同意。",
        2148916235 | 21489162335 => "当前所在地区被 Xbox 禁止登录。",
        2148916236 => "该账号需要先完成年龄验证。",
        2148916237 => "该账号已达到 Xbox 游玩时长限制。",
        2148916238 => "这是儿童账号，需要家长在 Xbox 家长控制中授权后才能登录。",
        _ => "Xbox 登录失败（未知 Xbox 错误码）。",
    }
}

/// Microsoft OAuth `error` 错误码 → 中文说明。
pub fn microsoft_oauth_message(error: &str) -> &'static str {
    match error {
        "authorization_pending" => "等待用户在浏览器中完成授权。",
        "slow_down" => "轮询过于频繁，已自动放慢。",
        "expired_token" => "设备码已过期，请重新发起登录。",
        "authorization_declined" => "用户拒绝了授权，登录已取消。",
        "access_denied" => "访问被拒绝，登录已取消。",
        "invalid_grant" => "登录凭据已失效，请重新登录微软账号。",
        "invalid_client" => "应用 client_id 无效，请检查微软登录配置。",
        "unauthorized_client" => "该应用无权使用这种授权方式。",
        "invalid_request" => "登录请求参数不正确。",
        "unsupported_grant_type" => "不支持的授权方式。",
        "interaction_required" => "需要重新进行交互式登录。",
        _ => "微软登录失败。",
    }
}

/// authlib 验证服务器错误 → 用户可读信息（可附带服务器给出的消息）。
pub fn authlib_error_message(status: u16, server_message: Option<&str>) -> String {
    let base = match status {
        400 => "登录失败：用户名或密码可能不正确。",
        401 => "令牌无效，请重新登录。",
        403 => "令牌无效或已过期，请重新登录。",
        404 => "验证服务器接口不存在，请检查服务器地址是否为 authlib-injector API 根。",
        429 => "请求过于频繁，请稍后再试。",
        500..=599 => "验证服务器内部错误，请稍后再试。",
        _ => "验证服务器返回错误。",
    };
    match server_message {
        Some(message) if !message.trim().is_empty() => format!("{base}（服务器信息：{message}）"),
        _ => base.to_string(),
    }
}

/// 从错误响应体中提取服务器给出的用户可读消息。
///
/// 只读取已知字段（`errorMessage` / `error_description` / `message` / `error`），
/// 绝不透传原始响应体，避免响应中可能出现的令牌回显进入错误信息。
pub fn extract_server_message(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    ["errorMessage", "error_description", "message", "error"]
        .iter()
        .find_map(|key| value.get(*key).and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .map(str::to_string)
}

/// 把可选的服务器消息格式化为「：<消息>」后缀（无消息时为空串）。
pub fn message_suffix(message: Option<&str>) -> String {
    match message {
        Some(m) if !m.trim().is_empty() => format!("：{m}"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xsts_codes_cover_known_cases() {
        assert!(xsts_message(2148916227).contains("封禁"));
        assert!(xsts_message(2148916233).contains("档案"));
        assert!(xsts_message(2148916236).contains("年龄"));
        assert!(xsts_message(2148916238).contains("儿童"));
        // 11 位等价写法
        assert_eq!(xsts_message(21489162333), xsts_message(2148916233));
        assert_eq!(xsts_message(21489162335), xsts_message(2148916235));
        assert!(xsts_message(-1).contains("未知"));
    }

    #[test]
    fn oauth_messages() {
        assert!(microsoft_oauth_message("expired_token").contains("过期"));
        assert!(microsoft_oauth_message("invalid_client").contains("client_id"));
        assert!(microsoft_oauth_message("invalid_grant").contains("重新登录"));
        assert!(microsoft_oauth_message("whatever_new_code").contains("微软登录失败"));
    }

    #[test]
    fn authlib_messages() {
        assert!(authlib_error_message(400, None).contains("密码"));
        assert!(authlib_error_message(502, Some("upstream down")).contains("upstream down"));
        assert!(authlib_error_message(403, Some("  ")).ends_with("重新登录。"));
    }

    #[test]
    fn extract_only_known_fields() {
        assert_eq!(
            extract_server_message(r#"{"errorMessage":"Invalid token.","leak":"SECRET"}"#)
                .as_deref(),
            Some("Invalid token.")
        );
        assert_eq!(extract_server_message("not json"), None);
        assert_eq!(extract_server_message(r#"{"message":"  "}"#), None);
        assert_eq!(message_suffix(Some("boom")), "：boom");
        assert_eq!(message_suffix(None), "");
    }
}
