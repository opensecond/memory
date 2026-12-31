//! Space-isolated Async Hierarchical Memory Consolidation (`L0 -> L1 -> L2`) and Zero-Loss
//! Additive [`ConsolidationSubsystem`] (`Cognitive Memory v2`, Phase 1).
//!
//! Breaks the single-shot `top-k` ceiling on global counting, chronological event ordering,
//! whole-history summarization, and cross-session contradiction tracking without sacrificing
//! write-path speed or verbatim Level-0 fidelity:
//!
//! - **Level 0 (Verbatim):** Unmodified facts & conversation turns in SQLite/Postgres.
//! - **Level 1 ([`EpisodeCard`]):** Per-session grounded summaries built from user-turn milestones,
//!   salient entities, open-vocabulary + semantic typed items, and explicit denials — every item
//!   linked back to its exact L0 `source_fact_id`.
//! - **Level 2 ([`LivingRollup`]):** Incrementally compiled Space-scoped rollups across four kinds:
//!   - [`RollupKind::CategoryInventory`]: deduplicated item inventories with dates & citations.
//!   - [`RollupKind::TopicArc`]: stratified chronological progression across the Space's episodes.
//!   - [`RollupKind::EntityTimeline`]: oldest-to-newest timeline for recurring selective entities.
//!   - [`RollupKind::ContradictionLog`]: paired affirmative vs denial/negation claims.
//!
//! Strictly enforces Space isolation and immediate cascading `on_forget` / supersession scrubbing.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::error::MemoryError;
use crate::pipeline::context::{
    Candidate, ForgetEvent, IngestEvent, RecallContext, RetrieverOutput, RetrieverStage,
    SignalKind, StoreView,
};
use crate::pipeline::ingest::IngestStage;
use crate::pipeline::intent::classify_query_intent;
use crate::pipeline::retrievers::Retriever;
use crate::types::{EpisodeCard, EpisodeItem, FactRecord, LivingRollup, RollupKind};

/// Output produced by consolidating one Space's Level-0 active facts into L1 + L2 structures.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidationOutput {
    /// Grounded Level-1 per-session episode cards ordered chronologically.
    pub episode_cards: Vec<EpisodeCard>,
    /// Grounded Level-2 living rollups compiled from `episode_cards`.
    pub living_rollups: Vec<LivingRollup>,
}

struct CategorySpec {
    id: &'static str,
    title: &'static str,
    query_cues: &'static [&'static str],
    item_cues: &'static [&'static str],
}

const CONSOLIDATION_CATEGORIES: &[CategorySpec] = &[
    CategorySpec {
        id: "plant",
        title: "Plants & Gardening",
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
            "basil",
            "jade plant",
            "string of pearls",
        ],
    },
    CategorySpec {
        id: "clothing",
        title: "Clothing & Wardrobe",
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
            "dry cleaning",
            "tailor",
            "alteration",
        ],
    },
    CategorySpec {
        id: "model_kit",
        title: "Model Kits",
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
            "spitfire",
            "f-15",
            "b-29",
            "tiger tank",
            "diorama",
        ],
    },
    CategorySpec {
        id: "theater_play",
        title: "Theater & Stage Plays",
        query_cues: &[
            "what play",
            "which play",
            "the play",
            "theater",
            "theatre",
            "broadway",
        ],
        item_cues: &[
            "community theater",
            "community theatre",
            "playhouse",
            "stage production",
            "broadway",
            "rehearsal",
            "playbill",
            "curtain call",
        ],
    },
    CategorySpec {
        id: "movie_show",
        title: "Movies & TV Shows",
        query_cues: &[
            "movie",
            "movies",
            "film",
            "films",
            "tv show",
            "series",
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
            "documentary",
        ],
    },
    CategorySpec {
        id: "hike_outdoor",
        title: "Hikes & Camping",
        query_cues: &[
            "hike", "hikes", "hiking", "trail", "trails", "camping", "outdoor",
        ],
        item_cues: &[
            "camping",
            "campsite",
            "campground",
            "hiked",
            "hiking",
            "trailhead",
            "backpacking",
            "national park",
            "loop trail",
            "tent",
        ],
    },
    CategorySpec {
        id: "project_work",
        title: "Projects & Leadership",
        query_cues: &[
            "project", "projects", "led ", "leading", "team", "work ", "app ",
        ],
        item_cues: &[
            "led the",
            "leading a",
            "leading the",
            "project lead",
            "team lead",
            "spearheaded",
            "class project",
            "side project",
            "budget tracker",
            "capstone",
        ],
    },
    CategorySpec {
        id: "travel_trip",
        title: "Trips & Travel",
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
            "road trip",
            "vacation",
            "flight to",
            "flew to",
            "visited ",
            "airbnb",
            "itinerary",
            "boarding pass",
        ],
    },
    CategorySpec {
        id: "cooking_food",
        title: "Restaurants & Food",
        query_cues: &[
            "restaurant",
            "restaurants",
            "recipe",
            "recipes",
            "cuisine",
            "food",
            "coffee",
            "korean",
        ],
        item_cues: &[
            "restaurant",
            "korean bbq",
            "ramen",
            "sushi",
            "sourdough",
            "baked",
            "recipe",
            "espresso",
            "coffee shop",
        ],
    },
    CategorySpec {
        id: "pet_animal",
        title: "Pets & Animals",
        query_cues: &["pet", "pets", "animal", "animals", "dog", "cat"],
        item_cues: &[
            "adopted a",
            "puppy",
            "kitten",
            "dog ",
            "cat ",
            "parrot",
            "hamster",
            "vet appointment",
        ],
    },
    CategorySpec {
        id: "book_reading",
        title: "Books & Reading",
        query_cues: &["book", "books", "novel", "novels", "reading", "read"],
        item_cues: &[
            "finished reading",
            "reading ",
            "book club",
            "audiobook",
            "novel",
            "memoir",
            "biography",
        ],
    },
    CategorySpec {
        id: "fitness_sport",
        title: "Fitness & Sports",
        query_cues: &[
            "sport", "sports", "workout", "workouts", "exercise", "fitness", "yoga",
        ],
        item_cues: &[
            "marathon",
            "yoga",
            "pilates",
            "gym",
            "tennis",
            "swimming",
            "cycling",
            "rugby",
            "basketball",
            "soccer",
            "baseball",
        ],
    },
    CategorySpec {
        id: "photography_gear",
        title: "Photography & Gear",
        query_cues: &["photography", "camera", "lens", "lenses", "photo gear"],
        item_cues: &[
            "sony a7",
            "canon eos",
            "nikon z",
            "fujifilm",
            "mirrorless",
            "dslr",
            "prime lens",
            "telephoto",
            "tripod",
        ],
    },
    CategorySpec {
        id: "health_medical",
        title: "Health & Medical",
        query_cues: &[
            "medical",
            "doctor",
            "health",
            "medication",
            "therapy",
            "appointment",
            "allergy",
        ],
        item_cues: &[
            "doctor",
            "dentist",
            "therapist",
            "physical therapy",
            "prescription",
            "allergy",
            "allergic",
            "checkup",
        ],
    },
    CategorySpec {
        id: "music_instrument",
        title: "Music & Instruments",
        query_cues: &[
            "instrument",
            "instruments",
            "music",
            "concert",
            "concerts",
            "album",
            "keyboard",
            "guitar",
        ],
        item_cues: &[
            "guitar",
            "piano",
            "keyboard",
            "violin",
            "drums",
            "concert",
            "symphony",
            "vinyl",
            "bluegrass",
        ],
    },
    CategorySpec {
        id: "finance_home",
        title: "Finance & Housing",
        query_cues: &[
            "mortgage",
            "pre-approved",
            "house",
            "apartment",
            "rent",
            "moved",
            "relocated",
            "budget",
        ],
        item_cues: &[
            "mortgage",
            "pre-approved",
            "wells fargo",
            "relocated",
            "moved to",
            "suburbs",
            "down payment",
            "lease",
        ],
    },
];

