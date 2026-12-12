//! A small, UI-free search index for things a user picks by typing: effects
//! today, and later the FX Console (C3) and the command palette (C4).
//!
//! An entry has a name, a category, keywords and a description. A query is
//! split into words; **every** word must match somewhere in the entry. Hits
//! are ranked by where the words match: the name beats a keyword, a keyword
//! beats the category, and the category beats the description. Within one
//! field an exact match beats a prefix, a word start and a plain substring.
//!
//! [`Mode::Fuzzy`] also accepts a word whose letters appear in order in the
//! name (`gblur` finds "Gaussian Blur"), ranked below every literal match.
//!
//! The index holds plain strings and has no idea what an entry stands for,
//! so it carries no GPU, FFmpeg or UI code.

/// One searchable thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchEntry {
    /// What the caller uses to find the thing again (an effect type ID, an
    /// action ID). Never matched against.
    pub id: String,
    pub name: String,
    pub category: String,
    /// Extra words that find the entry: synonyms, the plugin vendor.
    pub keywords: Vec<String>,
    pub description: String,
}

/// How strictly words match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// A word must appear as written (case ignored). For a browsing panel.
    #[default]
    Substring,
    /// Like [`Mode::Substring`], and a word may also match as letters in
    /// order inside the name. For quick pickers.
    Fuzzy,
}

/// A search result: the entry's position in the index and its score. Higher
/// scores come first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub index: usize,
    pub score: u32,
}

/// The lowercased form of an entry, made once.
#[derive(Debug, Clone)]
struct Prepared {
    name: String,
    category: String,
    keywords: Vec<String>,
    description: String,
}

/// Entries ready to be searched.
#[derive(Debug, Clone, Default)]
pub struct SearchIndex {
    entries: Vec<SearchEntry>,
    prepared: Vec<Prepared>,
}

impl SearchIndex {
    pub fn new(entries: Vec<SearchEntry>) -> Self {
        let prepared = entries
            .iter()
            .map(|e| Prepared {
                name: e.name.to_lowercase(),
                category: e.category.to_lowercase(),
                keywords: e.keywords.iter().map(|k| k.to_lowercase()).collect(),
                description: e.description.to_lowercase(),
            })
            .collect();
        SearchIndex { entries, prepared }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[SearchEntry] {
        &self.entries
    }

    /// The entry with this `id`.
    pub fn get(&self, id: &str) -> Option<&SearchEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// The entries matching `query`, best first. Equal scores are ordered
    /// by shorter name, then name, then ID, so the order never depends on
    /// how the index was built. A blank query matches everything, ordered
    /// by name (all scores `0`).
    pub fn search(&self, query: &str, mode: Mode) -> Vec<Hit> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut hits: Vec<Hit> = self
            .prepared
            .iter()
            .enumerate()
            .filter_map(|(index, p)| {
                let mut total = 0u32;
                for w in &words {
                    total += word_score(p, w, mode)?;
                }
                Some(Hit {
                    index,
                    score: total,
                })
            })
            .collect();
        hits.sort_by(|a, b| {
            let (ea, eb) = (&self.entries[a.index], &self.entries[b.index]);
            let by_name = || {
                ea.name
                    .to_lowercase()
                    .cmp(&eb.name.to_lowercase())
                    .then_with(|| ea.id.cmp(&eb.id))
            };
            if words.is_empty() {
                return by_name();
            }
            b.score
                .cmp(&a.score)
                .then_with(|| ea.name.chars().count().cmp(&eb.name.chars().count()))
                .then_with(by_name)
        });
        hits
    }

    /// The matching entries themselves, best first.
    pub fn find(&self, query: &str, mode: Mode) -> Vec<&SearchEntry> {
        self.search(query, mode)
            .into_iter()
            .map(|h| &self.entries[h.index])
            .collect()
    }
}

/// Scores of the ways a word can match, highest first. The gaps keep a name
/// match above any keyword match, and so on down.
mod score {
    pub const NAME_EXACT: u32 = 1000;
    pub const NAME_PREFIX: u32 = 800;
    pub const NAME_WORD: u32 = 650;
    pub const NAME_SUBSTRING: u32 = 500;
    pub const KEYWORD_EXACT: u32 = 450;
    pub const KEYWORD_PREFIX: u32 = 400;
    pub const KEYWORD_SUBSTRING: u32 = 300;
    pub const CATEGORY_WORD: u32 = 250;
    pub const CATEGORY_SUBSTRING: u32 = 200;
    /// Best fuzzy score; the worst is [`FUZZY_FLOOR`].
    pub const FUZZY: u32 = 150;
    pub const FUZZY_FLOOR: u32 = 50;
    pub const DESCRIPTION_WORD: u32 = 100;
    pub const DESCRIPTION_SUBSTRING: u32 = 60;
}

