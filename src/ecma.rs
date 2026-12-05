//! Translating JSON Schema `pattern`s (ECMAScript regular expressions) into Rust `regex`
//! syntax with the same meaning.
//!
//! Patterns are read as ECMAScript with the `u` (Unicode) flag, as most JSON Schema
//! validators do (Ajv by default): `\p{L}` and `\u{1F600}` are Unicode escapes, `.` matches a
//! whole code point, and only syntax characters may be escaped.
//!
//! Several things compile in both dialects but mean different things, and are rewritten:
//!
//! - `\d` and `\w` are ASCII in ECMAScript but Unicode in Rust (`١` is a `\d` in Rust).
//! - `\s` is a fixed ECMAScript whitespace set (with U+FEFF, without U+0085).
//! - `.` excludes `\n`, `\r`, U+2028 and U+2029 in ECMAScript; Rust's `.` only excludes `\n`.
//! - `\b` follows ECMAScript's ASCII `\w`.
//! - Inside a class, Rust treats `&&`, `~~` and `[` as set operations or nesting.
//! - `[]` matches nothing and `[^]` matches anything in ECMAScript.
//!
//! Anything ECMAScript doesn't allow (Rust-only syntax such as `(?i)` or `a++`), or that Rust
//! can't express (lookaround, backreferences), is reported instead of guessed at.

/// ECMAScript's `\s`: WhiteSpace and LineTerminator characters.
const SPACE: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

/// ECMAScript's `General_Category` values (ECMA-262, table "Value aliases and canonical
/// values for the Unicode property General_Category").
const GENERAL_CATEGORIES: &[&str] = &[
    "C",
    "Other",
    "Cc",
    "Control",
    "cntrl",
    "Cf",
    "Format",
    "Cn",
    "Unassigned",
    "Co",
    "Private_Use",
    "Cs",
    "Surrogate",
    "L",
    "Letter",
    "LC",
    "Cased_Letter",
    "Ll",
    "Lowercase_Letter",
    "Lm",
    "Modifier_Letter",
    "Lo",
    "Other_Letter",
    "Lt",
    "Titlecase_Letter",
    "Lu",
    "Uppercase_Letter",
    "M",
    "Mark",
    "Combining_Mark",
    "Mc",
    "Spacing_Mark",
    "Me",
    "Enclosing_Mark",
    "Mn",
    "Nonspacing_Mark",
    "N",
    "Number",
    "Nd",
    "Decimal_Number",
    "digit",
    "Nl",
    "Letter_Number",
    "No",
    "Other_Number",
    "P",
    "Punctuation",
    "punct",
    "Pc",
    "Connector_Punctuation",
    "Pd",
    "Dash_Punctuation",
    "Pe",
    "Close_Punctuation",
    "Pf",
    "Final_Punctuation",
    "Pi",
    "Initial_Punctuation",
    "Po",
    "Other_Punctuation",
    "Ps",
    "Open_Punctuation",
    "S",
    "Symbol",
    "Sc",
    "Currency_Symbol",
    "Sk",
    "Modifier_Symbol",
    "Sm",
    "Math_Symbol",
    "So",
    "Other_Symbol",
    "Z",
    "Separator",
    "Zl",
    "Line_Separator",
    "Zp",
    "Paragraph_Separator",
    "Zs",
    "Space_Separator",
];