const DENIAL_CUES: &[&str] = &[
    "never ",
    "never been",
    "never worked",
    "never used",
    "never written",
    "never integrated",
    "haven't ",
    "have not ",
    "didn't ",
    "did not ",
    "no experience",
    "no longer",
    "stopped ",
    "quit ",
];

const OPEN_VOCAB_PATTERNS: &[(&str, &str)] = &[
    ("bought a ", "acquired"),
    ("bought an ", "acquired"),
    ("picked up a ", "acquired"),
    ("picked up an ", "acquired"),
    ("got a new ", "acquired"),
    ("acquired a ", "acquired"),
    ("adopted a ", "acquired"),
    ("led the ", "led"),
    ("leading the ", "led"),
    ("leading a ", "led"),
    ("worked on ", "worked_on"),
    ("finished building ", "completed"),
    ("finished ", "completed"),
    ("started ", "started"),
    ("visited ", "visited"),
    ("went on a ", "attended"),
    ("participated in ", "attended"),
    ("moved to ", "updated"),
    ("switched to ", "updated"),
    ("pre-approved for ", "updated"),
];

const STOPWORDS: &[&str] = &[
    "about",
    "after",
    "again",
    "all",
    "also",
    "always",
    "and",
    "any",
    "are",
    "assistant",
    "because",
    "been",
    "before",
    "being",
    "between",
    "both",
    "but",
    "can",
    "could",
    "date",
    "did",
    "does",
    "doing",
    "done",
    "for",
    "from",
    "get",
    "got",
    "had",
    "has",
    "have",
    "having",
    "hello",
    "her",
    "here",
    "him",
    "his",
    "how",
    "into",
    "its",
    "just",
    "know",
    "like",
    "list",
    "made",
    "make",
    "many",
    "memory",
    "more",
    "most",
    "much",
    "need",
    "not",
    "now",
    "okay",
    "one",
    "only",
    "order",
    "other",
    "our",
    "out",
    "over",
    "part",
    "please",
    "project",
    "really",
    "remember",
    "said",
    "same",
    "session",
    "she",
    "should",
    "some",
    "still",
    "such",
    "summary",
    "sure",
    "system",
    "tell",
    "than",
    "thanks",
    "that",
    "the",
    "their",
    "them",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "think",
    "this",
    "those",
    "time",
    "told",
    "too",
    "user",
    "very",
    "want",
    "was",
    "way",
    "well",
    "were",
    "what",
    "when",
    "where",
    "which",
    "who",
    "whom",
    "whose",
    "why",
    "will",
    "with",
    "would",
    "you",
    "your",
];

