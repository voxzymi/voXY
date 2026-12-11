//! What the Effects & Presets panel shows, as plain data (design §4.1).
//!
//! [`build`] turns the effect registry, the search text, the user's
//! favourites and recents, the OpenFX blocklist and the start-up problems
//! into a [`Listing`]: a ranked result list while searching, otherwise
//! Favorites, Recently used, the category tree and the presets. The panel
//! only draws it, so everything here is covered by headless tests. Nothing
//! here edits the document; browsing never touches the undo history.

use std::sync::Arc;

use voxy_core::EffectTypeId;
use voxy_core::registry::{Category, EffectDef, EffectRegistry};
use voxy_core::search::{Mode, SearchEntry, SearchIndex};

use crate::prefs::EffectsPrefs;

/// Why a favourite that is no longer in the registry cannot be applied.
pub const NOT_INSTALLED: &str = "Not installed, or its plugin did not load.";

/// One effect as a row of the panel.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The effect type ID.
    pub id: String,
    pub name: String,
    /// The category path as text, e.g. `Blur` or `Filter / Color`.
    pub category: String,
    pub description: String,
    /// `None` for a favourite whose effect is not in the registry.
    pub def: Option<Arc<EffectDef>>,
    pub favorite: bool,
    /// Set when the row is greyed: why it cannot be applied.
    pub unavailable: Option<String>,
}

/// A folder of the category tree.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Node {
    pub name: String,
    pub entries: Vec<Entry>,
    pub children: Vec<Node>,
}

impl Node {
    /// Effects in this folder and below.
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.entries.len() + self.children.iter().map(Node::count).sum::<usize>()
    }
}

/// A plugin that did not load: what it was and why it is greyed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub what: String,
    pub why: String,
}

/// Everything the panel draws.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Listing {
    /// `Some` while searching: every match, best first. Favorites, Recently
    /// used and the tree are then empty.
    pub results: Option<Vec<Entry>>,
    pub favorites: Vec<Entry>,
    pub recents: Vec<Entry>,
    pub tree: Vec<Node>,
    /// Saved presets (by name) that match.
    pub presets: Vec<String>,
    /// Plugins that failed to load, greyed with the reason; filtered by the
    /// search too.
    pub failed: Vec<Failed>,
}

impl Listing {
    /// Whether nothing at all is listed.
    pub fn is_empty(&self) -> bool {
        self.results.as_ref().is_none_or(Vec::is_empty)
            && self.favorites.is_empty()
            && self.recents.is_empty()
            && self.tree.is_empty()
            && self.presets.is_empty()
            && self.failed.is_empty()
    }
}

/// What [`build`] reads.
pub struct Source<'a> {
    pub registry: &'a EffectRegistry,
    /// The registry's search index ([`EffectRegistry::search_index`]).
    pub index: &'a SearchIndex,
    pub prefs: &'a EffectsPrefs,
    /// Why an effect type is blocklisted, if it is.
    pub blocked: &'a dyn Fn(&EffectTypeId) -> Option<String>,
    /// Saved preset names.
    pub presets: &'a [String],
    /// `(bundle or plugin, reason)` from start-up.
    pub problems: &'a [(String, String)],
}

/// The reason shown for a blocklisted effect.
pub fn blocked_reason(why: &str) -> String {
    format!("Blocked: {why} It passes images through until you choose Retry in Effect Controls.")
}

pub(crate) fn entry(src: &Source<'_>, id: &str, searched: Option<&SearchEntry>) -> Entry {
    let type_id = EffectTypeId::new(id);
    match src.registry.latest(&type_id) {
        Some(def) => Entry {
            id: id.to_owned(),
            name: def.name.to_string(),
            category: category_path(&def.category),
            description: def.description.to_string(),
            def: Some(def.clone()),
            favorite: src.prefs.is_favorite(id),
            unavailable: (src.blocked)(&type_id).map(|why| blocked_reason(&why)),
        },
        None => Entry {
            id: id.to_owned(),
            name: searched.map_or_else(|| id.to_owned(), |e| e.name.clone()),
            category: String::new(),
            description: String::new(),
            def: None,
            favorite: src.prefs.is_favorite(id),
            unavailable: Some(NOT_INSTALLED.to_owned()),
        },
    }
}

