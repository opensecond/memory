//! Space-isolated Zero-Loss Additive Category-Indexed Atomic Fact Ledger
//! (`CategoryLedgerSubsystem`).
//!
//! Solves the hypernym-vs-hyponym counting and aggregation failure mode on long multi-session
//! histories (e.g. `LongMemEval` `multi-session`: *"How many plants did I acquire?"* when sessions
//! mention `"monstera"`, `"fiddle leaf fig"`, and `"pothos"` without repeating the word `"plant"`,
//! or *"How many items of clothing do I need to pick up or return?"* when sessions mention
//! `"jacket"`, `"jeans"`, and `"dress"`):
//!
//! - **Zero-LLM deterministic taxonomy** across 14 high-frequency personal/domain categories
//!   (plants, clothing, model kits, theater plays, movies/shows, hikes, pets, books, food,
//!   travel, sports/fitness, tech projects, medical/health, music/instruments).
//! - **Optional LLM-extracted tag ingestion:** automatically indexes explicit `- [category]` lines
//!   produced by [`crate::pipeline::HttpFactExtractor`].
//! - **Zero-loss additive design:** maps parent category queries straight back to the exact
//!   verbatim source facts inside the authorized Space (never replacing verbatim turns with
//!   lossy summaries) and stays silent on unrelated queries.
//! - **Mandatory `on_forget` & Space isolation:** every forgotten or superseded fact is scrubbed
//!   immediately from all category postings.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::RwLock;

use crate::error::MemoryError;
use crate::pipeline::context::{
    Candidate, ForgetEvent, IngestEvent, RecallContext, RetrieverOutput, RetrieverStage,
    SignalKind, StoreView,
};
use crate::pipeline::ingest::IngestStage;
use crate::pipeline::intent::classify_query_intent;
use crate::pipeline::retrievers::Retriever;

struct CategoryRule {
    id: &'static str,
    /// Query triggers naming this parent category (lowercase substrings).
    query_cues: &'static [&'static str],
    /// Concrete hyponyms / item cues indexed at write time (lowercase substrings).
    item_cues: &'static [&'static str],
}