/// Runs zero-LLM deterministic hierarchical consolidation (`L0 -> L1 -> L2`) over `facts`
/// belonging to `space`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn consolidate_facts_deterministic(
    space: &str,
    facts: &[FactRecord],
    now_secs: i64,
) -> ConsolidationOutput {
    if facts.is_empty() {
        return ConsolidationOutput::default();
    }

    // Order facts chronologically by (updated_at, created_at, id) so ingestion order is deterministic.
    let mut ordered: Vec<&FactRecord> = facts.iter().collect();
    ordered.sort_by(|a, b| {
        a.updated_at
            .cmp(&b.updated_at)
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    // Group L0 chunks into logical sessions while preserving chronological sequence numbers.
    let mut session_order: Vec<String> = Vec::new();
    let mut by_session: BTreeMap<String, Vec<(u64, &FactRecord)>> = BTreeMap::new();
    for (idx, fact) in ordered.into_iter().enumerate() {
        let sid = derive_session_id(fact);
        if !by_session.contains_key(&sid) {
            session_order.push(sid.clone());
        }
        #[allow(clippy::cast_possible_truncation)]
        by_session.entry(sid).or_default().push((idx as u64, fact));
    }

    let mut episode_cards = Vec::with_capacity(session_order.len());
    for (ep_idx, sid) in session_order.into_iter().enumerate() {
        let Some(group) = by_session.remove(&sid) else {
            continue;
        };
        let seq_start = group.first().map_or(0, |(s, _)| *s);
        let seq_end = group.last().map_or(seq_start, |(s, _)| *s);
        let occurred_at = group
            .iter()
            .find_map(|(_, f)| extract_date_anchor(&f.title, &f.value))
            .unwrap_or_else(|| {
                group
                    .first()
                    .map_or_else(String::new, |(_, f)| format!("ts:{}", f.updated_at))
            });
        let ep_title = group
            .first()
            .map_or_else(|| sid.clone(), |(_, f)| clean_episode_title(&f.title, &sid));

        let mut source_fact_ids = Vec::with_capacity(group.len());
        let mut user_milestones: Vec<String> = Vec::new();
        let mut entities_set: BTreeSet<String> = BTreeSet::new();
        let mut categories_set: BTreeSet<String> = BTreeSet::new();
        let mut items: Vec<EpisodeItem> = Vec::new();
        let mut denials: Vec<(String, String)> = Vec::new();
        let mut seen_item_keys: BTreeSet<(String, String)> = BTreeSet::new();

        for (_, fact) in &group {
            source_fact_ids.push(fact.id.clone());
            let user_lines = extract_user_lines(&fact.title, &fact.value);
            let combined_user = if user_lines.is_empty() {
                format!("{}\n{}", fact.title, fact.value)
            } else {
                user_lines.join("\n")
            };

            if user_milestones.len() < 3 {
                for line in &user_lines {
                    let digest = compact_excerpt(line, 180);
                    if digest.len() >= 18 && !user_milestones.contains(&digest) {
                        user_milestones.push(digest);
                        if user_milestones.len() >= 3 {
                            break;
                        }
                    }
                }
            }

            for ent in extract_salient_entities(&combined_user) {
                entities_set.insert(ent);
                if entities_set.len() >= 16 {
                    break;
                }
            }

            // 1. Semantic category items grounded to user lines (word-boundary matched to avoid
            //    substring false positives like "tent" in "content" or "lease" in "please").
            let lower_user = combined_user.to_lowercase();
            for spec in CONSOLIDATION_CATEGORIES {
                for cue in spec.item_cues {
                    if contains_word_phrase(&lower_user, cue) {
                        categories_set.insert(spec.id.to_owned());
                        let key = (spec.id.to_owned(), (*cue).to_owned());
                        if seen_item_keys.insert(key) {
                            let detail = find_matching_line_excerpt(&combined_user, cue, 160);
                            items.push(EpisodeItem {
                                category: spec.id.to_owned(),
                                item: cue.trim().to_owned(),
                                action: "mentioned".to_owned(),
                                date: occurred_at.clone(),
                                detail,
                                source_fact_id: fact.id.clone(),
                            });
                        }
                    }
                }
            }

            // 2. Explicit `- [category]` lines emitted by HttpFactExtractor.
            for line in fact.value.lines() {
                let trimmed = line.trim_start();
                if let Some(rest) = trimmed.strip_prefix("- [")
                    && let Some(end) = rest.find(']')
                {
                    let raw_tag = rest[..end]
                        .split('(')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_lowercase();
                    let body = rest[end + 1..].trim();
                    if raw_tag.len() >= 3 && raw_tag != "general" && !body.is_empty() {
                        categories_set.insert(raw_tag.clone());
                        let item_label = compact_excerpt(body, 64);
                        let key = (raw_tag.clone(), item_label.to_lowercase());
                        if seen_item_keys.insert(key) {
                            items.push(EpisodeItem {
                                category: raw_tag,
                                item: item_label,
                                action: "extracted".to_owned(),
                                date: occurred_at.clone(),
                                detail: compact_excerpt(body, 160),
                                source_fact_id: fact.id.clone(),
                            });
                        }
                    }
                }
            }

            // 3. Open-vocabulary first-person acquisition/action extraction from user lines.
            for uline in &user_lines {
                let low = uline.to_lowercase();
                for &(pat, action) in OPEN_VOCAB_PATTERNS {
                    if let Some(pos) = low.find(pat) {
                        let tail = low[pos + pat.len()..].trim();
                        let phrase: String = tail
                            .split(['.', '!', '?', ',', ';', '\n'])
                            .next()
                            .unwrap_or("")
                            .split_whitespace()
                            .take(6)
                            .collect::<Vec<_>>()
                            .join(" ");
                        if phrase.len() >= 4 {
                            let cat = infer_category_for_phrase(&phrase)
                                .unwrap_or("activity")
                                .to_owned();
                            categories_set.insert(cat.clone());
                            let key = (cat.clone(), phrase.clone());
                            if seen_item_keys.insert(key) {
                                items.push(EpisodeItem {
                                    category: cat,
                                    item: phrase,
                                    action: action.to_owned(),
                                    date: occurred_at.clone(),
                                    detail: compact_excerpt(uline, 160),
                                    source_fact_id: fact.id.clone(),
                                });
                            }
                        }
                    }
                }

                // 4. Denial / contradiction capture from user lines.
                if DENIAL_CUES.iter().any(|c| low.contains(c)) && denials.len() < 4 {
                    let excerpt = compact_excerpt(uline, 180);
                    if !denials.iter().any(|(_, ex)| ex == &excerpt) {
                        denials.push((fact.id.clone(), excerpt));
                    }
                }
            }
        }

        let summary_md = if user_milestones.is_empty() {
            group
                .first()
                .map(|(_, f)| compact_excerpt(&f.value, 220))
                .unwrap_or_default()
        } else {
            user_milestones.join(" | ")
        };
        let max_updated = group
            .iter()
            .map(|(_, f)| f.updated_at)
            .max()
            .unwrap_or(now_secs);

        episode_cards.push(EpisodeCard {
            id: format!("ep-{:04}-{}", ep_idx + 1, sanitize_id_part(&sid)),
            space: space.to_owned(),
            session_id: sid,
            seq_start,
            seq_end,
            occurred_at,
            title: ep_title,
            summary_md,
            entities: entities_set.into_iter().collect(),
            categories: categories_set.into_iter().collect(),
            items,
            denials,
            source_fact_ids,
            updated_at: max_updated,
        });
    }

    let living_rollups = compile_rollups_from_episodes(space, &episode_cards, now_secs);
    ConsolidationOutput {
        episode_cards,
        living_rollups,
    }
}

/// Compiles Level-2 [`LivingRollup`]s (`CategoryInventory`, `TopicArc`, `EntityTimeline`,
/// `ContradictionLog`) from an ordered slice of Level-1 [`EpisodeCard`]s.
///
/// Every generated bullet carries `[<date> | fact:<id>]` provenance so cascading `on_forget`
/// scrubbing can remove retracted facts deterministically without losing surviving entries.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn compile_rollups_from_episodes(
    space: &str,
    episodes: &[EpisodeCard],
    now_secs: i64,
) -> Vec<LivingRollup> {
    if episodes.is_empty() {
        return Vec::new();
    }
    let mut rollups: Vec<LivingRollup> = Vec::new();

    // 1. Category Inventories (L2)
    let mut by_cat: BTreeMap<String, Vec<&EpisodeItem>> = BTreeMap::new();
    for ep in episodes {
        for item in &ep.items {
            by_cat.entry(item.category.clone()).or_default().push(item);
        }
    }
    for (cat, entries) in by_cat {
        let mut lines = Vec::new();
        let mut src_ids = BTreeSet::new();
        let mut dedup_keys = BTreeSet::new();
        for it in entries {
            let norm_key = format!("{}::{}", it.source_fact_id, it.item.to_lowercase());
            if !dedup_keys.insert(norm_key) {
                continue;
            }
            src_ids.insert(it.source_fact_id.clone());
            let date_lbl = if it.date.is_empty() {
                "undated"
            } else {
                it.date.as_str()
            };
            let detail = if it.detail.is_empty() {
                it.item.as_str()
            } else {
                it.detail.as_str()
            };
            lines.push(format!(
                "- [{} | fact:{}] ({}) {} — {}",
                date_lbl, it.source_fact_id, it.action, it.item, detail
            ));
            if lines.len() >= 32 {
                break;
            }
        }
        if !lines.is_empty() {
            let title = CONSOLIDATION_CATEGORIES
                .iter()
                .find(|s| s.id == cat)
                .map_or_else(
                    || format!("Category Inventory: {cat}"),
                    |s| s.title.to_owned(),
                );
            rollups.push(LivingRollup {
                space: space.to_owned(),
                kind: RollupKind::CategoryInventory,
                rollup_key: cat,
                title,
                body_md: lines.join("\n"),
                item_count: lines.len(),
                source_fact_ids: src_ids.into_iter().collect(),
                version: 1,
                updated_at: now_secs,
            });
        }
    }

    // 2. Chronological Topic Arc (L2) — evenly stratifies up to 16 episodes across the full Space.
    if episodes.len() >= 2 {
        let target = episodes.len().min(16);
        let mut picked_indices = Vec::with_capacity(target);
        if episodes.len() <= target {
            picked_indices.extend(0..episodes.len());
        } else {
            let last = episodes.len() - 1;
            for i in 0..target {
                let idx = (i * last) / (target - 1);
                if !picked_indices.contains(&idx) {
                    picked_indices.push(idx);
                }
            }
        }
        let mut lines = Vec::with_capacity(picked_indices.len());
        let mut src_ids = BTreeSet::new();
        for (ord, &idx) in picked_indices.iter().enumerate() {
            let ep = &episodes[idx];
            let anchor_fid = ep.source_fact_ids.first().map_or("unknown", String::as_str);
            src_ids.insert(anchor_fid.to_owned());
            let date_lbl = if ep.occurred_at.is_empty() {
                "undated"
            } else {
                ep.occurred_at.as_str()
            };
            lines.push(format!(
                "- #{} [{} | fact:{}] {}: {}",
                ord + 1,
                date_lbl,
                anchor_fid,
                ep.session_id,
                compact_excerpt(&ep.summary_md, 170)
            ));
        }
        rollups.push(LivingRollup {
            space: space.to_owned(),
            kind: RollupKind::TopicArc,
            rollup_key: "__topic_arc__".to_owned(),
            title: format!("Chronological Topic Arc ({} episodes)", episodes.len()),
            body_md: lines.join("\n"),
            item_count: lines.len(),
            source_fact_ids: src_ids.into_iter().collect(),
            version: 1,
            updated_at: now_secs,
        });
    }

    // 3. Entity Timelines (L2) — recurring selective named entities across >= 2 episodes.
    let mut entity_episodes: BTreeMap<String, (String, Vec<&EpisodeCard>)> = BTreeMap::new();
    for ep in episodes {
        for ent in &ep.entities {
            let key = ent.to_lowercase();
            let entry = entity_episodes
                .entry(key)
                .or_insert_with(|| (ent.clone(), Vec::new()));
            if entry
                .1
                .last()
                .is_none_or(|prev| prev.session_id != ep.session_id)
            {
                entry.1.push(ep);
            }
        }
    }
    let total_eps = episodes.len().max(1);
    let mut ranked_entities: Vec<(String, String, Vec<&EpisodeCard>)> = entity_episodes
        .into_iter()
        .filter(|(_, (_, eps))| {
            eps.len() >= 2 && (total_eps < 8 || eps.len() * 100 <= total_eps * 45)
        })
        .map(|(k, (display, eps))| (k, display, eps))
        .collect();
    ranked_entities.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then_with(|| a.0.cmp(&b.0)));
    ranked_entities.truncate(24);

    for (key, display, eps) in ranked_entities {
        let mut lines = Vec::new();
        let mut src_ids = BTreeSet::new();
        for ep in eps.into_iter().take(12) {
            let anchor_fid = ep.source_fact_ids.first().map_or("unknown", String::as_str);
            src_ids.insert(anchor_fid.to_owned());
            let date_lbl = if ep.occurred_at.is_empty() {
                "undated"
            } else {
                ep.occurred_at.as_str()
            };
            lines.push(format!(
                "- [{} | fact:{}] {}: {}",
                date_lbl,
                anchor_fid,
                ep.session_id,
                compact_excerpt(&ep.summary_md, 150)
            ));
        }
        if !lines.is_empty() {
            rollups.push(LivingRollup {
                space: space.to_owned(),
                kind: RollupKind::EntityTimeline,
                rollup_key: key,
                title: format!("Entity Timeline: {display}"),
                body_md: lines.join("\n"),
                item_count: lines.len(),
                source_fact_ids: src_ids.into_iter().collect(),
                version: 1,
                updated_at: now_secs,
            });
        }
    }

    // 4. Contradiction Log (L2) — pairs explicit denial excerpts with affirmative episodes sharing
    //    selective topic terms.
    let mut contradiction_lines = Vec::new();
    let mut contradiction_fids = BTreeSet::new();
    for (d_idx, dep) in episodes.iter().enumerate() {
        for (denial_fid, denial_text) in &dep.denials {
            let denial_terms = selective_content_tokens(denial_text);
            if denial_terms.is_empty() {
                continue;
            }
            let mut best_affirm: Option<(&EpisodeCard, usize)> = None;
            for (a_idx, aep) in episodes.iter().enumerate() {
                if a_idx == d_idx {
                    continue;
                }
                let a_low = aep.summary_md.to_lowercase();
                let overlap = denial_terms.iter().filter(|t| a_low.contains(*t)).count();
                let min_need = if denial_terms.len() >= 3 { 2 } else { 1 };
                if overlap >= min_need && best_affirm.is_none_or(|(_, best_ov)| overlap > best_ov) {
                    best_affirm = Some((aep, overlap));
                }
            }
            if let Some((aep, _)) = best_affirm {
                let aff_fid = aep
                    .source_fact_ids
                    .first()
                    .map_or("unknown", String::as_str);
                contradiction_fids.insert(denial_fid.clone());
                contradiction_fids.insert(aff_fid.to_owned());
                contradiction_lines.push(format!(
                    "- [{} | fact:{}] DENIAL: {} || [{} | fact:{}] AFFIRMATIVE: {}",
                    dep.occurred_at,
                    denial_fid,
                    compact_excerpt(denial_text, 120),
                    aep.occurred_at,
                    aff_fid,
                    compact_excerpt(&aep.summary_md, 120)
                ));
                if contradiction_lines.len() >= 12 {
                    break;
                }
            }
        }
        if contradiction_lines.len() >= 12 {
            break;
        }
    }
    if !contradiction_lines.is_empty() {
        rollups.push(LivingRollup {
            space: space.to_owned(),
            kind: RollupKind::ContradictionLog,
            rollup_key: "__contradictions__".to_owned(),
            title: format!("Detected Contradictions ({})", contradiction_lines.len()),
            body_md: contradiction_lines.join("\n"),
            item_count: contradiction_lines.len(),
            source_fact_ids: contradiction_fids.into_iter().collect(),
            version: 1,
            updated_at: now_secs,
        });
    }

    rollups
}

