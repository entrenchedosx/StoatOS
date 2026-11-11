//! Named character reference table.
//!
//! Curated subset of the HTML5 named references: the ASCII-critical names,
//! Latin-1 supplement letters and the punctuation most pages use. Unknown
//! names are left as literal text by the tokenizer rather than guessed.

/// Decode a named character reference (without `&` or `;`). Case-sensitive.
pub fn decode_named(name: &str) -> Option<&'static str> {
    let value = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{00a0}",
        "iexcl" => "\u{00a1}",
        "cent" => "\u{00a2}",
        "pound" => "\u{00a3}",
        "curren" => "\u{00a4}",
        "yen" => "\u{00a5}",
        "brvbar" => "\u{00a6}",
        "sect" => "\u{00a7}",
        "uml" => "\u{00a8}",
        "copy" => "\u{00a9}",
        "ordf" => "\u{00aa}",
        "laquo" => "\u{00ab}",
        "not" => "\u{00ac}",
        "shy" => "\u{00ad}",
        "reg" => "\u{00ae}",
        "macr" => "\u{00af}",
        "deg" => "\u{00b0}",
        "plusmn" => "\u{00b1}",
        "sup2" => "\u{00b2}",
        "sup3" => "\u{00b3}",
        "acute" => "\u{00b4}",
        "micro" => "\u{00b5}",
        "para" => "\u{00b6}",
        "middot" => "\u{00b7}",
        "cedil" => "\u{00b8}",
        "sup1" => "\u{00b9}",
        "ordm" => "\u{00ba}",
        "raquo" => "\u{00bb}",
        "frac14" => "\u{00bc}",
        "frac12" => "\u{00bd}",
        "frac34" => "\u{00be}",
        "iquest" => "\u{00bf}",
        "Agrave" => "\u{00c0}",
        "Aacute" => "\u{00c1}",
        "Acirc" => "\u{00c2}",
        "Atilde" => "\u{00c3}",
        "Auml" => "\u{00c4}",
        "Aring" => "\u{00c5}",
        "AElig" => "\u{00c6}",
        "Ccedil" => "\u{00c7}",
        "Egrave" => "\u{00c8}",
        "Eacute" => "\u{00c9}",
        "Ecirc" => "\u{00ca}",
        "Euml" => "\u{00cb}",
        "Igrave" => "\u{00cc}",
        "Iacute" => "\u{00cd}",
        "Icirc" => "\u{00ce}",
        "Iuml" => "\u{00cf}",
        "ETH" => "\u{00d0}",
        "Ntilde" => "\u{00d1}",
        "Ograve" => "\u{00d2}",
        "Oacute" => "\u{00d3}",
        "Ocirc" => "\u{00d4}",
        "Otilde" => "\u{00d5}",
        "Ouml" => "\u{00d6}",
        "times" => "\u{00d7}",
        "Oslash" => "\u{00d8}",
        "Ugrave" => "\u{00d9}",
        "Uacute" => "\u{00da}",
        "Ucirc" => "\u{00db}",
        "Uuml" => "\u{00dc}",
        "Yacute" => "\u{00dd}",
        "THORN" => "\u{00de}",
        "szlig" => "\u{00df}",
        "agrave" => "\u{00e0}",
        "aacute" => "\u{00e1}",
        "acirc" => "\u{00e2}",
        "atilde" => "\u{00e3}",
        "auml" => "\u{00e4}",
        "aring" => "\u{00e5}",
        "aelig" => "\u{00e6}",
        "ccedil" => "\u{00e7}",
        "egrave" => "\u{00e8}",
        "eacute" => "\u{00e9}",
        "ecirc" => "\u{00ea}",
        "euml" => "\u{00eb}",
        "igrave" => "\u{00ec}",
        "iacute" => "\u{00ed}",
        "icirc" => "\u{00ee}",
        "iuml" => "\u{00ef}",
        "eth" => "\u{00f0}",
        "ntilde" => "\u{00f1}",
        "ograve" => "\u{00f2}",
        "oacute" => "\u{00f3}",
        "ocirc" => "\u{00f4}",
        "otilde" => "\u{00f5}",
        "ouml" => "\u{00f6}",
        "divide" => "\u{00f7}",
        "oslash" => "\u{00f8}",
        "ugrave" => "\u{00f9}",
        "uacute" => "\u{00fa}",
        "ucirc" => "\u{00fb}",
        "uuml" => "\u{00fc}",
        "yacute" => "\u{00fd}",
        "thorn" => "\u{00fe}",
        "yuml" => "\u{00ff}",
        "ndash" => "\u{2013}",
        "mdash" => "\u{2014}",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "ldquo" => "\u{201c}",
        "rdquo" => "\u{201d}",
        "bull" => "\u{2022}",
        "hellip" => "\u{2026}",
        "prime" => "\u{2032}",
        "trademark" => "\u{2122}",
        "euro" => "\u{20ac}",
        "larr" => "\u{2190}",
        "rarr" => "\u{2192}",
        "harr" => "\u{2194}",
        "le" => "\u{2264}",
        "ge" => "\u{2265}",
        "ne" => "\u{2260}",
        "hearts" => "\u{2665}",
        _ => return None,
    };
    Some(value)
}

/// Named references accepted without a trailing semicolon (legacy subset).
pub fn decode_named_legacy(name: &str) -> Option<&'static str> {
    match name {
        "amp" | "lt" | "gt" | "quot" | "nbsp" | "copy" | "reg" => decode_named(name),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_common_entities() {
        assert_eq!(decode_named("amp"), Some("&"));
        assert_eq!(decode_named("eacute"), Some("\u{00e9}"));
        assert_eq!(decode_named("hellip"), Some("\u{2026}"));
        assert_eq!(decode_named("NOPE"), None);
        assert_eq!(decode_named("AMP"), None);
    }
}