/// The best score of `word` (already lowercase) against `p`, or `None`.
fn word_score(p: &Prepared, word: &str, mode: Mode) -> Option<u32> {
    use score::{
        CATEGORY_SUBSTRING, CATEGORY_WORD, DESCRIPTION_SUBSTRING, DESCRIPTION_WORD, FUZZY,
        FUZZY_FLOOR, KEYWORD_EXACT, KEYWORD_PREFIX, KEYWORD_SUBSTRING, NAME_EXACT, NAME_PREFIX,
        NAME_SUBSTRING, NAME_WORD,
    };
    let name = if p.name == word {
        NAME_EXACT
    } else if p.name.starts_with(word) {
        NAME_PREFIX
    } else if starts_a_word(&p.name, word) {
        NAME_WORD
    } else if p.name.contains(word) {
        NAME_SUBSTRING
    } else {
        0
    };
    let keyword = p
        .keywords
        .iter()
        .map(|k| {
            if k == word {
                KEYWORD_EXACT
            } else if k.starts_with(word) {
                KEYWORD_PREFIX
            } else if k.contains(word) {
                KEYWORD_SUBSTRING
            } else {
                0
            }
        })
        .max()
        .unwrap_or(0);
    let category = if starts_a_word(&p.category, word) {
        CATEGORY_WORD
    } else if p.category.contains(word) {
        CATEGORY_SUBSTRING
    } else {
        0
    };
    let description = if starts_a_word(&p.description, word) {
        DESCRIPTION_WORD
    } else if p.description.contains(word) {
        DESCRIPTION_SUBSTRING
    } else {
        0
    };
    // Every score is above zero, so `0` means "no match".
    let literal = name.max(keyword).max(category).max(description);
    if literal > 0 {
        return Some(literal);
    }
    if mode == Mode::Fuzzy {
        // Letters in order inside the name; the tighter the span, the better.
        let span = subsequence_span(&p.name, word)?;
        let extra = u32::try_from(span.saturating_sub(word.chars().count())).unwrap_or(u32::MAX);
        return Some(FUZZY.saturating_sub(extra).max(FUZZY_FLOOR));
    }
    None
}

/// Whether `word` begins a word of `text` (words split at anything that is
/// not a letter or digit).
fn starts_a_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(i, _)| {
        text[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    })
}