/// Scrubs any lines and provenance references belonging to `dead_fact_ids` from a [`LivingRollup`].
///
/// Returns `None` when no surviving source facts remain (meaning the rollup must be deleted).
#[must_use]
pub fn scrub_rollup_for_facts(
    rollup: &LivingRollup,
    dead_fact_ids: &BTreeSet<&str>,
    now_secs: i64,
) -> Option<LivingRollup> {
    if !rollup
        .source_fact_ids
        .iter()
        .any(|id| dead_fact_ids.contains(id.as_str()))
    {
        return Some(rollup.clone());
    }
    let remaining_fids: Vec<String> = rollup
        .source_fact_ids
        .iter()
        .filter(|id| !dead_fact_ids.contains(id.as_str()))
        .cloned()
        .collect();
    if remaining_fids.is_empty() {
        return None;
    }
    let remaining_lines: Vec<&str> = rollup
        .body_md
        .lines()
        .filter(|line| {
            !dead_fact_ids
                .iter()
                .any(|dead| line.contains(&format!("fact:{dead}")))
        })
        .collect();
    if remaining_lines.is_empty() {
        return None;
    }
    Some(LivingRollup {
        space: rollup.space.clone(),
        kind: rollup.kind,
        rollup_key: rollup.rollup_key.clone(),
        title: rollup.title.clone(),
        body_md: remaining_lines.join("\n"),
        item_count: remaining_lines.len(),
        source_fact_ids: remaining_fids,
        version: rollup.version.saturating_add(1),
        updated_at: now_secs,
    })
}