/// ECMAScript's binary Unicode properties and their aliases (ECMA-262, table "Binary Unicode
/// property aliases and their canonical property names").
const BINARY_PROPERTIES: &[&str] = &[
    "ASCII",
    "ASCII_Hex_Digit",
    "AHex",
    "Alphabetic",
    "Alpha",
    "Any",
    "Assigned",
    "Bidi_Control",
    "Bidi_C",
    "Bidi_Mirrored",
    "Bidi_M",
    "Case_Ignorable",
    "CI",
    "Cased",
    "Changes_When_Casefolded",
    "CWCF",
    "Changes_When_Casemapped",
    "CWCM",
    "Changes_When_Lowercased",
    "CWL",
    "Changes_When_NFKC_Casefolded",
    "CWKCF",
    "Changes_When_Titlecased",
    "CWT",
    "Changes_When_Uppercased",
    "CWU",
    "Dash",
    "Default_Ignorable_Code_Point",
    "DI",
    "Deprecated",
    "Dep",
    "Diacritic",
    "Dia",
    "Emoji",
    "Emoji_Component",
    "EComp",
    "Emoji_Modifier",
    "EMod",
    "Emoji_Modifier_Base",
    "EBase",
    "Emoji_Presentation",
    "EPres",
    "Extended_Pictographic",
    "ExtPict",
    "Extender",
    "Ext",
    "Grapheme_Base",
    "Gr_Base",
    "Grapheme_Extend",
    "Gr_Ext",
    "Hex_Digit",
    "Hex",
    "IDS_Binary_Operator",
    "IDSB",
    "IDS_Trinary_Operator",
    "IDST",
    "ID_Continue",
    "IDC",
    "ID_Start",
    "IDS",
    "Ideographic",
    "Ideo",
    "Join_Control",
    "Join_C",
    "Logical_Order_Exception",
    "LOE",
    "Lowercase",
    "Lower",
    "Math",
    "Noncharacter_Code_Point",
    "NChar",
    "Pattern_Syntax",
    "Pat_Syn",
    "Pattern_White_Space",
    "Pat_WS",
    "Quotation_Mark",
    "QMark",
    "Radical",
    "Regional_Indicator",
    "RI",
    "Sentence_Terminal",
    "STerm",
    "Soft_Dotted",
    "SD",
    "Terminal_Punctuation",
    "Term",
    "Unified_Ideograph",
    "UIdeo",
    "Uppercase",
    "Upper",
    "Variation_Selector",
    "VS",
    "White_Space",
    "space",
    "XID_Continue",
    "XIDC",
    "XID_Start",
    "XIDS",
];

