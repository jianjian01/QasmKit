//! Select a frontend from the first token of an already size-checked root source.
//! All offsets are UTF-8 byte offsets. Leave the source intact for native diagnostics.

type Error = (usize, usize, &'static str);

fn at(source: &str, start: usize, message: &'static str) -> Error {
    let width = source[start..].chars().next().map_or(0, char::len_utf8);
    (start, start + width, message)
}

fn skip_trivia(source: &str, mut pos: usize) -> Result<usize, Error> {
    loop {
        let rest = source[pos..].trim_start_matches([' ', '\t', '\r', '\n']);
        pos = source.len() - rest.len();
        if rest.starts_with("//") {
            pos += rest.find(['\r', '\n']).unwrap_or(rest.len());
        } else if let Some(body) = rest.strip_prefix("/*") {
            let end = body
                .find("*/")
                .ok_or((pos, source.len(), "unterminated block comment"))?;
            pos += end + 4;
        } else {
            return Ok(pos);
        }
    }
}

fn normalize(raw: &str) -> Option<&'static str> {
    // The strict QASM 2 parser requires a canonical major and a minor. QASM 3 treats
    // both components as decimal integers. Only QASM 3 accepts a missing minor.
    let (major, minor) = raw.split_once('.').unwrap_or((raw, "0"));
    match (major.parse::<u32>().ok()?, minor.parse::<u32>().ok()?) {
        (2, 0) if major == "2" && raw.contains('.') => Some("2.0"),
        (3, 0) => Some("3.0"),
        (3, 1) => Some("3.1"),
        _ => None,
    }
}

pub(crate) fn detect(source: &str, version: &str) -> Result<&'static str, Error> {
    const KEYWORD: &str = "OPENQASM";
    let first = skip_trivia(source, 0)?;
    let rest = &source[first..];
    if rest.starts_with('\u{feff}') {
        return Err(at(source, first, "unexpected byte order mark"));
    }
    let header = rest.strip_prefix(KEYWORD).is_some_and(|tail| {
        !tail.starts_with(|c: char| c == '_' || c.is_alphabetic() || c.is_ascii_digit())
    });
    if !header {
        return match version {
            "2.0" => Ok("2.0"),
            "3.0" => Ok("3.0"),
            "3.1" => Ok("3.1"),
            _ => Err(at(
                source,
                first,
                "automatic version detection requires an OPENQASM header",
            )),
        };
    }

    let start = skip_trivia(source, first + KEYWORD.len())?;
    let len = source[start..]
        .bytes()
        .take_while(|b| b.is_ascii_digit() || *b == b'.')
        .count();
    if len == 0 {
        return Err(at(source, start, "expected an OpenQASM version"));
    }
    let end = start + len;
    let detected = normalize(&source[start..end]).ok_or((
        start,
        end,
        "invalid or unsupported OpenQASM version",
    ))?;
    let semi = skip_trivia(source, end)?;
    if !source[semi..].starts_with(';') {
        return Err(at(source, semi, "expected ';' after OpenQASM version"));
    }
    if version != "auto" && version != detected {
        return Err((
            start,
            end,
            "OpenQASM header conflicts with the requested version",
        ));
    }
    Ok(detected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_native_version_spellings() {
        for (raw, expected) in [
            ("2.0", "2.0"),
            ("2.00", "2.0"),
            ("3", "3.0"),
            ("03", "3.0"),
            ("3.00", "3.0"),
            ("03.01", "3.1"),
            ("3.1", "3.1"),
        ] {
            let source = format!("OPENQASM {raw};");
            assert_eq!(detect(&source, "auto"), Ok(expected));
            assert_eq!(detect(&source, expected), Ok(expected));
        }
    }

    #[test]
    fn only_the_first_token_can_start_a_header() {
        let source = "// OPENQASM 2.0;\r/* λ */\tOPENQASM/**/3.1 // ;\n ; /*";
        assert_eq!(detect(source, "auto"), Ok("3.1"));
        for source in [
            "",
            "// OPENQASM 2;",
            "/* OPENQASM 3; */",
            "qubit q; OPENQASM 3;",
            "OPENQASM3;",
            "OPENQASM_x",
            "OPENQASMλ",
            "\"OPENQASM 2;\"",
        ] {
            assert!(detect(source, "auto").is_err(), "{source}");
            for version in ["2.0", "3.0", "3.1"] {
                assert_eq!(detect(source, version), Ok(version));
            }
        }
    }

    #[test]
    fn malformed_headers_never_select_a_fallback() {
        for raw in [
            "2",
            "02",
            "02.0",
            "2.1",
            "3.2",
            "4",
            "3.",
            ".1",
            "3.0.0",
            "3_0",
            "3e0",
            "+3",
            "4294967299",
            "",
        ] {
            let source = format!("OPENQASM {raw};");
            for version in ["auto", "2.0", "3.0", "3.1"] {
                assert!(detect(&source, version).is_err(), "{source}");
            }
        }
    }

    #[test]
    fn errors_point_to_utf8_boundaries_in_the_original_source() {
        for (source, version, token) in [
            ("\u{feff}OPENQASM 3;", "3.0", "\u{feff}"),
            ("// λ\r\n/* missing", "auto", "/* missing"),
            ("OPENQASM 3/*/", "3.0", "/*/"),
            ("/* λ */ OPENQASM 3.2;", "auto", "3.2"),
            ("// λ\nOPENQASM 3;", "3.1", "3"),
            ("OPENQASM 2.0;", "3.0", "2.0"),
            ("OPENQASM 3.1;", "2.0", "3.1"),
            ("OPENQASM 3 λ", "auto", "λ"),
            ("OPENQASM ;", "auto", ";"),
            ("OPENQASM 3", "auto", ""),
            ("// λ", "auto", ""),
        ] {
            let (start, end, _) = detect(source, version).unwrap_err();
            assert_eq!(start, source.rfind(token).unwrap());
            assert_eq!(&source[start..end], token);
        }
    }
}
