//! Hook 提示里的敏感信息脱敏（Node `hooks/display-metadata.ts` 的移植）：
//! 拦截提示、复核卡与清单里显示的命令不再带出 URL userinfo、Authorization 头、
//! query/body 里的令牌与 `--password` 一类裸旗标（3.19.1「钩子拦截提示不再暴露命令中的密码等敏感信息」）。

use regex::Regex;
use std::sync::LazyLock;

/// 复合词：`access_token`、`client-secret`、`api_key_id` 一类都算（Node SENSITIVE_IDENTIFIER 的同一条）。
const SENSITIVE_IDENTIFIER: &str = concat!(
    "(?:[A-Za-z0-9]+[_-])*",
    "(?:access[_-]?token|api[_-]?key|credential|password|private[_-]?key|secret|token)",
    "(?:[_-][A-Za-z0-9]+)*"
);

/// 七条掩码规则按 Node 版的同一顺序与分组：`(正则, 替换串)`，替换串保留分组、只盖住值。
/// 值的字符集都比 Node 版多排除一个掩码字符 `•`：已经盖住的值不再被后面的规则二次匹配，
/// 否则裸键值规则的值类（不排除 `&`）会把掩码连同后续文本一起吞掉。
#[expect(
    clippy::unwrap_used,
    reason = "all regex patterns are static compile-time literals validated in unit tests"
)]
static RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    vec![
        // URL userinfo：scheme://user:pass@
        (
            Regex::new(r#"(?i)([a-z][a-z0-9+.-]*://)[^\s/:@]+:[^\s/@]+@"#).unwrap(),
            "$1••••:••••@",
        ),
        // Authorization: Basic/Bearer <value>
        (
            Regex::new(r#"(?i)(authorization\s*:\s*(?:basic|bearer)\s+)(?:"[^"]*"|'[^']*'|[^\s,;"'•]+)"#)
                .unwrap(),
            "$1••••",
        ),
        // query 参数里的 authorization / 令牌名
        (
            Regex::new(&format!(
                r#"(?i)([?&](?:authorization|{SENSITIVE_IDENTIFIER})=)[^&\s"'•]+"#
            ))
            .unwrap(),
            "$1••••",
        ),
        // Authorization=value 形态
        (
            Regex::new(r#"(?i)(\bauthorization\b\s*=\s*)(?:"[^"]*"|'[^']*'|[^\s,"'•]+)"#).unwrap(),
            "$1••••",
        ),
        // "password": "..." / 'token': ...（引号键值）
        (
            Regex::new(&format!(
                r#"(?i)((?:"{SENSITIVE_IDENTIFIER}"|'{SENSITIVE_IDENTIFIER}')\s*[:=]\s*)(?:"[^"]*"|'[^']*'|[^\s,"'•]+)"#
            ))
            .unwrap(),
            "$1••••",
        ),
        // 裸键值：password=... / token: ...（多行，行首或非词字符后）
        (
            Regex::new(&format!(
                r#"(?im)(^|[^A-Za-z0-9_])({SENSITIVE_IDENTIFIER}\s*[:=]\s*)(?:"[^"]*"|'[^']*'|[^\s,"'•]+)"#
            ))
            .unwrap(),
            "$1$2••••",
        ),
        // 裸旗标：--password <value> / token <value>
        (
            Regex::new(&format!(
                r#"(?i)((?:--)?{SENSITIVE_IDENTIFIER})(\s+)(?:"[^"]*"|'[^']*'|[^\s•]+)"#
            ))
            .unwrap(),
            "$1$2••••",
        ),
    ]
});

/// 五类掩码（Node `sanitizeHookDisplayText` 的同一条顺序）：URL userinfo、Authorization 头、
/// query 参数、键值对、裸旗标。逐条按序替换——后面的规则处理前面没盖住的形态。
pub fn sanitize_hook_display_text(value: &str) -> String {
    if value.is_empty() {
        return value.to_owned();
    }
    let mut masked = value.to_owned();
    for (rule, replacement) in RULES.iter() {
        masked = rule.replace_all(&masked, *replacement).into_owned();
    }
    masked
}

#[cfg(test)]
#[path = "display_tests.rs"]
mod tests;