/// `Filter/Color` as `Filter / Color`; a built-in category as its label.
fn category_path(c: &Category) -> String {
    path_of(c).join(" / ")
}

/// The folders an effect sits in, outermost first. A plugin's group path is
/// split at `/`; a built-in category is one folder, and a plugin group with
/// the same name lands in that folder.
fn path_of(c: &Category) -> Vec<String> {
    match c {
        Category::Plugin(group) => {
            let parts: Vec<String> = group
                .split('/')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect();
            if parts.is_empty() {
                vec!["Other".to_owned()]
            } else {
                parts
            }
        }
        other => vec![other.label().to_owned()],
    }
}

/// Builds the panel's contents for `query`.
pub fn build(src: &Source<'_>, query: &str) -> Listing {
    let query = query.trim();
    let presets: Vec<String> = if query.is_empty() {
        src.presets.to_vec()
    } else {
        let idx = SearchIndex::new(
            src.presets
                .iter()
                .map(|n| SearchEntry {
                    id: n.clone(),
                    name: n.clone(),
                    category: "Presets".into(),
                    keywords: Vec::new(),
                    description: String::new(),
                })
                .collect(),
        );
        idx.find(query, Mode::Substring)
            .into_iter()
            .map(|e| e.name.clone())
            .collect()
    };
    let problems = {
        let idx = SearchIndex::new(
            src.problems
                .iter()
                .map(|(what, why)| SearchEntry {
                    id: what.clone(),
                    name: what.clone(),
                    category: "Plugins".into(),
                    keywords: Vec::new(),
                    description: why.clone(),
                })
                .collect(),
        );
        let mut found: Vec<Failed> = idx
            .find(query, Mode::Substring)
            .into_iter()
            .map(|e| Failed {
                what: e.name.clone(),
                why: e.description.clone(),
            })
            .collect();
        found.dedup();
        found
    };

    if !query.is_empty() {
        let results = src
            .index
            .find(query, Mode::Substring)
            .into_iter()
            .map(|e| entry(src, &e.id, Some(e)))
            .collect();
        return Listing {
            results: Some(results),
            presets,
            failed: problems,
            ..Listing::default()
        };
    }

    let by_ids =
        |ids: &[String]| -> Vec<Entry> { ids.iter().map(|id| entry(src, id, None)).collect() };
    let mut tree: Vec<Node> = Vec::new();
    for e in src.index.entries() {
        let en = entry(src, &e.id, Some(e));
        let path = en
            .def
            .as_ref()
            .map_or_else(Vec::new, |d| path_of(&d.category));
        insert(&mut tree, &path, en);
    }
    sort_tree(&mut tree, true);
    Listing {
        results: None,
        favorites: by_ids(&src.prefs.favorites),
        recents: by_ids(&src.prefs.recents),
        tree,
        presets,
        failed: problems,
    }
}

fn insert(nodes: &mut Vec<Node>, path: &[String], e: Entry) {
    let Some((first, rest)) = path.split_first() else {
        return;
    };
    let at = if let Some(at) = nodes.iter().position(|n| &n.name == first) {
        at
    } else {
        nodes.push(Node {
            name: first.clone(),
            ..Node::default()
        });
        nodes.len() - 1
    };
    if rest.is_empty() {
        nodes[at].entries.push(e);
    } else {
        insert(&mut nodes[at].children, rest, e);
    }
}

