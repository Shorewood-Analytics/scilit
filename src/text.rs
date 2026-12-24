//! Comparing words, titles and names the way a reader would: without regard to case, accents,
//! punctuation or plural endings.

use unicode_normalization::UnicodeNormalization;

/// Lower case, accents removed, everything that is not a letter or a digit turned into a space.
#[must_use]
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.nfkd() {
        match c {
            'ß' => out.push_str("ss"),
            'æ' | 'Æ' => out.push_str("ae"),
            'œ' | 'Œ' => out.push_str("oe"),
            'ø' | 'Ø' => out.push('o'),
            'đ' | 'Đ' | 'ð' | 'Ð' => out.push('d'),
            'ł' | 'Ł' => out.push('l'),
            'þ' | 'Þ' => out.push_str("th"),
            // Marks left over after the letters were taken apart.
            '\u{300}'..='\u{36f}' => {}
            c if c.is_alphanumeric() => out.extend(c.to_lowercase()),
            _ => out.push(' '),
        }
    }
    out
}

/// The words of a text, folded.
#[must_use]
pub fn tokens(text: &str) -> Vec<String> {
    fold(text).split_whitespace().map(str::to_owned).collect()
}

/// Plurals that no rule gives.
const IRREGULAR: &[(&str, &str)] = &[
    ("biases", "bias"),
    ("bias", "bias"),
    ("gases", "gas"),
    ("lenses", "lens"),
    ("lens", "lens"),
    ("children", "child"),
    ("women", "woman"),
    ("men", "man"),
    ("mice", "mouse"),
    ("crises", "crisis"),
];

/// Nouns in "-us" whose plural ends in "-uses". "Causes" and "abuses" must not lose their "e".
const US_NOUNS: &[&str] = &[
    "virus",
    "status",
    "focus",
    "campus",
    "bonus",
    "census",
    "consensus",
    "fetus",
    "sinus",
    "uterus",
    "thymus",
    "nexus",
    "apparatus",
    "chorus",
    "surplus",
    "walrus",
    "octopus",
];

/// A word without its plural ending, so that "mindsets" and "mindset" are the same word. It only
/// knows plurals: it never joins two different words such as "organ" and "organisation".
#[must_use]
pub fn stem(word: &str) -> String {
    if !word.is_ascii() {
        return word.to_owned();
    }
    if let Some((_, base)) = IRREGULAR.iter().find(|(plural, _)| *plural == word) {
        return (*base).to_owned();
    }
    let n = word.len();
    let cut = |k: usize| &word[..n - k];
    if n > 4 && word.ends_with("ies") {
        return format!("{}y", cut(3));
    }
    if word.ends_with("yses") || word.ends_with("theses") || word.ends_with("gnoses") {
        return format!("{}is", cut(2));
    }
    if n > 4
        && ["sses", "ches", "shes", "xes", "zes"]
            .iter()
            .any(|e| word.ends_with(e))
    {
        return cut(2).to_owned();
    }
    if word.ends_with("uses") && US_NOUNS.contains(&cut(2)) {
        return cut(2).to_owned();
    }
    if n > 3 && word.ends_with('s') && !["ss", "us", "is"].iter().any(|e| word.ends_with(e)) {
        return cut(1).to_owned();
    }
    word.to_owned()
}

/// The words of a text, folded and stemmed.
#[must_use]
pub fn stems(text: &str) -> Vec<String> {
    fold(text).split_whitespace().map(stem).collect()
}

/// A title reduced to what two spellings of the same title share. Empty when the title is too
/// short to tell works apart.
#[must_use]
pub fn title_key(title: &str) -> String {
    let words = tokens(title);
    let key = words.join(" ");
    if words.len() >= 3 && key.len() >= 16 {
        key
    } else {
        String::new()
    }
}

/// Whether `needle` occurs in `hay` as a run of whole words.
#[must_use]
pub fn has_phrase(hay: &[String], needle: &[String]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// How well the words a person typed fit a full name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct NameFit {
    /// Typed words that equal a part of the name.
    pub whole: usize,
    /// Typed letters that stand for a part of the name.
    pub initials: usize,
    /// Parts of the name that nothing typed stands for; fewer is better, so this compares in
    /// reverse.
    pub spare: std::cmp::Reverse<usize>,
}