/// Script names and codes ECMAScript accepts in `Script=` / `Script_Extensions=` (Unicode
/// `PropertyValueAliases.txt`, `sc` entries, Unicode 18.0). Exact spelling: Rust's regex
/// would also take `GREEK` or `G_reek`.
const SCRIPTS: &[&str] = &[
    "Adlam",
    "Adlm",
    "Aghb",
    "Ahom",
    "Anatolian_Hieroglyphs",
    "Arab",
    "Arabic",
    "Armenian",
    "Armi",
    "Armn",
    "Avestan",
    "Avst",
    "Bali",
    "Balinese",
    "Bamu",
    "Bamum",
    "Bass",
    "Bassa_Vah",
    "Batak",
    "Batk",
    "Beng",
    "Bengali",
    "Berf",
    "Beria_Erfe",
    "Bhaiksuki",
    "Bhks",
    "Bopo",
    "Bopomofo",
    "Brah",
    "Brahmi",
    "Brai",
    "Braille",
    "Bugi",
    "Buginese",
    "Buhd",
    "Buhid",
    "Cakm",
    "Canadian_Aboriginal",
    "Cans",
    "Cari",
    "Carian",
    "Caucasian_Albanian",
    "Chakma",
    "Cham",
    "Cher",
    "Cherokee",
    "Chorasmian",
    "Chrs",
    "Common",
    "Copt",
    "Coptic",
    "Cpmn",
    "Cprt",
    "Cuneiform",
    "Cypriot",
    "Cypro_Minoan",
    "Cyrillic",
    "Cyrl",
    "Deseret",
    "Deva",
    "Devanagari",
    "Diak",
    "Dives_Akuru",
    "Dogr",
    "Dogra",
    "Dsrt",
    "Dupl",
    "Duployan",
    "Egyp",
    "Egyptian_Hieroglyphs",
    "Elba",
    "Elbasan",
    "Elym",
    "Elymaic",
    "Ethi",
    "Ethiopic",
    "Gara",
    "Garay",
    "Geor",
    "Georgian",
    "Glag",
    "Glagolitic",
    "Gong",
    "Gonm",
    "Goth",
    "Gothic",
    "Gran",
    "Grantha",
    "Greek",
    "Grek",
    "Gujarati",
    "Gujr",
    "Gukh",
    "Gunjala_Gondi",
    "Gurmukhi",
    "Guru",
    "Gurung_Khema",
    "Han",
    "Hang",
    "Hangul",
    "Hani",
    "Hanifi_Rohingya",
    "Hano",
    "Hanunoo",
    "Hatr",
    "Hatran",
    "Hebr",
    "Hebrew",
    "Hira",
    "Hiragana",
    "Hluw",
    "Hmng",
    "Hmnp",
    "Hrkt",
    "Hung",
    "Imperial_Aramaic",
    "Inherited",
    "Inscriptional_Pahlavi",
    "Inscriptional_Parthian",
    "Ital",
    "Java",
    "Javanese",
    "Jurc",
    "Jurchen",
    "Kaithi",
    "Kali",
    "Kana",
    "Kannada",
    "Katakana",
    "Katakana_Or_Hiragana",
    "Kawi",
    "Kayah_Li",
    "Khar",
    "Kharoshthi",
    "Khitan_Small_Script",
    "Khmer",
    "Khmr",
    "Khoj",
    "Khojki",
    "Khudawadi",
    "Kirat_Rai",
    "Kits",
    "Knda",
    "Krai",
    "Kthi",
    "Lana",
    "Lao",
    "Laoo",
    "Latin",
    "Latn",
    "Lepc",
    "Lepcha",
    "Limb",
    "Limbu",
    "Lina",
    "Linb",
    "Linear_A",
    "Linear_B",
    "Lisu",
    "Lyci",
    "Lycian",
    "Lydi",
    "Lydian",
    "Mahajani",
    "Mahj",
    "Maka",
    "Makasar",
    "Malayalam",
    "Mand",
    "Mandaic",
    "Mani",
    "Manichaean",
    "Marc",
    "Marchen",
    "Masaram_Gondi",
    "Medefaidrin",
    "Medf",
    "Meetei_Mayek",
    "Mend",
    "Mende_Kikakui",
    "Merc",
    "Mero",
    "Meroitic_Cursive",
    "Meroitic_Hieroglyphs",
    "Miao",
    "Mlym",
    "Modi",
    "Mong",
    "Mongolian",
    "Mro",
    "Mroo",
    "Mtei",
    "Mult",
    "Multani",
    "Myanmar",
    "Mymr",
    "Nabataean",
    "Nag_Mundari",
    "Nagm",
    "Nand",
    "Nandinagari",
    "Narb",
    "Nbat",
    "New_Tai_Lue",
    "Newa",
    "Nko",
    "Nkoo",
    "Nshu",
    "Nushu",
    "Nyiakeng_Puachue_Hmong",
    "Ogam",
    "Ogham",
    "Ol_Chiki",
    "Ol_Onal",
    "Olck",
    "Old_Hungarian",
    "Old_Italic",
    "Old_North_Arabian",
    "Old_Permic",
    "Old_Persian",
    "Old_Sogdian",
    "Old_South_Arabian",
    "Old_Turkic",
    "Old_Uyghur",
    "Onao",
    "Oriya",
    "Orkh",
    "Orya",
    "Osage",
    "Osge",
    "Osma",
    "Osmanya",
    "Ougr",
    "Pahawh_Hmong",
    "Palm",
    "Palmyrene",
    "Pau_Cin_Hau",
    "Pauc",
    "Pcun",
    "Perm",
    "Phag",
    "Phags_Pa",
    "Phli",
    "Phlp",
    "Phnx",
    "Phoenician",
    "Plrd",
    "Proto_Cuneiform",
    "Prti",
    "Psalter_Pahlavi",
    "Qaac",
    "Qaai",
    "Rejang",
    "Rjng",
    "Rohg",
    "Runic",
    "Runr",
    "Samaritan",
    "Samr",
    "Sarb",
    "Saur",
    "Saurashtra",
    "Seal",
    "Sgnw",
    "Sharada",
    "Shavian",
    "Shaw",
    "Shrd",
    "Sidd",
    "Siddham",
    "Sidetic",
    "Sidt",
    "SignWriting",
    "Sind",
    "Sinh",
    "Sinhala",
    "Sogd",
    "Sogdian",
    "Sogo",
    "Sora",
    "Sora_Sompeng",
    "Soyo",
    "Soyombo",
    "Sund",
    "Sundanese",
    "Sunu",
    "Sunuwar",
    "Sylo",
    "Syloti_Nagri",
    "Syrc",
    "Syriac",
    "Tagalog",
    "Tagb",
    "Tagbanwa",
    "Tai_Le",
    "Tai_Tham",
    "Tai_Viet",
    "Tai_Yo",
    "Takr",
    "Takri",
    "Tale",
    "Talu",
    "Tamil",
    "Taml",
    "Tang",
    "Tangsa",
    "Tangut",
    "Tavt",
    "Tayo",
    "Telu",
    "Telugu",
    "Tfng",
    "Tglg",
    "Thaa",
    "Thaana",
    "Thai",
    "Tibetan",
    "Tibt",
    "Tifinagh",
    "Tirh",
    "Tirhuta",
    "Tnsa",
    "Todhri",
    "Todr",
    "Tolong_Siki",
    "Tols",
    "Toto",
    "Tulu_Tigalari",
    "Tutg",
    "Ugar",
    "Ugaritic",
    "Unknown",
    "Vai",
    "Vaii",
    "Vith",
    "Vithkuqi",
    "Wancho",
    "Wara",
    "Warang_Citi",
    "Wcho",
    "Xpeo",
    "Xsux",
    "Yezi",
    "Yezidi",
    "Yi",
    "Yiii",
    "Zanabazar_Square",
    "Zanb",
    "Zinh",
    "Zyyy",
    "Zzzz",
];