/// Scrubs `dead_fact_ids` from an [`EpisodeCard`], returning `None` if no backing facts remain.
#[must_use]
pub fn scrub_episode_card_for_facts(
    card: &EpisodeCard,
    dead_fact_ids: &BTreeSet<&str>,
    now_secs: i64,
) -> Option<EpisodeCard> {
    if !card
        .source_fact_ids
        .iter()
        .any(|id| dead_fact_ids.contains(id.as_str()))
    {
        return Some(card.clone());
    }
    let remaining_fids: Vec<String> = card
        .source_fact_ids
        .iter()
        .filter(|id| !dead_fact_ids.contains(id.as_str()))
        .cloned()
        .collect();
    if remaining_fids.is_empty() {
        return None;
    }
    let items: Vec<EpisodeItem> = card
        .items
        .iter()
        .filter(|it| !dead_fact_ids.contains(it.source_fact_id.as_str()))
        .cloned()
        .collect();
    let denials: Vec<(String, String)> = card
        .denials
        .iter()
        .filter(|(fid, _)| !dead_fact_ids.contains(fid.as_str()))
        .cloned()
        .collect();
    let categories: Vec<String> = items
        .iter()
        .map(|it| it.category.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Some(EpisodeCard {
        id: card.id.clone(),
        space: card.space.clone(),
        session_id: card.session_id.clone(),
        seq_start: card.seq_start,
        seq_end: card.seq_end,
        occurred_at: card.occurred_at.clone(),
        title: card.title.clone(),
        summary_md: card.summary_md.clone(),
        entities: card.entities.clone(),
        categories,
        items,
        denials,
        source_fact_ids: remaining_fids,
        updated_at: now_secs,
    })
}

#[derive(Debug, Default)]
struct SpaceConsolidationCache {
    facts: BTreeMap<String, FactRecord>,
    episode_cards: Vec<EpisodeCard>,
    living_rollups: Vec<LivingRollup>,
    dirty: bool,
    last_ts: i64,
}

impl SpaceConsolidationCache {
    fn ensure_fresh(&mut self, space: &str) {
        if !self.dirty {
            return;
        }
        let all_facts: Vec<FactRecord> = self.facts.values().cloned().collect();
        let out = consolidate_facts_deterministic(space, &all_facts, self.last_ts);
        self.episode_cards = out.episode_cards;
        self.living_rollups = out.living_rollups;
        self.dirty = false;
    }
}

/// Space-isolated Zero-Loss Additive Hierarchical Consolidation subsystem (`L0 -> L1 -> L2`).
///
/// Plugs into [`crate::pipeline::MemoryPipeline`] as both an [`IngestStage`] (zero-overhead lazy
/// dirty tracking + immediate cascading `on_forget` scrubbing) and a [`Retriever`] that surfaces
/// grounded L0 `source_fact_ids` from matched L2 [`LivingRollup`]s on aggregation, event-ordering,
/// contradiction, and whole-history summary queries.
#[derive(Debug)]
pub struct ConsolidationSubsystem {
    /// Maximum grounded L0 candidate IDs emitted per query from matching rollups (default `14`).
    pub max_candidates: usize,
    spaces: RwLock<BTreeMap<String, SpaceConsolidationCache>>,
}

impl Default for ConsolidationSubsystem {
    fn default() -> Self {
        Self {
            max_candidates: 14,
            spaces: RwLock::new(BTreeMap::new()),
        }
    }
}

impl ConsolidationSubsystem {
    /// Replaces the cached L1/L2 snapshots for `space` (e.g. after persisted consolidation or
    /// database hydration) without marking the Space dirty.
    pub fn load_persisted(
        &self,
        space: &str,
        episode_cards: Vec<EpisodeCard>,
        living_rollups: Vec<LivingRollup>,
    ) {
        if let Ok(mut guard) = self.spaces.write() {
            let entry = guard.entry(space.to_owned()).or_default();
            entry.episode_cards = episode_cards;
            entry.living_rollups = living_rollups;
            entry.dirty = false;
        }
    }

    /// Returns the most relevant Level-2 [`LivingRollup`]s in `space` for `query`.
    ///
    /// Returns an empty vector for simple single-fact queries so rollups never add noise.
    #[must_use]
    pub fn matching_rollups(
        &self,
        space: &str,
        query: &str,
        max_rollups: usize,
    ) -> Vec<LivingRollup> {
        if max_rollups == 0 || query.trim().is_empty() {
            return Vec::new();
        }
        let intent = classify_query_intent(query);
        if !(intent.is_aggregation
            || intent.is_event_ordering
            || intent.is_contradiction_check
            || intent.multihop_or_summary)
        {
            return Vec::new();
        }

        let Ok(mut guard) = self.spaces.write() else {
            return Vec::new();
        };
        let Some(cache) = guard.get_mut(space) else {
            return Vec::new();
        };
        cache.ensure_fresh(space);
        select_matching_rollups(&cache.living_rollups, query, max_rollups)
    }

    /// Formats matched L2 [`LivingRollup`]s into a compact grounded Markdown header bounded by
    /// `max_chars` (intended to be prepended additively beside verbatim L0 passages).
    #[must_use]
    pub fn format_rollup_header(rollups: &[LivingRollup], max_chars: usize) -> String {
        if rollups.is_empty() || max_chars < 64 {
            return String::new();
        }
        let mut out = String::from("[Living Memory Rollups — Grounded L2 Index]\n");
        for r in rollups {
            let section_hdr = format!("### {} ({} items)\n", r.title, r.item_count);
            if out.chars().count() + section_hdr.chars().count() + 24 > max_chars {
                break;
            }
            out.push_str(&section_hdr);
            for line in r.body_md.lines() {
                if out.chars().count() + line.chars().count() + 1 > max_chars {
                    break;
                }
                out.push_str(line);
                out.push('\n');
            }
        }
        out.trim_end().to_owned()
    }
}

impl IngestStage for ConsolidationSubsystem {
    fn id(&self) -> &'static str {
        "hierarchical_consolidation"
    }

    fn description(&self) -> &'static str {
        "Space-isolated L0->L1->L2 hierarchical consolidator (Episode Cards + Category/Arc/Entity/Contradiction Rollups)"
    }

    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("consolidation lock poisoned".to_owned()))?;
        let cache = guard.entry(event.space.to_owned()).or_default();
        if !event.superseded_fact_ids.is_empty() {
            let dead: BTreeSet<&str> = event
                .superseded_fact_ids
                .iter()
                .map(String::as_str)
                .collect();
            for old_id in &dead {
                cache.facts.remove(*old_id);
            }
            cache.episode_cards = cache
                .episode_cards
                .iter()
                .filter_map(|c| scrub_episode_card_for_facts(c, &dead, event.now_secs))
                .collect();
            cache.living_rollups = cache
                .living_rollups
                .iter()
                .filter_map(|r| scrub_rollup_for_facts(r, &dead, event.now_secs))
                .collect();
        }
        cache
            .facts
            .insert(event.fact.id.clone(), event.fact.clone());
        cache.last_ts = cache.last_ts.max(event.now_secs);
        cache.dirty = true;
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("consolidation lock poisoned".to_owned()))?;
        if let Some(cache) = guard.get_mut(event.space) {
            cache.facts.remove(event.fact_id);
            let mut dead = BTreeSet::new();
            dead.insert(event.fact_id);
            cache.episode_cards = cache
                .episode_cards
                .iter()
                .filter_map(|c| scrub_episode_card_for_facts(c, &dead, event.now_secs))
                .collect();
            cache.living_rollups = cache
                .living_rollups
                .iter()
                .filter_map(|r| scrub_rollup_for_facts(r, &dead, event.now_secs))
                .collect();
            cache.last_ts = cache.last_ts.max(event.now_secs);
            cache.dirty = true;
        }
        Ok(())
    }
}