/// Compares typed words such as `carol s dweck`, `dweck cs` or `c dweck` with a full name such as
/// "Carol Sorich Dweck". Every typed word must stand for a different part of the name, and the
/// family name must be typed in full.
#[must_use]
pub fn name_fit(typed: &[String], full_name: &str) -> Option<NameFit> {
    let parts = tokens(full_name);
    if typed.is_empty() || parts.is_empty() {
        return None;
    }
    let mut used = vec![false; parts.len()];
    let mut whole = 0;
    let mut initials = 0;
    let mut family = false;
    let mut loose: Vec<&str> = Vec::new();
    for word in typed {
        let free = (0..parts.len()).find(|&i| !used[i] && parts[i] == *word && word.len() > 1);
        if let Some(i) = free {
            used[i] = true;
            whole += 1;
            family |= i == parts.len() - 1;
        } else {
            loose.push(word);
        }
    }
    for word in loose {
        // One to three letters that are not a part of the name: one initial each.
        if word.chars().count() > 3 || !word.chars().all(char::is_alphabetic) {
            return None;
        }
        for letter in word.chars() {
            let free = (0..parts.len()).find(|&i| !used[i] && parts[i].starts_with(letter))?;
            used[free] = true;
            initials += 1;
        }
    }
    // "carol s" must not pass for "Carol Stanley": the family name has to be there in full. A name
    // typed as two whole words passes either way round, as with "wang wei".
    let enough = family || whole >= 2;
    let long = typed.iter().any(|w| w.chars().count() >= 3);
    (enough && long).then(|| NameFit {
        whole,
        initials,
        spare: std::cmp::Reverse(used.iter().filter(|u| !**u).count()),
    })
}

/// Shortens a text for display to at most `max` characters, at a word boundary where possible.
#[must_use]
pub fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > max / 2 => &cut[..i],
        _ => &cut,
    };
    format!("{}…", cut.trim_end_matches([',', ';', ':', ' ']))
}

/// Markup that services leave in titles and abstracts.
const TAGS: &[&str] = &[
    "i",
    "b",
    "em",
    "strong",
    "sub",
    "sup",
    "sc",
    "scp",
    "p",
    "br",
    "span",
    "div",
    "title",
    "sec",
    "bold",
    "italic",
    "u",
    "a",
    "font",
    "small",
    "inf",
    "tt",
    "ul",
    "ol",
    "li",
    "h1",
    "h2",
    "h3",
    "h4",
    "label",
    "abstract",
    "list",
    "list-item",
    "inline-formula",
    "ext-link",
    "xref",
];

/// The length of a markup tag at the start of `rest`, which begins with "<". Text such as
/// "p < 0.05" or "a<b" is not a tag.
fn tag_len(rest: &str) -> Option<usize> {
    let end = rest.char_indices().take(120).find(|(_, c)| *c == '>')?.0;
    let inner = rest[1..end].trim_start_matches('/').trim_end_matches('/');
    let (name, more) = inner.split_once(char::is_whitespace).unwrap_or((inner, ""));
    let name = name.to_ascii_lowercase();
    let known = name.starts_with("jats:") || name.starts_with("mml:") || TAGS.contains(&&*name);
    // What follows the name of a tag is written name="value". In "a<b and c>d" it is not.
    let attributes = more.trim().is_empty() || more.contains('=');
    (known && attributes).then_some(end + 1)
}