/// The Rust equivalent of an ECMAScript pattern, or why there isn't one.
pub fn translate(pattern: &str) -> Result<String, String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut i = 0;
    let mut in_class = false;
    // Inside a class: whether the previous item was a shorthand class (`\d`), which can't be
    // a range endpoint, and whether the previous character was a range `-`.
    let mut after_shorthand = false;
    // Inside a class: members so far, and whether the last `-` was a range operator.
    let mut class_members = 0usize;
    let mut range_dash = false;
    // Inside a class: whether the previous member ended a range (`a-z`); a `-` right after
    // one is a literal (`[a-z-\d]`).
    let mut range_completed = false;
    // Outside a class: whether the previous token was a quantifier (for `a++`, `a*+`).
    let mut after_quantifier = false;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        i += 1;
        if in_class {
            let was_shorthand = std::mem::take(&mut after_shorthand);
            let after_range_dash = std::mem::take(&mut range_dash);
            let after_range_end = std::mem::take(&mut range_completed);
            class_members += 1;
            match c {
                ']' => {
                    in_class = false;
                    out.push(']');
                }
                '\\' => {
                    let Some(e) = next else {
                        return Err("ends with a lone backslash".into());
                    };
                    i += 1;
                    let range_before = after_range_dash;
                    match e {
                        'd' | 'w' | 's' => {
                            if range_before
                                || chars.get(i) == Some(&'-') && chars.get(i + 1) != Some(&']')
                            {
                                return Err(format!("`\\{e}` can't be a range endpoint"));
                            }
                            out.push_str(match e {
                                'd' => "0-9",
                                'w' => "A-Za-z0-9_",
                                _ => SPACE,
                            });
                            after_shorthand = true;
                        }
                        'D' | 'W' | 'S' => {
                            return Err(format!(
                                "`\\{e}` inside a character class isn't supported"
                            ));
                        }
                        'b' => out.push_str(r"\x08"),
                        _ => push_escape(e, true, &chars, &mut i, &mut out)?,
                    }
                }
                // A `-` first in the class or last before `]` is a literal.
                '-' if class_members == 1 || next == Some(']') || after_range_end => {
                    out.push_str("\\-")
                }
                '-' if was_shorthand => {
                    return Err("a shorthand class can't start a range".into());
                }
                '-' if next == Some('-') => {
                    return Err("`--` inside a character class isn't supported".into());
                }
                '-' => {
                    range_dash = true;
                    out.push('-');
                }
                '[' | '&' | '~' => {
                    out.push('\\');
                    out.push(c);
                }
                _ => out.push(c),
            }
            // The member after a range dash completes the range.
            if after_range_dash && in_class {
                range_completed = true;
            }
            continue;
        }
        let was_quantifier = std::mem::take(&mut after_quantifier);
        match c {
            '\\' => {
                let Some(e) = next else {
                    return Err("ends with a lone backslash".into());
                };
                i += 1;
                match e {
                    'd' => out.push_str("[0-9]"),
                    'D' => out.push_str("[^0-9]"),
                    'w' => out.push_str("[A-Za-z0-9_]"),
                    'W' => out.push_str("[^A-Za-z0-9_]"),
                    's' => out.push_str(&format!("[{SPACE}]")),
                    'S' => out.push_str(&format!("[^{SPACE}]")),
                    'b' => out.push_str(r"(?-u:\b)"),
                    'B' => out.push_str(r"(?-u:\B)"),
                    '1'..='9' | 'k' => return Err("backreferences aren't supported".into()),
                    _ => push_escape(e, false, &chars, &mut i, &mut out)?,
                }
            }
            '[' => {
                // `[]` matches nothing and `[^]` matches anything in ECMAScript.
                if next == Some(']') {
                    out.push_str(r"[^\x00-\x{10FFFF}]");
                    i += 1;
                } else if next == Some('^') && chars.get(i + 1) == Some(&']') {
                    out.push_str("(?s:.)");
                    i += 2;
                } else {
                    in_class = true;
                    class_members = 0;
                    out.push('[');
                    if next == Some('^') {
                        out.push('^');
                        i += 1;
                    }
                    // A `]` right after the opening bracket ends the class in ECMAScript
                    // (handled above); anything else is an ordinary first member.
                }
            }
            '.' => out.push_str(r"[^\n\r\x{2028}\x{2029}]"),
            '(' if next == Some('?') => {
                let rest: String = chars[i..].iter().take(3).collect();
                if rest.starts_with("?=")
                    || rest.starts_with("?!")
                    || rest.starts_with("?<=")
                    || rest.starts_with("?<!")
                {
                    return Err("look-around isn't supported".into());
                }
                let named = rest.starts_with("?<")
                    && chars
                        .get(i + 2)
                        .is_some_and(|c| c.is_ascii_alphabetic() || *c == '_' || *c == '$');
                if !(rest.starts_with("?:") || named) {
                    return Err("`(?` here isn't ECMAScript syntax".into());
                }
                out.push('(');
            }
            '*' | '+' | '?' | '{' => {
                // A lazy `?` is consumed with its quantifier below, so any quantifier here
                // (`a**`, `a++`, `a*??`) repeats a quantifier, which ECMAScript rejects.
                if was_quantifier {
                    return Err("a quantifier can't follow a quantifier".into());
                }
                if c == '{' {
                    // Copy the whole `{n,m}`; with the `u` flag a lone `{` is an error anyway.
                    let close = chars[i..]
                        .iter()
                        .position(|&ch| ch == '}')
                        .ok_or("unterminated `{` quantifier")?;
                    let body: String = chars[i..i + close].iter().collect();
                    if body.is_empty() || !body.chars().all(|ch| ch.is_ascii_digit() || ch == ',') {
                        return Err("`{` must start a quantifier".into());
                    }
                    out.push('{');
                    out.push_str(&body);
                    out.push('}');
                    i += close + 1;
                } else {
                    out.push(c);
                }
                // `+?`, `*?`, `??` and `}?` are lazy quantifiers; the `?` is part of them.
                if chars.get(i) == Some(&'?') {
                    out.push('?');
                    i += 1;
                }
                after_quantifier = true;
            }
            _ => out.push(c),
        }
    }
    if in_class {
        return Err("unterminated character class".into());
    }
    regex::Regex::new(&out).map_err(|e| {
        e.to_string()
            .lines()
            .last()
            .unwrap_or_default()
            .trim()
            .to_string()
    })?;
    Ok(out)
}