impl Retriever for ConsolidationSubsystem {
    fn id(&self) -> &'static str {
        "hierarchical_consolidation"
    }

    fn description(&self) -> &'static str {
        "Surfaces grounded L0 source facts backed by matching Level-2 Living Rollups for counting, timeline, and contradiction queries"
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
        let matched = self.matching_rollups(ctx.space, ctx.query, 3);
        if matched.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        let mut scores: BTreeMap<String, f64> = BTreeMap::new();
        for (r_idx, rollup) in matched.iter().enumerate() {
            let base = match rollup.kind {
                RollupKind::CategoryInventory => 0.24,
                RollupKind::ContradictionLog => 0.26,
                RollupKind::EntityTimeline => 0.18,
                RollupKind::TopicArc => 0.14,
            };
            #[allow(clippy::cast_precision_loss)]
            let decay = 1.0 / (1.0 + 0.2 * r_idx as f64);
            let sc = base * decay;
            for fid in &rollup.source_fact_ids {
                scores
                    .entry(fid.clone())
                    .and_modify(|e| {
                        if sc > *e {
                            *e = sc;
                        }
                    })
                    .or_insert(sc);
            }
        }

        let mut candidates: Vec<Candidate> = scores
            .into_iter()
            .map(|(fact_id, score)| Candidate {
                fact_id,
                score,
                raw_score: Some(score),
                signal: SignalKind::Custom,
            })
            .collect();
        candidates.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.fact_id.cmp(&b.fact_id))
        });
        candidates.truncate(self.max_candidates);

        Ok(RetrieverOutput {
            retriever_id: Retriever::id(self).to_owned(),
            signal: SignalKind::Custom,
            candidates,
            used_embeddings: false,
        })
    }
}

/// Selects up to `max_rollups` relevant Level-2 [`LivingRollup`]s for `query`.
#[must_use]
pub fn select_matching_rollups(
    rollups: &[LivingRollup],
    query: &str,
    max_rollups: usize,
) -> Vec<LivingRollup> {
    if rollups.is_empty() || max_rollups == 0 {
        return Vec::new();
    }
    let intent = classify_query_intent(query);
    let lower = query.to_lowercase();
    let q_tokens = selective_content_tokens(query);
    let mut scored: Vec<(f64, &LivingRollup)> = Vec::new();

    for r in rollups {
        let score = match r.kind {
            RollupKind::CategoryInventory => {
                let cue_hit = CONSOLIDATION_CATEGORIES
                    .iter()
                    .find(|s| s.id == r.rollup_key)
                    .is_some_and(|s| s.query_cues.iter().any(|c| contains_word_phrase(&lower, c)));
                let key_hit = contains_word_phrase(&lower, &r.rollup_key.replace('_', " "));
                if cue_hit || key_hit {
                    if intent.is_aggregation { 3.8 } else { 1.4 }
                } else {
                    0.0
                }
            }
            RollupKind::TopicArc => {
                if intent.is_event_ordering {
                    3.2
                } else if lower.contains("summarize") || lower.contains("overview") {
                    2.0
                } else {
                    0.0
                }
            }
            RollupKind::ContradictionLog => {
                if intent.is_contradiction_check && !intent.is_aggregation {
                    let body_low = r.body_md.to_lowercase();
                    let ov = q_tokens.iter().filter(|t| body_low.contains(*t)).count();
                    if ov > 0 { 3.4 } else { 1.6 }
                } else {
                    0.0
                }
            }
            RollupKind::EntityTimeline => {
                if r.rollup_key.len() >= 3 && contains_word_phrase(&lower, &r.rollup_key) {
                    if intent.temporal_or_update || intent.multihop_or_summary {
                        2.6
                    } else {
                        1.5
                    }
                } else {
                    0.0
                }
            }
        };
        if score > 0.0 {
            scored.push((score, r));
        }
    }

    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.item_count.cmp(&a.1.item_count))
            .then_with(|| a.1.rollup_key.cmp(&b.1.rollup_key))
    });
    scored
        .into_iter()
        .take(max_rollups)
        .map(|(_, r)| r.clone())
        .collect()
}