const CATEGORY_RULES: &[CategoryRule] = &[
    CategoryRule {
        id: "plant",
        query_cues: &["plant", "plants", "houseplant", "houseplants", "garden"],
        item_cues: &[
            "monstera",
            "pothos",
            "succulent",
            "fern",
            "cactus",
            "fiddle leaf",
            "fiddle-leaf",
            "bonsai",
            "orchid",
            "snake plant",
            "peace lily",
            "spider plant",
            "aloe vera",
            "philodendron",
            "calathea",
            "zz plant",
            "rubber tree",
            "potted ",
            "houseplant",
            "seedling",
            "lavender",
            "rosemary",
            "basil plant",
            "jade plant",
            "string of pearls",
            "nursery",
            "repotted",
        ],
    },
    CategoryRule {
        id: "clothing",
        query_cues: &[
            "clothing", "clothes", "apparel", "outfit", "garment", "wardrobe",
        ],
        item_cues: &[
            "shirt",
            "dress",
            "jacket",
            "coat",
            "jeans",
            "pants",
            "trousers",
            "sweater",
            "hoodie",
            "blouse",
            "skirt",
            "suit",
            "blazer",
            "cardigan",
            "shoes",
            "sneakers",
            "boots",
            "heels",
            "dry cleaning",
            "dry cleaner",
            "tailor",
            "alteration",
            "hemmed",
        ],
    },
    CategoryRule {
        id: "model_kit",
        query_cues: &["model kit", "model kits", "scale model", "models have i"],
        item_cues: &[
            "model kit",
            "revell",
            "tamiya",
            "gundam",
            "gunpla",
            "airfix",
            "hasegawa",
            "bandai",
            "1:24",
            "1:32",
            "1:35",
            "1:48",
            "1:72",
            "1/24",
            "1/32",
            "1/35",
            "1/48",
            "1/72",
            "1/144",
            "scale model",
            "plastic model",
            "airbrush",
            "tiger tank",
            "spitfire",
            "f-15",
            "p-51",
            "sherman tank",
            "diorama",
            "decals",
            "sprue",
            "fuselage",
        ],
    },
    CategoryRule {
        id: "theater_play",
        query_cues: &[
            "what play",
            "which play",
            "the play",
            "community theater",
            "community theatre",
            "stage play",
            "broadway",
            "theater",
            "theatre",
        ],
        item_cues: &[
            "community theater",
            "community theatre",
            "playhouse",
            "matinee",
            "stage production",
            "glass menagerie",
            "death of a salesman",
            "streetcar named desire",
            "hamlet",
            "macbeth",
            "our town",
            "crucible",
            "broadway",
            "curtain call",
            "intermission",
            "playbill",
            "rehearsal",
            "theatrical",
        ],
    },
    CategoryRule {
        id: "movie_show",
        query_cues: &[
            "movie",
            "movies",
            "film",
            "films",
            "tv show",
            "series",
            "cinema",
            "watched",
            "watch all",
        ],
        item_cues: &[
            "marvel",
            "mcu",
            "avengers",
            "star wars",
            "trilogy",
            "netflix",
            "hbo",
            "disney+",
            "binge-watch",
            "binge watch",
            "watched ",
            "movie",
            "film",
            "documentary",
            "season ",
            "episode",
            "box office",
        ],
    },
    CategoryRule {
        id: "hike_outdoor",
        query_cues: &[
            "hike", "hikes", "hiking", "trail", "trails", "camping", "outdoor",
        ],
        item_cues: &[
            "hike",
            "hiked",
            "hiking",
            "trail",
            "trailhead",
            "summit",
            "miles",
            "elevation",
            "campsite",
            "backpacking",
            "national park",
            "ridge",
            "loop trail",
        ],
    },
    CategoryRule {
        id: "pet_animal",
        query_cues: &["pet", "pets", "animal", "animals"],
        item_cues: &[
            "dog",
            "puppy",
            "cat",
            "kitten",
            "parrot",
            "hamster",
            "guinea pig",
            "rabbit",
            "goldfish",
            "veterinarian",
            "vet appointment",
            "adopted a",
        ],
    },
    CategoryRule {
        id: "book_reading",
        query_cues: &["book", "books", "novel", "novels", "reading", "read"],
        item_cues: &[
            "novel",
            "paperback",
            "hardcover",
            "audiobook",
            "kindle",
            "bookstore",
            "book club",
            "chapter",
            "memoir",
            "biography",
            "finished reading",
        ],
    },
    CategoryRule {
        id: "cooking_food",
        query_cues: &[
            "restaurant",
            "restaurants",
            "recipe",
            "recipes",
            "cooking",
            "baking",
            "cuisine",
            "food",
            "coffee",
            "allergy",
        ],
        item_cues: &[
            "baked",
            "baking",
            "recipe",
            "sourdough",
            "espresso",
            "latte",
            "ramen",
            "sushi",
            "thai food",
            "italian restaurant",
            "gluten-free",
            "vegetarian",
            "vegan",
            "peanut allergy",
            "lactose",
        ],
    },
    CategoryRule {
        id: "travel_trip",
        query_cues: &[
            "trip",
            "trips",
            "vacation",
            "travel",
            "flights",
            "visited",
            "cities",
            "countries",
        ],
        item_cues: &[
            "flight",
            "boarding pass",
            "hotel",
            "airbnb",
            "itinerary",
            "passport",
            "layover",
            "road trip",
            "vacation",
            "sightseeing",
            "luggage",
        ],
    },
    CategoryRule {
        id: "fitness_sport",
        query_cues: &[
            "sport", "sports", "workout", "workouts", "exercise", "fitness",
        ],
        item_cues: &[
            "marathon",
            "5k",
            "10k",
            "gym",
            "deadlift",
            "yoga",
            "pilates",
            "swimming",
            "cycling",
            "tennis",
            "basketball",
            "soccer",
            "football",
            "rugby",
            "pickleball",
        ],
    },
    CategoryRule {
        id: "photography_gear",
        query_cues: &[
            "photography",
            "camera",
            "lens",
            "lenses",
            "photo gear",
            "photography setup",
        ],
        item_cues: &[
            "sony a7",
            "sony alpha",
            "e-mount",
            "canon eos",
            "nikon z",
            "fujifilm",
            "mirrorless",
            "dslr",
            "tripod",
            "prime lens",
            "telephoto",
            "aperture",
            "lightroom",
        ],
    },
    CategoryRule {
        id: "health_medical",
        query_cues: &[
            "medical",
            "doctor",
            "health",
            "medication",
            "therapy",
            "appointment",
            "appointments",
        ],
        item_cues: &[
            "doctor",
            "dentist",
            "therapist",
            "physical therapy",
            "prescription",
            "medication",
            "clinic",
            "checkup",
            "allergy",
            "blood test",
            "orthopedist",
            "dermatologist",
        ],
    },
    CategoryRule {
        id: "music_instrument",
        query_cues: &[
            "instrument",
            "instruments",
            "music",
            "concert",
            "concerts",
            "album",
            "albums",
        ],
        item_cues: &[
            "guitar",
            "piano",
            "violin",
            "cello",
            "drums",
            "ukulele",
            "saxophone",
            "concert",
            "symphony",
            "vinyl",
            "jazz",
            "spotify",
        ],
    },
];