/// The escapes ECMAScript (with `u`) allows besides `\d \w \s \b` and their negations.
fn push_escape(
    e: char,
    in_class: bool,
    chars: &[char],
    i: &mut usize,
    out: &mut String,
) -> Result<(), String> {
    match e {
        't' | 'n' | 'r' | 'v' | 'f' => {
            out.push('\\');
            out.push(e);
        }
        '0' if !chars.get(*i).is_some_and(char::is_ascii_digit) => out.push_str(r"\x00"),
        'c' => {
            let letter = chars
                .get(*i)
                .filter(|c| c.is_ascii_alphabetic())
                .ok_or("`\\c` needs a letter")?;
            *i += 1;
            out.push_str(&format!(r"\x{:02X}", (*letter as u32) % 32));
        }
        'x' => {
            let hex: String = chars
                .get(*i..*i + 2)
                .ok_or("`\\x` needs two hex digits")?
                .iter()
                .collect();
            if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err("`\\x` needs two hex digits".into());
            }
            *i += 2;
            out.push_str(&format!(r"\x{hex}"));
        }
        'u' if chars.get(*i) == Some(&'{') => {
            let close = chars[*i..]
                .iter()
                .position(|&c| c == '}')
                .ok_or("unterminated `\\u{`")?;
            let hex: String = chars[*i + 1..*i + close].iter().collect();
            *i += close + 1;
            out.push_str(&format!(r"\x{{{hex}}}"));
        }
        'u' => {
            let hex: String = chars
                .get(*i..*i + 4)
                .ok_or("`\\u` needs four hex digits")?
                .iter()
                .collect();
            if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err("`\\u` needs four hex digits".into());
            }
            *i += 4;
            let code = u32::from_str_radix(&hex, 16).unwrap();
            if (0xD800..=0xDFFF).contains(&code) {
                return Err(
                    "surrogate escapes (`\\uD83D`) aren't supported; use `\\u{1F600}`".into(),
                );
            }
            out.push_str(&format!(r"\x{{{hex}}}"));
        }
        'p' | 'P' => {
            if chars.get(*i) != Some(&'{') {
                return Err(format!("`\\{e}` needs a `{{...}}` property"));
            }
            let close = chars[*i..]
                .iter()
                .position(|&c| c == '}')
                .ok_or("unterminated `\\p{`")?;
            let name: String = chars[*i + 1..*i + close].iter().collect();
            *i += close + 1;
            // ECMAScript allows `Name=Value` (e.g. `Script=Greek`), general categories and a
            // fixed set of binary properties; a bare script name (`Greek`) is an error there
            // even though Rust would accept it.
            // ECMAScript accepts exactly the names in its spec: general categories, a fixed
            // set of binary properties, and `General_Category=`/`Script=`/`Script_Extensions=`
            // (or `gc=`/`sc=`/`scx=`) values. Rust is laxer (`L_etter`, `Hyphen`, bare
            // `Greek`), so names are checked against ECMAScript's lists, not Rust's.
            let valid = match name.split_once('=') {
                Some(("General_Category" | "gc", value)) => GENERAL_CATEGORIES.contains(&value),
                Some(("Script" | "sc" | "Script_Extensions" | "scx", value)) => {
                    SCRIPTS.contains(&value)
                }
                Some(_) => false,
                None => {
                    GENERAL_CATEGORIES.contains(&name.as_str())
                        || BINARY_PROPERTIES.contains(&name.as_str())
                }
            };
            if !valid {
                return Err(format!(
                    "`\\{e}{{{name}}}` isn't a property ECMAScript knows; write `Script={name}` for a script"
                ));
            }
            out.push_str(&format!(r"\{e}{{{name}}}"));
        }
        // Syntax characters and `/` may be escaped; with `u`, nothing else may.
        // `-` may only be escaped inside a class.
        '-' if !in_class => return Err("`\\-` is only valid inside a character class".into()),
        '^' | '$' | '\\' | '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|'
        | '/' | '-' => {
            out.push('\\');
            out.push(e);
        }
        other => return Err(format!("`\\{other}` isn't a valid ECMAScript escape")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::translate;

    fn matches(pattern: &str, text: &str) -> bool {
        regex::Regex::new(&translate(pattern).unwrap())
            .unwrap()
            .is_match(text)
    }

    #[test]
    fn ascii_classes_like_ecmascript() {
        assert!(matches(r"^\d+$", "123"));
        assert!(
            !matches(r"^\d+$", "١٢٣"),
            "Arabic-Indic digits aren't ECMAScript \\d"
        );
        assert!(!matches(r"^\w+$", "café"));
        assert!(matches(r"^[\d_]+$", "1_2"));
        assert!(!matches(r"^[\w]+$", "é"));
    }

    #[test]
    fn whitespace_like_ecmascript() {
        assert!(matches(r"^\s$", "\u{FEFF}"));
        assert!(!matches(r"^\s$", "\u{85}"));
        assert!(matches(r"^\S$", "\u{85}"));
        assert!(matches(r"^[\s]$", "\u{3000}"));
    }

    #[test]
    fn dot_excludes_all_line_terminators() {
        assert!(matches("^.$", "a"));
        assert!(
            matches("^.$", "😀"),
            "with the u flag a code point is one character"
        );
        assert!(!matches("^.$", "\r"));
        assert!(!matches("^.$", "\u{2028}"));
        assert!(matches("^[.]$", "."));
    }

    #[test]
    fn class_syntax_like_ecmascript() {
        assert!(matches("^[a&&b]$", "&"));
        assert!(matches("^[[a]$", "["));
        assert!(matches("^[a~~b]$", "~"));
        assert!(!matches("^[]$", "a"), "[] matches nothing");
        assert!(matches("^[^]$", "\n"), "[^] matches anything");
        assert!(matches(r"^[\b]$", "\u{8}"), "[\\b] is backspace");
    }

    #[test]
    fn escapes() {
        assert!(matches(r"^\cA$", "\u{1}"));
        assert!(matches(r"^\0$", "\0"));
        assert!(matches(r"^\x41\u0042\u{43}$", "ABC"));
        assert!(matches(r"^\p{L}+$", "Ünïcödé"));
        assert!(matches(r"^a\/b$", "a/b"));
        assert!(matches(r"^(?<year>\d{4})-(?:\d{2})$", "2026-12"));
        assert!(matches(r"^a+?b*?$", "aab"));
    }

    #[test]
    fn non_ecmascript_or_unsupported_is_reported() {
        for pattern in [
            "^(?!admin).*$",
            r"(a)\1",
            r"[\D]",
            "[abc",
            "(?i)a",
            "(?P<n>a)",
            "^a++$",
            r"^[\w-a]$",
            r"^[a-\d]$",
            r"\a",
            "^a{$",
            r"\uD83D\uDE00",
            "^a*??$",
            r"^\p{Greek}+$",
            r"^\-$",
            r"^\p{L_etter}$",
            r"^\p{Uppercaseletter}$",
            r"^\p{Hyphen}$",
            r"^\p{Other_Alphabetic}$",
            r"^\p{letter}$",
            r"^\p{Foo=Bar}$",
            r"^\p{Script=greek}$",
            r"^\p{Script=G_reek}$",
            r"^\p{Script=GREEK}$",
            r"^\P{scx=Gre_ek}$",
            r"^\p{gc=Letterz}$",
        ] {
            assert!(translate(pattern).is_err(), "{pattern} should be reported");
        }
    }

    #[test]
    fn everyday_patterns() {
        assert!(matches(
            r"^[a-zA-Z0-9_.-]+@[a-z]+\.[a-z]{2,}$",
            "me@example.org"
        ));
        assert!(matches(r"^[0-9a-f]{16}$", "8056c2e21c000001"));
        assert!(matches(r"^\+?[0-9 ]{7,15}$", "+1 555 1234"));
        assert!(matches(r"\bcat\b", "a cat sat"));
        assert!(matches(r"^[a-z0-9]+(-[a-z0-9]+)*$", "my-slug-2"));
        assert!(matches(r"^[-\d]+$", "-12"), "a leading `-` is a literal");
        assert!(!matches(r"^[-\d]+$", "abc"));
        assert!(matches(r"^[\d-]+$", "1-2"), "so is a trailing one");
        assert!(matches(r"^[a-z-]+$", "a-b"));
        assert!(matches(r"^[a-z0-9-]+$", "my-slug-2"));
        assert!(matches(r"^[\w.-]+$", "file.name-1"));
        assert!(matches(r"^[+-]?\d+$", "-42"));
        assert!(matches(r"^[A-Za-z0-9+/=]+$", "aGVsbG8="));
        assert!(matches(r"^\p{Lu}\p{Ll}+$", "Ana"));
        assert!(
            matches(r"^[a-z-\d]+$", "a-1"),
            "a `-` after a range is a literal"
        );
        assert!(!matches(r"^[a-z-\d]+$", "!"));
        assert!(matches(r"^[a-z-\w]+$", "a-_"));
        assert!(matches(r"^\p{Emoji_Modifier}$", "\u{1F3FB}"));
        assert!(matches(r"^\p{Join_Control}$", "\u{200D}"));
        assert!(matches(r"^\p{Default_Ignorable_Code_Point}$", "\u{AD}"));
        assert!(matches(r"^\p{Letter}+$", "abc"));
        assert!(matches(r"^\p{Script=Greek}\p{sc=Grek}$", "αβ"));
        assert!(matches(r"^\p{gc=Lu}$", "A"));
        assert!(matches(r"^\p{Script=Greek}+$", "αβγ"));
        assert!(matches(r"^[\-]$", "-"), "`\\-` is fine inside a class");
    }
}