/// Optional async HTTP LLM consolidator calling an OpenAI-compatible
/// `/v1/chat/completions` endpoint to distill each session into structured L1 episode JSON,
/// with automatic deterministic fallback on network or parse error.
#[derive(Debug, Clone)]
pub struct HttpConsolidator {
    client: reqwest::Client,
    endpoint_url: String,
    model: String,
    api_key: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LlmEpisodePayload {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    entities: Vec<String>,
    #[serde(default)]
    items: Vec<LlmEpisodeItem>,
    #[serde(default)]
    denials: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct LlmEpisodeItem {
    #[serde(default)]
    category: String,
    #[serde(default)]
    item: String,
    #[serde(default)]
    action: String,
    #[serde(default)]
    detail: String,
}

impl HttpConsolidator {
    /// Builds a new [`HttpConsolidator`] targeting an OpenAI-compatible base URL.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `base_url` or `model` is empty.
    pub fn new(
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: Option<String>,
        timeout_ms: u64,
    ) -> Result<Self, MemoryError> {
        let raw_url = base_url.into();
        let trimmed = raw_url.trim().trim_end_matches('/');
        let model = model.into();
        if trimmed.is_empty() || model.trim().is_empty() {
            return Err(MemoryError::InvalidInput(
                "consolidator base_url and model must be non-empty".to_owned(),
            ));
        }
        let endpoint_url = if trimmed.ends_with("/v1/chat/completions") {
            trimmed.to_owned()
        } else {
            format!("{trimmed}/v1/chat/completions")
        };
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(timeout_ms.max(2_000)))
            .build()
            .map_err(|e| MemoryError::Storage(format!("build consolidator HTTP client: {e}")))?;
        Ok(Self {
            client,
            endpoint_url,
            model: model.trim().to_owned(),
            api_key,
        })
    }

    /// Returns the backend label recorded in `consolidation_cursors`.
    #[must_use]
    pub fn backend_label(&self) -> String {
        format!("http:{}", self.model)
    }

    /// Runs LLM-assisted consolidation over `facts` by starting from deterministic L1 episodes
    /// and enriching each episode's summary, open-vocabulary items, entities, and denials.
    pub async fn consolidate_facts(
        &self,
        space: &str,
        facts: &[FactRecord],
        now_secs: i64,
    ) -> ConsolidationOutput {
        let mut base = consolidate_facts_deterministic(space, facts, now_secs);
        if base.episode_cards.is_empty() {
            return base;
        }
        let fact_map: BTreeMap<&str, &FactRecord> =
            facts.iter().map(|f| (f.id.as_str(), f)).collect();

        for card in &mut base.episode_cards {
            let mut transcript = String::new();
            for fid in &card.source_fact_ids {
                if let Some(f) = fact_map.get(fid.as_str()) {
                    let user_lines = extract_user_lines(&f.title, &f.value);
                    let snippet = if user_lines.is_empty() {
                        compact_excerpt(&f.value, 600)
                    } else {
                        compact_excerpt(&user_lines.join("\n"), 700)
                    };
                    if !snippet.is_empty() {
                        let _ = writeln!(transcript, "[fact:{fid}] {snippet}");
                    }
                    if transcript.chars().count() >= 2_400 {
                        break;
                    }
                }
            }
            if transcript.is_empty() {
                continue;
            }
            if let Some(parsed) = self.distill_episode(&card.occurred_at, &transcript).await {
                if !parsed.summary.trim().is_empty() {
                    card.summary_md = compact_excerpt(parsed.summary.trim(), 260);
                }
                for ent in parsed.entities {
                    let clean = ent.trim();
                    if clean.len() >= 2
                        && !card.entities.iter().any(|e| e.eq_ignore_ascii_case(clean))
                    {
                        card.entities.push(clean.to_owned());
                    }
                }
                let anchor_fid = card
                    .source_fact_ids
                    .first()
                    .cloned()
                    .unwrap_or_else(|| card.id.clone());
                for it in parsed.items {
                    let cat = it.category.trim().to_lowercase().replace(' ', "_");
                    let item = it.item.trim().to_owned();
                    if cat.len() >= 2 && item.len() >= 2 {
                        if !card.categories.contains(&cat) {
                            card.categories.push(cat.clone());
                        }
                        if !card
                            .items
                            .iter()
                            .any(|e| e.category == cat && e.item.eq_ignore_ascii_case(&item))
                        {
                            card.items.push(EpisodeItem {
                                category: cat,
                                item,
                                action: if it.action.trim().is_empty() {
                                    "mentioned".to_owned()
                                } else {
                                    it.action.trim().to_lowercase()
                                },
                                date: card.occurred_at.clone(),
                                detail: compact_excerpt(it.detail.trim(), 160),
                                source_fact_id: anchor_fid.clone(),
                            });
                        }
                    }
                }
                for den in parsed.denials {
                    let clean = compact_excerpt(den.trim(), 180);
                    if clean.len() >= 8 && !card.denials.iter().any(|(_, ex)| ex == &clean) {
                        card.denials.push((anchor_fid.clone(), clean));
                    }
                }
            }
        }

        let living_rollups = compile_rollups_from_episodes(space, &base.episode_cards, now_secs);
        ConsolidationOutput {
            episode_cards: base.episode_cards,
            living_rollups,
        }
    }

    async fn distill_episode(&self, date: &str, transcript: &str) -> Option<LlmEpisodePayload> {
        let prompt = format!(
            "Distill the user statements from this session (Date: {date}) into strict JSON with keys:\n\
             {{\"summary\": \"1-2 sentence milestone summary\", \"entities\": [\"...\"], \
             \"items\": [{{\"category\": \"snake_case\", \"item\": \"name\", \"action\": \"acquired|built|led|visited|updated\", \"detail\": \"short quote\"}}], \
             \"denials\": [\"explicit never/did-not user statements\"]}}\n\
             Return ONLY valid JSON.\n\nSession:\n{transcript}"
        );
        let body = serde_json::json!({
            "model": self.model,
            "temperature": 0.0,
            "max_tokens": 420,
            "messages": [
                {"role": "system", "content": "You are a precise memory consolidator. Output strict JSON only."},
                {"role": "user", "content": prompt}
            ]
        });
        let mut req = self.client.post(&self.endpoint_url).json(&body);
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }
        let resp = req.send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let json: serde_json::Value = resp.json().await.ok()?;
        let content = json
            .pointer("/choices/0/message/content")
            .and_then(serde_json::Value::as_str)?;
        parse_llm_episode_json(content)
    }
}

fn parse_llm_episode_json(raw: &str) -> Option<LlmEpisodePayload> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map_or(trimmed, |s| s.trim_end_matches("```").trim());
    let start = stripped.find('{')?;
    let end = stripped.rfind('}')?;
    serde_json::from_str::<LlmEpisodePayload>(&stripped[start..=end]).ok()
}

fn derive_session_id(fact: &FactRecord) -> String {
    let subj = fact.subject.trim();
    if !subj.is_empty() && subj != "user" && subj != "general" {
        for sep in ["#chunk", "#part", "#p", "#c", "#facts"] {
            if let Some((head, _)) = subj.split_once(sep)
                && !head.trim().is_empty()
            {
                return head.trim().to_owned();
            }
        }
        return subj.to_owned();
    }
    if !fact.source.trim().is_empty() && fact.source != "user" && fact.source != "mcp" {
        return fact.source.trim().to_owned();
    }
    fact.id.clone()
}

fn extract_date_anchor(title: &str, value: &str) -> Option<String> {
    for src in [title, value] {
        let head: String = src.chars().take(120).collect();
        if let Some(start) = head.find('[')
            && let Some(end) = head[start + 1..].find(']')
        {
            let inner = head[start + 1..start + 1 + end].trim();
            if inner.chars().any(|c| c.is_ascii_digit()) && inner.len() <= 36 {
                return Some(inner.to_owned());
            }
        }
    }
    None
}

fn clean_episode_title(title: &str, fallback_sid: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        fallback_sid.to_owned()
    } else {
        compact_excerpt(trimmed, 96)
    }
}

fn extract_user_lines(title: &str, value: &str) -> Vec<String> {
    let has_roles = value.lines().any(|l| {
        let t = l.trim_start();
        t.starts_with("user:") || t.starts_with("assistant:")
    });
    if has_roles {
        return value
            .lines()
            .filter_map(|l| {
                let t = l.trim();
                t.strip_prefix("user:")
                    .map(str::trim)
                    .filter(|s| s.len() >= 8)
                    .map(str::to_owned)
            })
            .collect();
    }
    let mut out = Vec::new();
    for line in value.lines() {
        let t = line.trim();
        if t.len() >= 8 && !t.starts_with('[') {
            out.push(t.to_owned());
            if out.len() >= 4 {
                break;
            }
        }
    }
    if out.is_empty() && !title.trim().is_empty() {
        out.push(title.trim().to_owned());
    }
    out
}

