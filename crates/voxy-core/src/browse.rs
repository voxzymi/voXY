//! Finding layers: the timeline's filter and the jump-to-layer ranking.
//!
//! Both are pure functions of a layer list. Neither is a document change:
//! the filter hides rows in the view and the ranking only orders a popup
//! list.

use crate::comp::Composition;
use crate::id::LayerId;
use crate::layer::Layer;

/// Which part of a layer a filter term looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    /// Name, layer type, effect names or label color.
    Any,
    Name,
    Type,
    Effect,
    Label,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Term {
    field: Field,
    /// Lowercase, never empty.
    text: String,
}

/// A layer filter parsed from the text in the timeline's search box.
///
/// The text is split on spaces; a layer must match every term. A plain term
/// matches if it appears (ignoring case) in the layer's name, layer type,
/// the name or type of any of its effects, or its label color name. A term
/// of the form `name:`, `type:`, `fx:` (or `effect:`) and `label:` (or
/// `color:`) looks at one thing only, for example `type:solid fx:blur
/// label:red`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayerFilter {
    terms: Vec<Term>,
}

impl LayerFilter {
    pub fn parse(text: &str) -> Self {
        let terms = text
            .split_whitespace()
            .filter_map(|word| {
                let (field, rest) = match word.split_once(':') {
                    Some((prefix, rest)) => match prefix.to_lowercase().as_str() {
                        "name" => (Field::Name, rest),
                        "type" | "kind" => (Field::Type, rest),
                        "fx" | "effect" => (Field::Effect, rest),
                        "label" | "color" | "colour" => (Field::Label, rest),
                        // Not a known prefix: search for the text as typed.
                        _ => (Field::Any, word),
                    },
                    None => (Field::Any, word),
                };
                (!rest.is_empty()).then(|| Term {
                    field,
                    text: rest.to_lowercase(),
                })
            })
            .collect();
        LayerFilter { terms }
    }

    /// A filter with no terms matches every layer.
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    pub fn matches(&self, layer: &Layer) -> bool {
        self.terms.iter().all(|t| term_matches(t, layer))
    }

    /// The layers of `comp` that pass, in stack order.
    pub fn visible<'a>(&self, comp: &'a Composition) -> Vec<&'a Layer> {
        comp.layers
            .iter()
            .map(AsRef::as_ref)
            .filter(|l| self.matches(l))
            .collect()
    }
}

fn contains(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(needle)
}

fn term_matches(t: &Term, layer: &Layer) -> bool {
    let name = || contains(&layer.name, &t.text);
    let kind = || contains(layer.kind.type_name(), &t.text);
    let effect = || {
        layer
            .effects
            .iter()
            .any(|e| contains(&e.name, &t.text) || contains(e.type_id.as_str(), &t.text))
    };
    let label = || layer.label.is_some_and(|c| contains(c.label(), &t.text));
    match t.field {
        Field::Any => name() || kind() || effect() || label(),
        Field::Name => name(),
        Field::Type => kind(),
        Field::Effect => effect(),
        Field::Label => label(),
    }
}

/// How well `query` matches `text`, higher is better, or `None` for no
/// match. Ignores case. Exact match beats prefix, then a word prefix, then
/// a substring (earlier is better), then a subsequence (the query's letters
/// in order, tighter is better). An empty query matches everything equally.
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let q: Vec<char> = query.trim().to_lowercase().chars().collect();
    if q.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let at = |from: usize| t[from..].starts_with(&q);
    if t == q {
        return Some(1000);
    }
    if at(0) {
        return Some(800 - (t.len() - q.len()).min(100) as i32);
    }
    // A word prefix: the query starts a word, after a non-alphanumeric
    // character or at a lower-to-upper (camelCase) change. The camelCase
    // check needs the original text, since matching is on lowercase.
    let original: Vec<char> = text.chars().collect();
    let same_len = original.len() == t.len();
    let boundary = |i: usize| {
        !t[i - 1].is_alphanumeric()
            || (same_len && original[i - 1].is_lowercase() && original[i].is_uppercase())
    };
    if t.len() >= q.len() {
        for i in 1..=t.len() - q.len() {
            if at(i) && boundary(i) {
                return Some(600 - i as i32);
            }
        }
        if let Some(i) = (1..=t.len() - q.len()).find(|&i| at(i)) {
            return Some(400 - i as i32);
        }
    }
    // Subsequence: every query letter, in order. Fewer skipped letters and
    // an earlier start rank higher.
    let mut pos = 0;
    let mut first = None;
    let mut last = 0;
    for &c in &q {
        let i = pos + t[pos..].iter().position(|&x| x == c)?;
        first.get_or_insert(i);
        last = i;
        pos = i + 1;
    }
    let span = last + 1 - first.unwrap_or(0);
    let gaps = span - q.len();
    Some(200 - (gaps.min(100) as i32) - (first.unwrap_or(0).min(50) as i32) / 5)
}

/// The layers of `comp` that match `query`, best first. Ties keep the stack
/// order (top layer first). An empty query lists every layer in stack order.
pub fn rank_layers(comp: &Composition, query: &str) -> Vec<LayerId> {
    let mut scored: Vec<(i32, usize, LayerId)> = comp
        .layers
        .iter()
        .enumerate()
        .filter_map(|(i, l)| fuzzy_score(query, &l.name).map(|s| (s, i, l.id)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, id)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_order() {
        let s = |q, t| fuzzy_score(q, t);
        assert_eq!(s("", "anything"), Some(0));
        assert_eq!(s("sky", "Sky"), Some(1000));
        let prefix = s("sky", "Sky Plate").unwrap();
        let word = s("plate", "Sky Plate").unwrap();
        let sub = s("kyp", "Sky Plate").unwrap();
        let seq = s("spt", "Sky Plate").unwrap();
        assert!(1000 > prefix && prefix > word && word > sub && sub > seq);
        assert_eq!(s("xyz", "Sky Plate"), None);
        // Order matters for a subsequence.
        assert_eq!(s("ytk", "Sky Plate"), None);
    }

    #[test]
    fn camel_case_boundaries_count_as_words() {
        assert!(
            fuzzy_score("plate", "skyPlate").unwrap() > fuzzy_score("late", "skyPlate").unwrap()
        );
    }

    #[test]
    fn terms_parse() {
        assert!(LayerFilter::parse("   ").is_empty());
        assert!(LayerFilter::parse("fx:").is_empty());
        let f = LayerFilter::parse("type:solid label:red blur");
        assert_eq!(f.terms.len(), 3);
        // An unknown prefix is searched for as typed.
        let f = LayerFilter::parse("foo:bar");
        assert_eq!(f.terms[0].field, Field::Any);
        assert_eq!(f.terms[0].text, "foo:bar");
    }
}