/// Built-in categories first, in their own order; everything else by name.
fn sort_tree(nodes: &mut [Node], top: bool) {
    let builtin_rank = |name: &str| {
        [
            Category::Blur,
            Category::Stylize,
            Category::Color,
            Category::Keying,
            Category::Distort,
            Category::Transition,
            Category::Generate,
        ]
        .iter()
        .position(|c| c.label() == name)
    };
    nodes.sort_by(|a, b| {
        let key = |n: &Node| {
            (
                if top {
                    builtin_rank(&n.name).unwrap_or(usize::MAX)
                } else {
                    0
                },
                n.name.to_lowercase(),
            )
        };
        key(a).cmp(&key(b))
    });
    for n in nodes {
        n.entries.sort_by_key(|e| e.name.to_lowercase());
        sort_tree(&mut n.children, false);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::HashMap;

    use voxy_core::effect::{OfxContext, OfxInstanceData};
    use voxy_core::registry::{EffectOrigin, EffectSpace, ids};

    use super::*;

    fn ofx(id: &str, name: &str, group: &str) -> EffectDef {
        EffectDef {
            type_id: EffectTypeId::new(&format!("ofx:{id}")),
            version: 1,
            name: name.into(),
            category: Category::Plugin(group.into()),
            description: format!("{name} from a plugin.").into(),
            params: Arc::new([]),
            groups: Arc::new([]),
            space: EffectSpace::Working,
            seeded: false,
            origin: EffectOrigin::Ofx {
                binary: "x.ofx".into(),
                index: 0,
                plugin: OfxInstanceData {
                    plugin: id.into(),
                    version: [1, 0],
                    context: OfxContext::Filter,
                    bundle: None,
                },
            },
        }
    }

    struct Fixture {
        registry: EffectRegistry,
        prefs: EffectsPrefs,
        blocked: HashMap<String, String>,
        presets: Vec<String>,
        problems: Vec<(String, String)>,
    }

    impl Fixture {
        fn new() -> Self {
            let mut registry = EffectRegistry::with_builtins();
            registry
                .register(ofx("org.a.Soft", "Soft Focus", "Filter/Blur"))
                .unwrap();
            registry
                .register(ofx("org.a.Bad", "Bad Plugin", "Filter/Color"))
                .unwrap();
            Fixture {
                registry,
                prefs: EffectsPrefs::default(),
                blocked: HashMap::new(),
                presets: vec!["Dreamy glow".into(), "Old film".into()],
                problems: vec![(
                    "Topaz.ofx.bundle".into(),
                    "no binary for this platform".into(),
                )],
            }
        }

        fn listing(&self, query: &str) -> Listing {
            let index = self.registry.search_index();
            let blocked = |t: &EffectTypeId| self.blocked.get(t.as_str()).cloned();
            build(
                &Source {
                    registry: &self.registry,
                    index: &index,
                    prefs: &self.prefs,
                    blocked: &blocked,
                    presets: &self.presets,
                    problems: &self.problems,
                },
                query,
            )
        }
    }

    fn names(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn the_tree_lists_builtin_categories_first_then_plugin_groups_nested() {
        let l = Fixture::new().listing("");
        assert!(l.results.is_none());
        let top: Vec<&str> = l.tree.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(
            top,
            [
                "Blur",
                "Stylize",
                "Color",
                "Keying and Matte",
                "Distort",
                "Transition",
                "Filter"
            ],
            "no Generate effect exists yet, so no Generate folder"
        );
        let filter = l.tree.last().unwrap();
        assert_eq!(filter.entries.len(), 0);
        let sub: Vec<&str> = filter.children.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(sub, ["Blur", "Color"]);
        assert_eq!(names(&filter.children[0].entries), ["Soft Focus"]);
        // Every effect appears exactly once in the tree.
        let total: usize = l.tree.iter().map(Node::count).sum();
        assert_eq!(total, Fixture::new().registry.len());
    }

    #[test]
    fn a_plugin_group_with_a_builtin_name_shares_that_folder() {
        let mut f = Fixture::new();
        f.registry
            .register(ofx("org.b.Tone", "Tone", "Color"))
            .unwrap();
        let l = f.listing("");
        let color = l.tree.iter().find(|n| n.name == "Color").unwrap();
        assert!(color.entries.iter().any(|e| e.name == "Tone"));
        assert!(color.entries.iter().any(|e| e.name == "Tint"));
        assert_eq!(l.tree.iter().filter(|n| n.name == "Color").count(), 1);
    }

    #[test]
    fn searching_gives_a_ranked_flat_list_over_name_category_and_keywords() {
        let f = Fixture::new();
        let l = f.listing("blur");
        let r = l.results.as_ref().unwrap();
        assert!(l.tree.is_empty() && l.favorites.is_empty() && l.recents.is_empty());
        // Names with "blur" come before a keyword or category match.
        assert_eq!(r[0].name, "Box Blur");
        assert!(
            names(r).contains(&"Soft Focus"),
            "found through its group path"
        );
        // A keyword.
        let r = f.listing("green screen");
        assert_eq!(r.results.as_ref().unwrap()[0].name, "Chroma Key");
        // A category.
        let r = f.listing("transition");
        assert!(r.results.as_ref().unwrap().len() >= 4);
        // Nothing.
        assert_eq!(f.listing("qqqqqq").results.unwrap().len(), 0);
    }

    #[test]
    fn favorites_and_recents_follow_the_preferences_in_order() {
        let mut f = Fixture::new();
        f.prefs.toggle_favorite(ids::GLOW);
        f.prefs.toggle_favorite(ids::INVERT);
        f.prefs.note_used(ids::TINT);
        f.prefs.note_used(ids::GLOW);
        let l = f.listing("");
        assert_eq!(names(&l.favorites), ["Glow", "Invert"]);
        assert_eq!(names(&l.recents), ["Glow", "Tint"], "newest first");
        assert!(l.favorites.iter().all(|e| e.favorite));
        assert!(!l.recents[1].favorite);
        // The star shows in the tree and in search results too.
        let r = f.listing("glow");
        assert!(r.results.unwrap()[0].favorite);
        // Searching hides the two shortcut sections.
        assert_eq!(f.listing("glow").favorites.len(), 0);
    }

    #[test]
    fn a_blocked_plugin_is_greyed_with_its_reason() {
        let mut f = Fixture::new();
        f.blocked.insert(
            "ofx:org.a.Bad".into(),
            "it crashed three times during Render.".into(),
        );
        let l = f.listing("");
        let color = l.tree.iter().find(|n| n.name == "Filter").unwrap();
        let bad = &color.children[1].entries[0];
        assert_eq!(bad.name, "Bad Plugin");
        let why = bad.unavailable.as_deref().unwrap();
        assert!(why.contains("crashed three times"), "{why}");
        assert!(why.contains("Retry"), "{why}");
        // Others stay available, in search results as well.
        let r = f.listing("bad");
        assert!(r.results.as_ref().unwrap()[0].unavailable.is_some());
        let r = f.listing("soft");
        assert!(r.results.as_ref().unwrap()[0].unavailable.is_none());
        // Retrying (the block gone) un-greys it.
        f.blocked.clear();
        let l = f.listing("");
        let color = l.tree.iter().find(|n| n.name == "Filter").unwrap();
        assert!(color.children[1].entries[0].unavailable.is_none());
    }

    #[test]
    fn a_plugin_that_failed_to_load_is_listed_greyed_and_searchable() {
        let f = Fixture::new();
        let l = f.listing("");
        assert_eq!(
            l.failed,
            [Failed {
                what: "Topaz.ofx.bundle".into(),
                why: "no binary for this platform".into()
            }]
        );
        // Found by its name, or by the reason.
        assert_eq!(f.listing("topaz").failed.len(), 1);
        assert_eq!(f.listing("no binary").failed.len(), 1);
        assert_eq!(f.listing("blur").failed.len(), 0);
    }

    #[test]
    fn a_favorite_whose_plugin_is_gone_stays_listed_greyed() {
        let mut f = Fixture::new();
        f.prefs.toggle_favorite("ofx:org.gone.Thing");
        f.prefs.note_used("ofx:org.gone.Thing");
        let l = f.listing("");
        assert_eq!(l.favorites.len(), 1);
        let gone = &l.favorites[0];
        assert!(gone.def.is_none());
        assert_eq!(gone.unavailable.as_deref(), Some(NOT_INSTALLED));
        assert_eq!(l.recents[0].unavailable.as_deref(), Some(NOT_INSTALLED));
    }

    #[test]
    fn presets_are_filtered_by_the_search() {
        let f = Fixture::new();
        assert_eq!(f.listing("").presets, ["Dreamy glow", "Old film"]);
        assert_eq!(f.listing("film").presets, ["Old film"]);
        assert_eq!(f.listing("zzz").presets.len(), 0);
        assert!(f.listing("zzz").is_empty());
        assert!(!f.listing("film").is_empty());
    }
}
