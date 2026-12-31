//! What the Studio map shows: saved links, close pairs, and concepts nobody wrote down yet.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::affinity::AffinityBasis;
use crate::error::MemoryError;
use crate::store::{MAX_LISTED_FACTS, MemoryEngine};

/// Close pairs kept per memory. More would turn the map into a hairball.
const CLOSE_PER_MEMORY: usize = 3;

/// How many replacements are followed from a link's stored endpoint to the current version.
const MAX_VERSION_HOPS: usize = 32;

/// A saved link between two live memories (or a memory and an idea).
#[derive(Debug, Serialize)]
struct MapLink {
    space: String,
    from: String,
    to: String,
    kind: String,
    weight: f64,
    rationale: Option<String>,
    /// Endpoints as stored, which may name earlier versions. Unlinking needs these.
    stored: Vec<[String; 2]>,
}

/// A concept that links point to, but that no memory describes yet.
#[derive(Debug, Serialize)]
struct MapIdea {
    id: String,
    space: String,
    title: String,
    about: Option<String>,
}

#[derive(Debug, Serialize)]
struct MapPair {
    space: String,
    a: String,
    b: String,
    similarity: f64,
    strength: f64,
}

#[derive(Debug, Default, Serialize)]
pub(super) struct MapView {
    ideas: Vec<MapIdea>,
    links: Vec<MapLink>,
    near: Vec<MapPair>,
    basis: BTreeMap<String, AffinityBasis>,
}

/// Collects the map of the given Spaces.
pub(super) fn map_view(
    engine: &MemoryEngine,
    spaces: &[String],
    now_secs: i64,
) -> Result<MapView, MemoryError> {
    let mut view = MapView::default();
    for space in spaces {
        add_links(&mut view, engine, space, now_secs)?;
        let close = engine.affinities(Some(space), CLOSE_PER_MEMORY)?;
        view.basis.insert(space.clone(), close.basis);
        view.near.extend(close.pairs.into_iter().map(|p| MapPair {
            space: space.clone(),
            a: p.a,
            b: p.b,
            similarity: p.similarity,
            strength: p.strength,
        }));
    }
    Ok(view)
}

fn add_links(
    view: &mut MapView,
    engine: &MemoryEngine,
    space: &str,
    now_secs: i64,
) -> Result<(), MemoryError> {
    let live: BTreeSet<String> = engine
        .list_facts(Some(space), Some("live"), None, MAX_LISTED_FACTS)?
        .into_iter()
        .map(|f| f.id)
        .collect();
    let graph = engine.graph_inspect_at(Some(space), None, 1, now_secs)?;
    let ideas: BTreeSet<String> = graph
        .nodes
        .iter()
        .filter(|n| n.fact_id.is_none())
        .map(|n| n.concept_id.clone())
        .collect();

    // Links stay on the version they were made with, so follow it to the one that holds now.
    let current = |stored: &str| -> Result<Option<String>, MemoryError> {
        let mut id = stored.to_owned();
        for _ in 0..MAX_VERSION_HOPS {
            if live.contains(&id) || ideas.contains(&id) {
                return Ok(Some(id));
            }
            match engine
                .get_fact(Some(space), &id)?
                .and_then(|f| f.superseded_by)
            {
                Some(next) => id = next,
                None => return Ok(None),
            }
        }
        Ok(None)
    };

    let mut links: BTreeMap<(String, String, String), MapLink> = BTreeMap::new();
    for edge in graph.edges {
        let (Some(from), Some(to)) = (
            current(&edge.from_concept_id)?,
            current(&edge.to_concept_id)?,
        ) else {
            continue;
        };
        if from == to {
            continue;
        }
        links
            .entry((from.clone(), to.clone(), edge.kind.clone()))
            .or_insert_with(|| MapLink {
                space: space.to_owned(),
                from,
                to,
                kind: edge.kind,
                weight: edge.weight,
                rationale: edge.rationale,
                stored: Vec::new(),
            })
            .stored
            .push([edge.from_concept_id, edge.to_concept_id]);
    }

    let linked: BTreeSet<&str> = links
        .values()
        .flat_map(|l| [l.from.as_str(), l.to.as_str()])
        .collect();
    for node in graph.nodes {
        if node.fact_id.is_some() {
            continue;
        }
        let about = Some(node.intuition.trim())
            .filter(|text| !text.is_empty() && *text != node.title)
            .map(str::to_owned);
        if about.is_some() || linked.contains(node.concept_id.as_str()) {
            view.ideas.push(MapIdea {
                id: node.concept_id,
                space: space.to_owned(),
                title: node.title,
                about,
            });
        }
    }
    view.links.extend(links.into_values());
    Ok(())
}
