//! display.rs 的七条掩码规则用例：只盖值、保留命令骨架；非敏感文本原样。

use super::sanitize_hook_display_text;

#[test]
fn masks_url_userinfo() {
    assert_eq!(
        sanitize_hook_display_text("curl https://user:s3cret@dl.example.cn/setup.sh"),
        "curl https://••••:••••@dl.example.cn/setup.sh"
    );
}

#[test]
fn masks_authorization_header_value() {
    assert_eq!(
        sanitize_hook_display_text("curl -H 'Authorization: Bearer eyJhbGciOi.X' https://api.example.cn"),
        "curl -H 'Authorization: Bearer ••••' https://api.example.cn"
    );
    assert_eq!(
        sanitize_hook_display_text("Authorization: Basic dXNlcjpwYXNz"),
        "Authorization: Basic ••••"
    );
}

#[test]
fn masks_sensitive_query_parameter() {
    assert_eq!(
        sanitize_hook_display_text("curl 'https://api.example.cn/v1/x?access_token=abc123&x=1'"),
        "curl 'https://api.example.cn/v1/x?access_token=••••&x=1'"
    );
}

#[test]
fn masks_quoted_and_bare_key_values() {
    // 与 Node 版一致：值连同引号一起被盖成裸的 ••••（保留的是键的引号）。
    assert_eq!(
        sanitize_hook_display_text(r#"deploy --config '{"password": "hunter2"}'"#),
        r#"deploy --config '{"password": ••••}'"#
    );
    assert_eq!(
        sanitize_hook_display_text("upload --api-key abc123XYZ --region cn-north-1"),
        "upload --api-key •••• --region cn-north-1"
    );
}

#[test]
fn masks_multiline_env_style_assignment() {
    let text = "set -e\nexport DB_PASSWORD=topsecret\necho done";
    assert_eq!(
        sanitize_hook_display_text(text),
        "set -e\nexport DB_PASSWORD=••••\necho done"
    );
}

#[test]
fn keeps_non_sensitive_text() {
    let text = "git push origin main && cargo build --release --tokenize-debug";
    assert_eq!(sanitize_hook_display_text(text), text);
    assert_eq!(sanitize_hook_display_text(""), "");
}

#[test]
fn keeps_words_that_only_contain_a_sensitive_prefix() {
    // `tokenize` 只是以 token 开头的普通词，不是令牌赋值/旗标形态。
    assert_eq!(
        sanitize_hook_display_text("run --tokenizer-mode fast"),
        "run --tokenizer-mode fast"
    );
}
