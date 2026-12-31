// Reads the engine's digests. They are written for language models, one line per memory, such as
// `- #3 [ts:1767139200 | fact:work/note/prices] What it costs: 29 a month…`. Here those lines
// become entries a page can lay out; a digest written as prose stays prose.

const ENTRY = /^\s*[-*]\s+(?:#\d+\s+)?\[([^\]|]*)\|\s*fact:([^\]\s,|]+)[^\]]*\]/;

/** Names that say nothing as a topic: the engine also collects sentences about "two". */
const EMPTY = /^(one|two|three|four|five|six|seven|eight|nine|ten|first|second|third|\d+)$/i;

/** @returns `[{ id, at, text }]`, or null when the digest is prose. */
export function entries(body) {
  const lines = body.split('\n').filter((line) => line.trim());
  const found = lines.map((line) => ENTRY.exec(line)).filter(Boolean);
  if (!found.length || found.length < lines.length * 0.6) return null;
  return found.map(({ 0: label, 1: when, 2: id, input: line }) => {
    const stamp = /^ts:(\d+)$/.exec(when.trim());
    return { id, at: stamp ? Number(stamp[1]) : null, text: line.slice(label.length).trim() };
  });
}

/** What a digest is about, without the engine's own label in front. */
export const topicOf = ({ title }) => title.replace(/^(Entity Timeline|Category Inventory|Chronological Topic Arc)\s*:?\s*/i, '').replace(/^\(\d+ \w+\)$/, '').trim();

/**
 * Digests worth reading, the widest first. Several about exactly the same memories become one, and
 * one about a single memory says nothing new. The engine's list of possible contradictions stays
 * out as well: real ones are asked about on Home.
 */
export function readable(rollups) {
  const groups = new Map();
  for (const rollup of rollups) {
    const topic = topicOf(rollup);
    if (rollup.kind === 'contradiction_log' || (rollup.kind === 'entity_timeline' && EMPTY.test(topic))) continue;
    if (rollup.source_fact_ids.length === 1) continue;
    const key = [rollup.space, rollup.kind, ...[...rollup.source_fact_ids].sort()].join('|');
    const same = rollup.source_fact_ids.length ? groups.get(key) : null;
    if (same) same.topics.push(topic);
    else groups.set(key || `${rollup.space}|${rollup.kind}|${rollup.rollup_key}`, { ...rollup, topics: [topic] });
  }
  const rank = { topic_arc: 0, entity_timeline: 1, category_inventory: 2 };
  return [...groups.values()].sort((a, b) => (rank[a.kind] ?? 3) - (rank[b.kind] ?? 3) || b.item_count - a.item_count || b.updated_at - a.updated_at);
}