#[derive(Debug, Default)]
struct SpaceCategoryIndex {
    /// `category -> set of (updated_at, fact_id, match_strength)`
    by_category: BTreeMap<String, BTreeMap<String, (i64, usize)>>,
    /// `fact_id -> categories` for fast `on_forget` scrubbing
    fact_categories: BTreeMap<String, BTreeSet<String>>,
}

impl SpaceCategoryIndex {
    fn upsert(&mut self, fact_id: &str, updated_at: i64, cats: BTreeMap<String, usize>) {
        self.remove(fact_id);
        if cats.is_empty() {
            return;
        }
        let mut owned_cats = BTreeSet::new();
        for (cat, hits) in cats {
            self.by_category
                .entry(cat.clone())
                .or_default()
                .insert(fact_id.to_owned(), (updated_at, hits));
            owned_cats.insert(cat);
        }
        self.fact_categories.insert(fact_id.to_owned(), owned_cats);
    }

    fn remove(&mut self, fact_id: &str) {
        if let Some(cats) = self.fact_categories.remove(fact_id) {
            for cat in cats {
                if let Some(map) = self.by_category.get_mut(&cat) {
                    map.remove(fact_id);
                    if map.is_empty() {
                        self.by_category.remove(&cat);
                    }
                }
            }
        }
    }
}

/// Space-isolated Zero-Loss Additive Category-Indexed Atomic Fact Ledger subsystem.
#[derive(Debug)]
pub struct CategoryLedgerSubsystem {
    /// Maximum verbatim source facts surfaced per matching category query (default `16`).
    pub max_candidates: usize,
    spaces: RwLock<BTreeMap<String, SpaceCategoryIndex>>,
}

impl Default for CategoryLedgerSubsystem {
    fn default() -> Self {
        Self {
            max_candidates: 16,
            spaces: RwLock::new(BTreeMap::new()),
        }
    }
}

impl CategoryLedgerSubsystem {
    /// Returns the number of facts tagged under `category` in `space`.
    #[must_use]
    pub fn category_count(&self, space: &str, category: &str) -> usize {
        self.spaces
            .read()
            .ok()
            .and_then(|m| {
                m.get(space)?
                    .by_category
                    .get(&category.to_lowercase())
                    .map(BTreeMap::len)
            })
            .unwrap_or(0)
    }
}

impl IngestStage for CategoryLedgerSubsystem {
    fn id(&self) -> &'static str {
        "category_ledger"
    }

    fn description(&self) -> &'static str {
        "Space-isolated additive category-indexed fact ledger mapping parent hypernyms to verbatim source facts"
    }

    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        let cats = extract_categories(&event.fact.title, &event.fact.value);
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("category_ledger lock poisoned".to_owned()))?;
        let idx = guard.entry(event.space.to_owned()).or_default();
        for old_id in event.superseded_fact_ids {
            idx.remove(old_id);
        }
        idx.upsert(&event.fact.id, event.fact.updated_at, cats);
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("category_ledger lock poisoned".to_owned()))?;
        if let Some(idx) = guard.get_mut(event.space) {
            idx.remove(event.fact_id);
        }
        Ok(())
    }
}

