//! 错误码 → 中文用户可读信息映射。
//!
//! 覆盖三类来源：
//! - XSTS / Xbox 授权拒绝码（`XErr`，同时也会出现在 `X-Err` 响应头里）；
//! - Microsoft OAuth 的 `error` 字段（字符串）；
//! - authlib-injector 错误响应（服务器未自带 `errorMessage` 时兜底）。

/// 把 XSTS / Xbox 的数字错误码映射成中文说明；未知码返回 `None`。
pub fn describe(code: u64) -> Option<&'static str> {
    Some(match code {
        // —— Xbox / XSTS 常见拒绝码 ——
        2148916233 => {
            "该 Microsoft 账号是儿童账号：需要在 Xbox 家庭设置中允许访问，或由成年人完成年龄验证"
        }
        2148916235 => "你所在的国家 / 地区不支持 Xbox Live，无法登录 Minecraft",
        2148916236 | 2148916237 => "该账号需要完成成年人身份验证后才能登录（常见于韩国等地区）",
        2148916238 => "Xbox Live 账号状态异常（可能被暂停或缺少必要信息），请登录 xbox.com 检查",
        // —— 兼容 11 位的等价写法 ——
        21489162333 => {
            "该 Microsoft 账号是儿童账号：需要在 Xbox 家庭设置中允许访问，或由成年人完成年龄验证"
        }
        21489162335 => "你所在的国家 / 地区不支持 Xbox Live，无法登录 Minecraft",
        _ => return None,
    })
}

/// 把 Microsoft OAuth 的 `error` 字段映射成中文说明；未知错误返回 `None`。
pub fn describe_oauth_error(error: &str) -> Option<&'static str> {
    Some(match error {
        "authorization_pending" => "尚未在浏览器中完成授权，请继续等待",
        "slow_down" => "轮询过于频繁，已自动放慢重试节奏",
        "expired_token" => "设备码已过期，请重新发起登录",
        "authorization_declined" => "你拒绝了本次授权请求",
        "invalid_client" => "Client ID 无效，请检查设置中的 Microsoft OAuth Client ID",
        "invalid_grant" => "授权已失效或刷新令牌无效，请重新登录",
        "invalid_request" => "请求参数不完整（多为 Client ID 未配置或格式错误）",
        "temporarily_unavailable" => "Microsoft 服务暂时不可用，请稍后重试",
        _ => return None,
    })
}

/// 把 authlib-injector 错误码（或 HTTP 状态码）映射成中文说明；未知码返回 `None`。
///
/// 优先使用服务器自带 `errorMessage`，本函数只做兜底。
pub fn describe_authlib_error(code: i64) -> Option<&'static str> {
    Some(match code {
        400 => "请求参数不完整，无法完成认证",
        403 => "用户名或密码错误（或该账号被服务器禁止登录）",
        404 => "认证服务器接口不存在（服务器地址可能有误）",
        410 => "该账号的令牌已失效，请重新登录",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xsts_codes_mapped() {
        assert!(describe(2148916233).unwrap().contains("儿童"));
        assert!(describe(2148916235).unwrap().contains("地区"));
        assert!(describe(21489162333).unwrap().contains("儿童"));
        assert!(describe(21489162335).unwrap().contains("地区"));
        assert!(describe(2148916238).unwrap().contains("Xbox"));
        assert!(describe(2148916236).unwrap().contains("身份验证"));
        assert!(describe(1).is_none());
        assert!(describe(u64::MAX).is_none());
    }

    #[test]
    fn oauth_errors_mapped() {
        assert!(describe_oauth_error("authorization_pending")
            .unwrap()
            .contains("等待"));
        assert!(describe_oauth_error("slow_down").unwrap().contains("放慢"));
        assert!(describe_oauth_error("expired_token")
            .unwrap()
            .contains("过期"));
        assert!(describe_oauth_error("authorization_declined")
            .unwrap()
            .contains("拒绝"));
        assert!(describe_oauth_error("invalid_client")
            .unwrap()
            .contains("Client ID"));
        assert!(describe_oauth_error("some_future_error").is_none());
    }

    #[test]
    fn authlib_codes_mapped() {
        assert!(describe_authlib_error(403).unwrap().contains("密码"));
        assert!(describe_authlib_error(404).unwrap().contains("服务器"));
        assert!(describe_authlib_error(410).unwrap().contains("失效"));
        assert!(describe_authlib_error(500).is_none());
    }
}
