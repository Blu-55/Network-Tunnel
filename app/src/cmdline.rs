//! Windows command-line quoting, splitting and proxy-argument handling.
//! Pure functions so argument preservation can be unit tested.

/// Quote one argument according to the CommandLineToArgvW / MSVCRT rules.
pub fn quote_arg(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".to_string();
    }
    let needs_quotes = arg
        .chars()
        .any(|c| c == ' ' || c == '\t' || c == '"' || c == '\n' || c == '\r');
    if !needs_quotes {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            other => {
                if backslashes > 0 {
                    out.extend(std::iter::repeat_n('\\', backslashes));
                    backslashes = 0;
                }
                out.push(other);
            }
        }
    }
    if backslashes > 0 {
        out.extend(std::iter::repeat_n('\\', backslashes * 2));
    }
    out.push('"');
    out
}

pub fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|a| quote_arg(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Splits a Windows command line into arguments using the same quoting rules
/// as the C runtime / CommandLineToArgvW.
pub fn split_args(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if !in_quotes && (c == ' ' || c == '\t') {
            if has_token {
                args.push(std::mem::take(&mut cur));
                has_token = false;
            }
            continue;
        }
        has_token = true;
        if c == '"' {
            if in_quotes && chars.peek() == Some(&'"') {
                cur.push('"');
                chars.next();
            } else {
                in_quotes = !in_quotes;
            }
        } else if c == '\\' {
            let mut n = 1usize;
            while chars.peek() == Some(&'\\') {
                n += 1;
                chars.next();
            }
            if chars.peek() == Some(&'"') {
                cur.extend(std::iter::repeat_n('\\', n / 2));
                if n % 2 == 1 {
                    cur.push('"');
                    chars.next();
                }
            } else {
                cur.extend(std::iter::repeat_n('\\', n));
            }
        } else {
            cur.push(c);
        }
    }
    if has_token {
        args.push(cur);
    }
    args
}

/// Removes every `--proxy-server=http://127.0.0.1:<port>` /
/// `--proxy-server=socks5://127.0.0.1:<port>` style argument (including the
/// `(http|socks5)://(127.0.0.1|localhost):digits` family the 2.0.1 engine owned).
pub fn strip_proxy_server_args(args: &[String]) -> Vec<String> {
    args.iter()
        .filter(|a| !is_owned_proxy_arg(a))
        .cloned()
        .collect()
}

pub fn is_owned_proxy_arg(arg: &str) -> bool {
    let Some(rest) = arg.strip_prefix("--proxy-server=") else {
        return false;
    };
    let Some((scheme, addr)) = rest.split_once("://") else {
        return false;
    };
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("socks5")) {
        return false;
    }
    let Some((host, port)) = addr.rsplit_once(':') else {
        return false;
    };
    (host.eq_ignore_ascii_case("127.0.0.1") || host.eq_ignore_ascii_case("localhost"))
        && !port.is_empty()
        && port.chars().all(|c| c.is_ascii_digit())
}

/// Returns the argument list for relaunching a Chromium-style app with our
/// proxy argument, removing any previous Network Tunnel proxy argument first so
/// repeated toggles never accumulate duplicates.
pub fn args_with_proxy(original_args: &[String], flag: &str) -> Vec<String> {
    let mut args = strip_proxy_server_args(original_args);
    if !flag.is_empty() {
        args.push(flag.to_string());
    }
    args
}

/// Extracts the argument portion of a process `CommandLine` (which includes the
/// executable path as the first token or the whole first quoted token).
pub fn command_line_args(command_line: &str, executable: Option<&str>) -> Vec<String> {
    let mut args = split_args(command_line);
    if args.is_empty() {
        return args;
    }
    let first = args.remove(0);
    // If the command line began with an unquoted path containing spaces the
    // splitter may have produced several tokens; drop tokens until we reach the
    // executable path end.
    if let Some(exe) = executable {
        if !first.eq_ignore_ascii_case(exe) && !command_line.trim_start().starts_with('"') {
            let mut rebuilt = first;
            while !rebuilt.eq_ignore_ascii_case(exe) && !args.is_empty() {
                // Only consume if the accumulated text is still a prefix of the exe.
                let next = &args[0];
                let candidate = format!("{rebuilt} {next}");
                if exe
                    .to_ascii_lowercase()
                    .starts_with(&candidate.to_ascii_lowercase())
                {
                    rebuilt = candidate;
                    args.remove(0);
                } else {
                    break;
                }
            }
        }
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_roundtrip() {
        let cases = [
            vec![
                "C:\\Program Files\\Brave\\brave.exe".to_string(),
                "--profile-directory=Default 1".to_string(),
            ],
            vec![
                "a\"b".to_string(),
                "back\\slash\\".to_string(),
                "".to_string(),
            ],
        ];
        for c in cases {
            let line = join_args(&c);
            assert_eq!(split_args(&line), c, "line={line}");
        }
    }

    #[test]
    fn proxy_args_added_once_and_removed_on_disconnect() {
        let base = vec![
            "--profile-directory=Default".to_string(),
            "--flag".to_string(),
        ];
        let flag = "--proxy-server=http://127.0.0.1:8000";
        let on = args_with_proxy(&base, flag);
        assert_eq!(on, vec!["--profile-directory=Default", "--flag", flag]);

        let on_again = args_with_proxy(&on, flag);
        assert_eq!(
            on_again, on,
            "repeated toggles must not duplicate proxy args"
        );

        let switched = args_with_proxy(&on, "--proxy-server=socks5://127.0.0.1:1080");
        assert_eq!(
            switched
                .iter()
                .filter(|a| a.starts_with("--proxy-server="))
                .count(),
            1
        );
        assert!(switched.contains(&"--proxy-server=socks5://127.0.0.1:1080".to_string()));

        let off = args_with_proxy(&switched, "");
        assert_eq!(off, base);
    }

    #[test]
    fn strips_owned_but_keeps_foreign_proxy_args() {
        assert!(is_owned_proxy_arg("--proxy-server=http://127.0.0.1:8000"));
        assert!(is_owned_proxy_arg("--proxy-server=socks5://localhost:1080"));
        assert!(!is_owned_proxy_arg("--proxy-server=http://10.0.0.5:3128"));
        assert!(!is_owned_proxy_arg("--proxy-server=https://127.0.0.1:8000"));
        let args = vec![
            "--proxy-server=http://10.0.0.5:3128".to_string(),
            "--proxy-server=http://127.0.0.1:8000".to_string(),
            "--x".to_string(),
        ];
        assert_eq!(
            strip_proxy_server_args(&args),
            vec!["--proxy-server=http://10.0.0.5:3128", "--x"]
        );
    }

    #[test]
    fn command_line_only_returns_user_arguments() {
        let cl = "\"C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe\" --profile-directory=Default --restore-last-session";
        let args = command_line_args(
            cl,
            Some("C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe"),
        );
        assert_eq!(
            args,
            vec!["--profile-directory=Default", "--restore-last-session"]
        );
    }
}