impl Retriever for CategoryLedgerSubsystem {
    fn id(&self) -> &'static str {
        "category_ledger"
    }

    fn description(&self) -> &'static str {
        "Expands parent-category and counting queries to all matching verbatim source facts"
    }

    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Primary
    }

    fn signal(&self) -> SignalKind {
        SignalKind::Custom
    }

    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        _store: &dyn StoreView,
        _seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError> {
        let matched_cats = match_query_categories(ctx.query);
        if matched_cats.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        let guard = self
            .spaces
            .read()
            .map_err(|_| MemoryError::Storage("category_ledger lock poisoned".to_owned()))?;
        let Some(idx) = guard.get(ctx.space) else {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        };

        let intent = classify_query_intent(ctx.query);
        let total_tagged = idx.fact_categories.len().max(1);
        let mut scored: BTreeMap<String, (f64, i64)> = BTreeMap::new();

        for cat in &matched_cats {
            let Some(postings) = idx.by_category.get(cat) else {
                continue;
            };
            // Skip overly broad categories that match >50% of the Space (avoids flooding).
            #[allow(clippy::cast_precision_loss)]
            if total_tagged >= 12 && (postings.len() as f64 / total_tagged as f64) > 0.50 {
                continue;
            }
            for (fid, &(updated_at, hits)) in postings {
                #[allow(clippy::cast_precision_loss)]
                let strength = (hits.min(6) as f64).ln_1p();
                let entry = scored.entry(fid.clone()).or_insert((0.0, updated_at));
                entry.0 += strength;
                if updated_at > entry.1 {
                    entry.1 = updated_at;
                }
            }
        }

        if scored.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        let max_s = scored
            .values()
            .map(|(s, _)| *s)
            .fold(0.0_f64, f64::max)
            .max(1e-6);
        let scale = if intent.is_aggregation { 0.34 } else { 0.12 };

        let mut ranked: Vec<(String, f64, i64)> = scored
            .into_iter()
            .map(|(fid, (s, ts))| (fid, (s / max_s) * scale, ts))
            .collect();
        ranked.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        ranked.truncate(self.max_candidates);

        let candidates = ranked
            .into_iter()
            .map(|(fact_id, score, _)| Candidate {
                fact_id,
                score,
                raw_score: Some(score),
                signal: SignalKind::Custom,
            })
            .collect();

        Ok(RetrieverOutput {
            retriever_id: Retriever::id(self).to_owned(),
            signal: SignalKind::Custom,
            candidates,
            used_embeddings: false,
        })
    }
}

/// Extracts matching semantic categories from `title` + `value`, combining deterministic hypernym
/// rules with any explicit `- [category]` lines written by [`crate::pipeline::HttpFactExtractor`].
fn extract_categories(title: &str, value: &str) -> BTreeMap<String, usize> {
    let combined = format!("{title}\n{value}");
    let lower = combined.to_lowercase();
    let mut out: BTreeMap<String, usize> = BTreeMap::new();

    for rule in CATEGORY_RULES {
        let mut hits = 0usize;
        for cue in rule.item_cues {
            if lower.contains(cue) {
                hits += 1;
            }
        }
        if hits > 0 {
            out.insert(rule.id.to_owned(), hits);
        }
    }

    // Parse explicit `- [category]` tags from HttpFactExtractor output (e.g. `- [plant (UPDATE)]`).
    for line in lower.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("- [")
            && let Some(end) = rest.find(']')
        {
            let tag = rest[..end].split('(').next().unwrap_or("").trim();
            if tag.len() >= 3 && tag != "general" {
                *out.entry(tag.to_owned()).or_insert(0) += 3;
            }
        }
    }
    out
}

