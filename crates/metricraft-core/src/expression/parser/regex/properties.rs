//! Go 1.27.4 Unicode 17 categories, category aliases and scripts, plus
//! Any, Assigned and ASCII. Prometheus 3.17's grafana/regexp and Go's
//! regexp/syntax ignore ASCII case, spaces, underscores and hyphens.

pub(super) fn known(token: &str) -> bool {
    let name = token
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(token);
    let name = name.strip_prefix('^').unwrap_or(name);
    // Check the spelling without allocating or changing the stored pattern.
    let mut key = [0; 32];
    let mut len = 0;
    for byte in name.bytes() {
        if matches!(byte, b' ' | b'_' | b'-') {
            continue;
        }
        if len == key.len() {
            return false;
        }
        key[len] = byte.to_ascii_lowercase();
        len += 1;
    }
    NAMES
        .binary_search_by(|entry| entry.as_bytes().cmp(&key[..len]))
        .is_ok()
}

pub(super) fn posix(name: &str) -> bool {
    const CLASSES: &[&str] = &[
        "alnum", "alpha", "ascii", "blank", "cntrl", "digit", "graph", "lower", "print", "punct",
        "space", "upper", "word", "xdigit",
    ];
    CLASSES.contains(&name.strip_prefix('^').unwrap_or(name))
}

#[rustfmt::skip]
const NAMES: &[&str] = &[
    "adlam", "ahom", "anatolianhieroglyphs", "any", "arabic", "armenian", "ascii", "assigned",
    "avestan", "balinese", "bamum", "bassavah", "batak", "bengali", "beriaerfe", "bhaiksuki",
    "bopomofo", "brahmi", "braille", "buginese", "buhid", "c", "canadianaboriginal", "carian",
    "casedletter", "caucasianalbanian", "cc", "cf", "chakma", "cham", "cherokee", "chorasmian",
    "closepunctuation", "cn", "cntrl", "co", "combiningmark", "common", "connectorpunctuation",
    "control", "coptic", "cs", "cuneiform", "currencysymbol", "cypriot", "cyprominoan",
    "cyrillic", "dashpunctuation", "decimalnumber", "deseret", "devanagari", "digit",
    "divesakuru", "dogra", "duployan", "egyptianhieroglyphs", "elbasan", "elymaic",
    "enclosingmark", "ethiopic", "finalpunctuation", "format", "garay", "georgian", "glagolitic",
    "gothic", "grantha", "greek", "gujarati", "gunjalagondi", "gurmukhi", "gurungkhema", "han",
    "hangul", "hanifirohingya", "hanunoo", "hatran", "hebrew", "hiragana", "imperialaramaic",
    "inherited", "initialpunctuation", "inscriptionalpahlavi", "inscriptionalparthian",
    "javanese", "kaithi", "kannada", "katakana", "kawi", "kayahli", "kharoshthi",
    "khitansmallscript", "khmer", "khojki", "khudawadi", "kiratrai", "l", "lao", "latin", "lc",
    "lepcha", "letter", "letternumber", "limbu", "lineara", "linearb", "lineseparator", "lisu",
    "ll", "lm", "lo", "lowercaseletter", "lt", "lu", "lycian", "lydian", "m", "mahajani",
    "makasar", "malayalam", "mandaic", "manichaean", "marchen", "mark", "masaramgondi",
    "mathsymbol", "mc", "me", "medefaidrin", "meeteimayek", "mendekikakui", "meroiticcursive",
    "meroitichieroglyphs", "miao", "mn", "modi", "modifierletter", "modifiersymbol", "mongolian",
    "mro", "multani", "myanmar", "n", "nabataean", "nagmundari", "nandinagari", "nd", "newa",
    "newtailue", "nko", "nl", "no", "nonspacingmark", "number", "nushu", "nyiakengpuachuehmong",
    "ogham", "olchiki", "oldhungarian", "olditalic", "oldnortharabian", "oldpermic", "oldpersian",
    "oldsogdian", "oldsoutharabian", "oldturkic", "olduyghur", "olonal", "openpunctuation",
    "oriya", "osage", "osmanya", "other", "otherletter", "othernumber", "otherpunctuation",
    "othersymbol", "p", "pahawhhmong", "palmyrene", "paragraphseparator", "paucinhau", "pc", "pd",
    "pe", "pf", "phagspa", "phoenician", "pi", "po", "privateuse", "ps", "psalterpahlavi",
    "punct", "punctuation", "rejang", "runic", "s", "samaritan", "saurashtra", "sc", "separator",
    "sharada", "shavian", "siddham", "sidetic", "signwriting", "sinhala", "sk", "sm", "so",
    "sogdian", "sorasompeng", "soyombo", "spaceseparator", "spacingmark", "sundanese", "sunuwar",
    "surrogate", "sylotinagri", "symbol", "syriac", "tagalog", "tagbanwa", "taile", "taitham",
    "taiviet", "taiyo", "takri", "tamil", "tangsa", "tangut", "telugu", "thaana", "thai",
    "tibetan", "tifinagh", "tirhuta", "titlecaseletter", "todhri", "tolongsiki", "toto",
    "tulutigalari", "ugaritic", "unassigned", "uppercaseletter", "vai", "vithkuqi", "wancho",
    "warangciti", "yezidi", "yi", "z", "zanabazarsquare", "zl", "zp", "zs",
];

#[cfg(test)]
mod tests {
    #[test]
    fn property_names_are_unique_and_sorted() {
        assert!(super::NAMES.iter().all(|name| super::known(name)));
        assert!(super::NAMES.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
