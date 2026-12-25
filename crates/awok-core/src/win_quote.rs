//! Shared PowerShell and Win32 argv quoting primitives.

/// Escape characters that PowerShell's lexer treats as single-quote string
/// delimiters (ASCII `'` and Unicode curly single quotes U+2018..=U+201B).
pub fn powershell_single_quote_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            escaped.push(ch);
        }
        escaped.push(ch);
    }
    escaped
}

pub fn powershell_quote(argument: &str) -> String {
    format!("'{}'", powershell_single_quote_escape(argument))
}

/// Quote for a Win32 process argv, not for a shell. Always quoting also handles
/// an empty argument and doubles trailing backslashes before the closing quote.
pub fn windows_argv_quote(argument: &str) -> String {
    let mut quoted = String::from("\"");
    let mut slashes = 0;
    for character in argument.chars() {
        if character == '\\' {
            slashes += 1;
        } else {
            if character == '"' {
                quoted.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
            } else {
                quoted.extend(std::iter::repeat_n('\\', slashes));
            }
            slashes = 0;
            quoted.push(character);
        }
    }
    quoted.extend(std::iter::repeat_n('\\', slashes * 2));
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_quote_doubles_ascii_and_unicode_curly_quotes() {
        assert_eq!(
            powershell_quote("a'b\u{2018}c\u{2019}d\u{201A}e\u{201B}f"),
            "'a''b\u{2018}\u{2018}c\u{2019}\u{2019}d\u{201A}\u{201A}e\u{201B}\u{201B}f'"
        );
    }

    #[test]
    fn windows_argv_quote_handles_empty_quotes_and_trailing_backslashes() {
        assert_eq!(windows_argv_quote(""), "\"\"");
        assert_eq!(windows_argv_quote(r"C:\path\"), r#""C:\path\\""#);
        assert_eq!(windows_argv_quote(r#"a\"b"#), r#""a\\\"b""#);
    }
}