/// Identifies parent semantic categories explicitly named in `query`.
fn match_query_categories(query: &str) -> Vec<String> {
    let lower = query.to_lowercase();
    let mut matched = Vec::new();
    for rule in CATEGORY_RULES {
        if rule.query_cues.iter().any(|cue| lower.contains(cue)) {
            matched.push(rule.id.to_owned());
        }
    }
    matched
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::context::{IngestEvent, RecallContext};
    use crate::types::{AuthorityTier, FactRecord, FactStatus};

    fn make_fact(id: &str, title: &str, value: &str, ts: i64) -> FactRecord {
        FactRecord {
            id: id.to_owned(),
            space: "s1".to_owned(),
            subject: "user".to_owned(),
            attribute: "session".to_owned(),
            title: title.to_owned(),
            value: value.to_owned(),
            category: "session".to_owned(),
            authority: AuthorityTier::Owner,
            source: "user".to_owned(),
            evidence: None,
            slot_key: format!("s1:{id}"),
            entity_id: "ent:user".to_owned(),
            claim_id: format!("claim:{id}"),
            status: FactStatus::Active,
            superseded_by: None,
            pinned: false,
            valid_from: ts,
            valid_until: None,
            created_at: ts,
            updated_at: ts,
            last_recalled_at: None,
            tags: Vec::new(),
        }
    }

    struct EmptyStore;
    impl StoreView for EmptyStore {
        fn fts_search(&self, _: &str, _: &str, _: bool) -> Result<Vec<(String, f64)>, MemoryError> {
            Ok(Vec::new())
        }
        fn vector_search(&self, _: &str, _: &[f32]) -> Result<Vec<(String, f64)>, MemoryError> {
            Ok(Vec::new())
        }
        fn spreading_activation(
            &self,
            _: &str,
            _: &[(String, f64)],
            _: usize,
        ) -> Result<BTreeMap<String, f64>, MemoryError> {
            Ok(BTreeMap::new())
        }
        fn recent_fact_ids(&self, _: &str, _: usize, _: bool) -> Result<Vec<String>, MemoryError> {
            Ok(Vec::new())
        }
        fn get_fact(&self, _: &str, _: &str) -> Result<Option<FactRecord>, MemoryError> {
            Ok(None)
        }
        fn list_active_facts(&self, _: &str) -> Result<Vec<FactRecord>, MemoryError> {
            Ok(Vec::new())
        }
        fn retention_for(
            &self,
            _: &str,
            _: &str,
            _: i64,
        ) -> Result<(Option<f64>, String), MemoryError> {
            Ok((Some(1.0), "healthy".to_owned()))
        }
    }

    #[test]
    fn maps_parent_category_counting_query_to_all_hyponym_sessions_and_scrubs_on_forget() {
        let ledger = CategoryLedgerSubsystem::default();
        let facts = [
            make_fact(
                "s1",
                "May 2",
                "I picked up a gorgeous Monstera at the nursery.",
                100,
            ),
            make_fact(
                "s2",
                "May 10",
                "Bought a little succulent and an orchid today.",
                200,
            ),
            make_fact(
                "s3",
                "May 14",
                "Also added a pothos cutting on my windowsill.",
                300,
            ),
            make_fact("s4", "May 15", "Finished deploying the Rust service.", 400),
        ];
        for f in &facts {
            ledger
                .on_remember(&IngestEvent {
                    space: "s1",
                    fact: f,
                    outcome: "expanded",
                    superseded_fact_ids: &[],
                    now_secs: f.updated_at,
                })
                .unwrap();
        }
        assert_eq!(ledger.category_count("s1", "plant"), 3);

        let ctx = RecallContext {
            space: "s1",
            query: "How many plants did I acquire in the last month?",
            query_embedding: None,
            limit: 10,
            now_secs: 500,
            graph_hops: 1,
            include_superseded: false,
        };
        let out = ledger.retrieve(&ctx, &EmptyStore, &[]).unwrap();
        let ids: BTreeSet<&str> = out.candidates.iter().map(|c| c.fact_id.as_str()).collect();
        assert_eq!(ids, BTreeSet::from(["s1", "s2", "s3"]));

        ledger
            .on_forget(&ForgetEvent {
                space: "s1",
                fact_id: "s2",
                reason: "test",
                restored_fact_ids: &[],
                now_secs: 501,
            })
            .unwrap();
        assert_eq!(ledger.category_count("s1", "plant"), 2);
    }
}