/// Text from a service made safe to print and store: no control characters, runs of blanks
/// joined, and no markup tags such as `<i>` or `<jats:p>`.
#[must_use]
pub fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = true;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '<'
            && let Some(n) = tag_len(rest)
        {
            rest = &rest[n..];
            continue;
        }
        rest = &rest[c.len_utf8()..];
        if c.is_whitespace() || c.is_control() {
            if !blank {
                out.push(' ');
                blank = true;
            }
        } else {
            out.push(c);
            blank = false;
        }
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(s: &str) -> Vec<String> {
        tokens(s)
    }

    #[test]
    fn folds_case_accents_and_punctuation() {
        assert_eq!(fold("Mind-Set: A View"), "mind set  a view");
        assert_eq!(
            tokens("Żółć Ångström naïve Straße Søren"),
            ["zolc", "angstrom", "naive", "strasse", "soren"]
        );
        assert_eq!(tokens("  Aβ42 & IL-6\t"), ["aβ42", "il", "6"]);
    }

    #[test]
    fn stems_only_plurals() {
        for (word, base) in [
            ("mindsets", "mindset"),
            ("theories", "theory"),
            ("processes", "process"),
            ("classes", "class"),
            ("boxes", "box"),
            ("branches", "branch"),
            ("class", "class"),
            ("analysis", "analysis"),
            ("analyses", "analysis"),
            ("hypotheses", "hypothesis"),
            ("diagnoses", "diagnosis"),
            ("virus", "virus"),
            ("viruses", "virus"),
            ("causes", "cause"),
            ("abuses", "abuse"),
            ("doses", "dose"),
            ("genes", "gene"),
            ("biases", "bias"),
            ("bias", "bias"),
            ("children", "child"),
            ("gas", "gas"),
            ("growth", "growth"),
            ("naïves", "naïves"),
        ] {
            assert_eq!(stem(word), base, "{word}");
        }
    }

    #[test]
    fn a_title_key_ignores_spelling_details() {
        assert_eq!(
            title_key("A Social-Cognitive Approach to Motivation and Personality."),
            title_key("A social–cognitive approach to motivation and personality")
        );
        assert_eq!(title_key("Mindset"), "", "too short to tell works apart");
        assert_eq!(title_key("Editorial"), "");
    }

    #[test]
    fn finds_a_phrase_of_whole_words() {
        let hay = stems("What can be learned from growth mindset controversies?");
        assert!(has_phrase(&hay, &stems("growth mindsets")));
        assert!(!has_phrase(&hay, &stems("mindset growth")));
        assert!(!has_phrase(&hay, &[]));
    }

    #[test]
    fn fits_typed_words_to_a_name() {
        let name = "Carol Sorich Dweck";
        assert!(name_fit(&typed("carol s dweck"), name).is_some());
        assert!(name_fit(&typed("dweck cs"), name).is_some());
        assert!(name_fit(&typed("c dweck"), name).is_some());
        assert!(name_fit(&typed("carol dweck"), name).is_some());
        assert!(name_fit(&typed("dweck"), name).is_some());
        assert!(name_fit(&typed("Dweck, C. S."), name).is_some());
        assert_eq!(name_fit(&typed("carol s dweck growth"), name), None);
        assert_eq!(name_fit(&typed("carol s"), "Carol Stanley"), None);
        assert_eq!(name_fit(&typed("carol s"), "Carol S. North"), None);
        assert_eq!(name_fit(&typed("d c"), name), None, "nothing typed in full");
        assert!(name_fit(&typed("wang wei"), "Wei Wang").is_some());
        assert!(name_fit(&typed("garcia marquez"), "Gabriel García Márquez").is_some());
    }

    #[test]
    fn the_closer_name_fits_better() {
        let exact = name_fit(&typed("carol s dweck"), "Carol S. Dweck");
        let longer = name_fit(&typed("carol s dweck"), "Carol Susan Dweck Smith");
        assert!(exact > longer);
        let full = name_fit(&typed("carol sorich dweck"), "Carol Sorich Dweck");
        assert!(full > name_fit(&typed("c s dweck"), "Carol Sorich Dweck"));
    }

    #[test]
    fn clips_at_a_word() {
        assert_eq!(clip("short", 10), "short");
        assert_eq!(
            clip("Implicit theories of intelligence predict", 24),
            "Implicit theories of…"
        );
        assert_eq!(clip("Abcdefghijklmnop", 8), "Abcdefg…");
    }

    #[test]
    fn tidies_text_from_services() {
        assert_eq!(
            tidy("  A <i>growth</i>\n mindset\u{0}  "),
            "A growth mindset"
        );
        assert_eq!(
            tidy("<jats:p>Results: p < 0.05 and n > 3</jats:p>"),
            "Results: p < 0.05 and n > 3"
        );
        assert_eq!(tidy("a<b and c>d"), "a<b and c>d");
        assert_eq!(tidy("if x<y then z>w"), "if x<y then z>w");
        assert_eq!(tidy("H<sub>2</sub>O <unknown>"), "H2O <unknown>");
        assert_eq!(
            tidy("<span class=\"x\">in</span><br/><jats:p xml:lang=\"en\">p</jats:p>"),
            "inp"
        );
        assert_eq!(tidy("<"), "<");
    }
}