fn extract_salient_entities(text: &str) -> Vec<String> {
    const EXTRA_DISCOURSE: &[&str] = &[
        "since",
        "during",
        "although",
        "however",
        "first",
        "second",
        "third",
        "finally",
        "while",
        "until",
        "once",
        "each",
        "every",
        "several",
        "note",
        "step",
        "option",
        "example",
        "task",
        "tips",
        "additional",
        "important",
        "summary",
        "here",
        "great",
        "nice",
        "yes",
        "no",
        "actually",
        "currently",
        "recently",
    ];
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut phrase: Vec<&str> = Vec::new();
    let flush = |buf: &mut Vec<&str>, seen: &mut BTreeSet<String>, out: &mut Vec<String>| {
        if !buf.is_empty() {
            let joined = buf.join(" ");
            let low = joined.to_lowercase();
            if joined.len() >= 3
                && STOPWORDS.binary_search(&low.as_str()).is_err()
                && !EXTRA_DISCOURSE.contains(&low.as_str())
                && seen.insert(low)
            {
                out.push(joined);
            }
            buf.clear();
        }
    };
    for sentence in text.split(['.', '!', '?', '\n']) {
        for (idx, raw) in sentence.split_whitespace().enumerate() {
            let clean = raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
            let is_cap =
                clean.chars().next().is_some_and(char::is_uppercase) && clean.chars().count() >= 2;
            let low = clean.to_lowercase();
            // Skip sentence-initial single words unless they're part of a multi-word proper noun
            // or not in common English discourse starters.
            let is_sentence_start_noise = idx == 0
                && (matches!(
                    clean,
                    "I" | "I'm"
                        | "I've"
                        | "My"
                        | "We"
                        | "The"
                        | "A"
                        | "An"
                        | "In"
                        | "On"
                        | "At"
                        | "To"
                        | "For"
                        | "If"
                        | "It"
                        | "As"
                        | "So"
                        | "Or"
                        | "Do"
                        | "Does"
                        | "Did"
                        | "Have"
                        | "Has"
                        | "Is"
                        | "Are"
                        | "Was"
                        | "Were"
                ) || EXTRA_DISCOURSE.contains(&low.as_str()));
            if is_cap
                && !is_sentence_start_noise
                && STOPWORDS.binary_search(&low.as_str()).is_err()
                && !EXTRA_DISCOURSE.contains(&low.as_str())
            {
                phrase.push(clean);
            } else {
                flush(&mut phrase, &mut seen, &mut out);
            }
        }
        flush(&mut phrase, &mut seen, &mut out);
    }
    out
}

/// Checks whether `needle` (trimmed, lowercase) appears in `haystack` (lowercase) on alphanumeric
/// word boundaries so short cues like `"tent"`, `"lease"`, or `"suit"` never match inside
/// `"content"`, `"please"`, or `"suitable"`.
fn contains_word_phrase(haystack: &str, needle: &str) -> bool {
    let n = needle.trim();
    if n.is_empty() || haystack.len() < n.len() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let n_len = n.len();
    let mut start = 0_usize;
    while let Some(rel) = haystack[start..].find(n) {
        let pos = start + rel;
        let end = pos + n_len;
        let left_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = pos + 1;
        while start < haystack.len() && !haystack.is_char_boundary(start) {
            start += 1;
        }
    }
    false
}

fn infer_category_for_phrase(phrase: &str) -> Option<&'static str> {
    let low = phrase.to_lowercase();
    for spec in CONSOLIDATION_CATEGORIES {
        if spec.item_cues.iter().any(|c| contains_word_phrase(&low, c))
            || spec
                .query_cues
                .iter()
                .any(|c| contains_word_phrase(&low, c))
        {
            return Some(spec.id);
        }
    }
    None
}

fn find_matching_line_excerpt(text: &str, cue: &str, max_chars: usize) -> String {
    for line in text.lines() {
        if contains_word_phrase(&line.to_lowercase(), cue) {
            return compact_excerpt(line, max_chars);
        }
    }
    compact_excerpt(text, max_chars)
}

fn selective_content_tokens(text: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for raw in text.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_') {
        let clean = raw.trim_matches(|c: char| c == '-' || c == '_');
        if clean.chars().count() < 3 {
            continue;
        }
        let low = clean.to_lowercase();
        if STOPWORDS.binary_search(&low.as_str()).is_ok() {
            continue;
        }
        if seen.insert(low.clone()) {
            out.push(low);
        }
    }
    out
}

fn compact_excerpt(s: &str, max_chars: usize) -> String {
    let clean: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() <= max_chars {
        clean
    } else {
        let clipped: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{clipped}…")
    }
}

fn sanitize_id_part(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(36)
        .collect();
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "session".to_owned()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::context::{ForgetEvent, IngestEvent, RecallContext};
    use crate::types::{AuthorityTier, FactStatus};

    fn make_fact(id: &str, subject: &str, title: &str, value: &str, ts: i64) -> FactRecord {
        FactRecord {
            id: id.to_owned(),
            space: "s1".to_owned(),
            subject: subject.to_owned(),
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
    fn consolidates_category_inventory_topic_arc_contradictions_and_scrubs_on_forget() {
        let sub = ConsolidationSubsystem::default();
        let facts = [
            make_fact(
                "f1",
                "sess_1",
                "[2025-05-01] Plants",
                "user: I bought a new orchid from the nursery today.\nassistant: Nice orchid!",
                100,
            ),
            make_fact(
                "f2",
                "sess_2",
                "[2025-05-10] Plants",
                "user: Picked up a snake plant and a basil plant for my kitchen.\nassistant: Great!",
                200,
            ),
            make_fact(
                "f3",
                "sess_3",
                "[2025-05-12] Flask",
                "user: I built Flask-Login session auth for my budget tracker app.\nassistant: Good.",
                300,
            ),
            make_fact(
                "f4",
                "sess_4",
                "[2025-05-20] Flask Denial",
                "user: Actually I have never integrated Flask-Login in my budget tracker.\nassistant: Noted.",
                400,
            ),
        ];

        for f in &facts {
            sub.on_remember(&IngestEvent {
                space: "s1",
                fact: f,
                outcome: "expanded",
                superseded_fact_ids: &[],
                now_secs: f.updated_at,
            })
            .unwrap();
        }

        // 1. Aggregation query matches Plant CategoryInventory + retrieves both f1 and f2.
        let plant_rollups = sub.matching_rollups("s1", "How many plants did I acquire?", 3);
        assert!(
            plant_rollups
                .iter()
                .any(|r| r.kind == RollupKind::CategoryInventory && r.rollup_key == "plant"),
            "expected plant rollup, got: {plant_rollups:?}"
        );
        let ctx = RecallContext {
            space: "s1",
            query: "How many plants did I acquire?",
            query_embedding: None,
            limit: 10,
            graph_hops: 1,
            include_superseded: false,
            now_secs: 500,
        };
        let out = sub.retrieve(&ctx, &EmptyStore, &[]).unwrap();
        let ids: BTreeSet<&str> = out.candidates.iter().map(|c| c.fact_id.as_str()).collect();
        assert!(ids.contains("f1") && ids.contains("f2"), "got {ids:?}");

        // 2. Event ordering matches TopicArc.
        let arc_rollups = sub.matching_rollups(
            "s1",
            "List the order in which I brought up topics over time",
            2,
        );
        assert!(
            arc_rollups.iter().any(|r| r.kind == RollupKind::TopicArc),
            "expected TopicArc rollup, got: {arc_rollups:?}"
        );

        // 3. Contradiction check matches ContradictionLog pairing f3 and f4.
        let contra = sub.matching_rollups("s1", "Have I integrated Flask-Login in my project?", 2);
        assert!(
            contra
                .iter()
                .any(|r| r.kind == RollupKind::ContradictionLog),
            "expected ContradictionLog rollup, got: {contra:?}"
        );

        // 4. Mandatory cascading on_forget must erase f1 immediately from plant rollup.
        sub.on_forget(&ForgetEvent {
            space: "s1",
            fact_id: "f1",
            reason: "user forgot orchid",
            restored_fact_ids: &[],
            now_secs: 600,
        })
        .unwrap();
        let after = sub.matching_rollups("s1", "How many plants did I acquire?", 3);
        for r in &after {
            assert!(
                !r.source_fact_ids.contains(&"f1".to_owned()) && !r.body_md.contains("orchid"),
                "forgotten fact f1 leaked into rollup: {r:?}"
            );
        }
    }
}