/// If the letters of `word` occur in order in `text`, the length (in
/// characters) of the shortest stretch of `text` holding them from the
/// first matched letter, using a greedy scan from each possible start.
fn subsequence_span(text: &str, word: &str) -> Option<usize> {
    let chars: Vec<char> = text.chars().collect();
    let target: Vec<char> = word.chars().collect();
    if target.is_empty() {
        return Some(0);
    }
    let mut best: Option<usize> = None;
    for start in 0..chars.len() {
        if chars[start] != target[0] {
            continue;
        }
        let mut ti = 1;
        let mut end = start;
        for (i, &c) in chars.iter().enumerate().skip(start + 1) {
            if ti == target.len() {
                break;
            }
            if c == target[ti] {
                ti += 1;
                end = i;
            }
        }
        if ti == target.len() {
            let span = end - start + 1;
            best = Some(best.map_or(span, |b| b.min(span)));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str, category: &str, keywords: &[&str], desc: &str) -> SearchEntry {
        SearchEntry {
            id: id.into(),
            name: name.into(),
            category: category.into(),
            keywords: keywords.iter().map(|k| (*k).to_owned()).collect(),
            description: desc.into(),
        }
    }

    fn sample() -> SearchIndex {
        SearchIndex::new(vec![
            entry(
                "blur.gauss",
                "Gaussian Blur",
                "Blur",
                &["soften", "smooth"],
                "Softens the layer evenly.",
            ),
            entry(
                "blur.box",
                "Box Blur",
                "Blur",
                &["soften"],
                "A fast, square blur.",
            ),
            entry(
                "color.invert",
                "Invert",
                "Color",
                &["negative", "reverse"],
                "Flips every colour to its opposite.",
            ),
            entry(
                "color.tint",
                "Tint",
                "Color",
                &["blur-free", "retint"],
                "Maps black and white to two colors.",
            ),
            entry(
                "stylize.glow",
                "Glow",
                "Stylize",
                &["bloom"],
                "Adds a soft halo in the color of the layer; not a blur.",
            ),
        ])
    }

    fn ids(index: &SearchIndex, q: &str, mode: Mode) -> Vec<String> {
        index
            .find(q, mode)
            .into_iter()
            .map(|e| e.id.clone())
            .collect()
    }

    #[test]
    fn a_blank_query_lists_everything_by_name() {
        let i = sample();
        assert_eq!(
            ids(&i, "  ", Mode::Substring),
            [
                "blur.box",
                "blur.gauss",
                "stylize.glow",
                "color.invert",
                "color.tint"
            ]
            .map(String::from)
        );
        assert_eq!(i.search("", Mode::Fuzzy).len(), 5);
        assert!(i.search("", Mode::Substring).iter().all(|h| h.score == 0));
    }

    #[test]
    fn name_beats_keyword_beats_category_beats_description() {
        let i = sample();
        // "blur" is a name word of two entries, a keyword of Tint
        // ("blur-free"), and in the description of Glow.
        assert_eq!(
            ids(&i, "blur", Mode::Substring),
            ["blur.box", "blur.gauss", "color.tint", "stylize.glow"].map(String::from)
        );
    }

    #[test]
    fn matching_is_case_insensitive_and_needs_every_word() {
        let i = sample();
        assert_eq!(ids(&i, "GAUSSIAN", Mode::Substring), ["blur.gauss"]);
        assert_eq!(ids(&i, "blur soften", Mode::Substring).len(), 2);
        assert_eq!(ids(&i, "blur negative", Mode::Substring).len(), 0);
    }

    #[test]
    fn keywords_find_an_entry_the_name_does_not() {
        let i = sample();
        assert_eq!(ids(&i, "bloom", Mode::Substring), ["stylize.glow"]);
        assert_eq!(ids(&i, "negative", Mode::Substring), ["color.invert"]);
        // An exact keyword outranks a keyword substring.
        assert_eq!(
            ids(&i, "soften", Mode::Substring),
            ["blur.box", "blur.gauss"],
            "equal scores: the shorter name first"
        );
    }

    #[test]
    fn the_category_matches() {
        let i = sample();
        assert_eq!(
            ids(&i, "color", Mode::Substring),
            ["color.tint", "color.invert", "stylize.glow"].map(String::from),
            "the category ranks above a description (Glow only mentions it)"
        );
        assert_eq!(ids(&i, "stylize", Mode::Substring), ["stylize.glow"]);
    }

    #[test]
    fn exact_beats_prefix_beats_word_start_beats_substring() {
        let i = SearchIndex::new(vec![
            entry("a", "Zoom", "X", &[], ""),
            entry("b", "Zoomer", "X", &[], ""),
            entry("c", "Radial Zoom", "X", &[], ""),
            entry("d", "Dezoomify", "X", &[], ""),
        ]);
        assert_eq!(ids(&i, "zoom", Mode::Substring), ["a", "b", "c", "d"]);
        let hits = i.search("zoom", Mode::Substring);
        assert!(hits.windows(2).all(|w| w[0].score > w[1].score));
    }

    #[test]
    fn equal_scores_order_by_name_then_id() {
        let i = SearchIndex::new(vec![
            entry("2", "Beta", "X", &[], ""),
            entry("1", "Beta", "X", &[], ""),
            entry("3", "Alpha", "X", &[], ""),
        ]);
        assert_eq!(ids(&i, "", Mode::Substring), ["3", "1", "2"]);
    }

    #[test]
    fn fuzzy_finds_letters_in_order_but_literal_matches_come_first() {
        let i = sample();
        assert_eq!(ids(&i, "gblur", Mode::Substring), Vec::<String>::new());
        assert_eq!(ids(&i, "gblur", Mode::Fuzzy), ["blur.gauss"]);
        // "bx" is only a subsequence of "Box Blur".
        assert_eq!(ids(&i, "bxb", Mode::Fuzzy), ["blur.box"]);
        // A literal match always outranks a fuzzy one.
        let j = SearchIndex::new(vec![
            entry("f", "Film Grain", "X", &[], ""),
            entry("g", "Grain", "X", &[], ""),
        ]);
        assert_eq!(ids(&j, "grain", Mode::Fuzzy), ["g", "f"]);
        // Letters in order inside "Sharp" (a span of five for three letters).
        let tight = i.search("shp", Mode::Fuzzy);
        assert_eq!(tight.len(), 0, "no sample name holds s, h, p in order");
        let k = SearchIndex::new(vec![entry("sr", "Sharp", "X", &[], "")]);
        let hits = k.search("shp", Mode::Fuzzy);
        assert_eq!(hits.len(), 1);
        assert!((score::FUZZY_FLOOR..=score::FUZZY).contains(&hits[0].score));
    }

    #[test]
    fn get_finds_by_id() {
        let i = sample();
        assert_eq!(i.get("color.tint").map(|e| e.name.as_str()), Some("Tint"));
        assert!(i.get("nope").is_none());
        assert_eq!(i.len(), 5);
    }

    #[test]
    fn non_ascii_text_is_matched_without_panicking() {
        let i = SearchIndex::new(vec![entry("e", "Ärger Überblick", "Größe", &["ñandú"], "")]);
        assert_eq!(i.find("über", Mode::Substring).len(), 1);
        assert_eq!(i.find("ñand", Mode::Substring).len(), 1);
        assert_eq!(i.find("aüb", Mode::Fuzzy).len(), 0);
        assert_eq!(i.find("rü", Mode::Fuzzy).len(), 1);
    }
}
