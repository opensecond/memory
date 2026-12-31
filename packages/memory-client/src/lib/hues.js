// Every Space keeps one colour everywhere: its dot, its cards, and its land on the map.
// The palette (tokens.css, --h0 to --h7) is checked for colour-blind readers, and a Space's name is
// always written beside its colour.

export const HUE_COUNT = 8;

/** Shared by Spaces beyond the eighth: a neutral stone, never a repeated hue. */
export const STONE = 8;

const FAVOURITES = { personal: 0, engineering: 1 };

/**
 * Gives each Space a colour slot. Slots already in `saved` never change, so a Space added later
 * cannot repaint the ones people know.
 */
export function assignHues(spaces, saved = {}) {
  const slots = {};
  const taken = new Set();
  for (const space of spaces) {
    const slot = saved[space];
    if (Number.isInteger(slot) && slot >= 0 && slot < HUE_COUNT && !taken.has(slot)) {
      slots[space] = slot;
      taken.add(slot);
    }
  }
  for (const space of spaces) {
    const wish = FAVOURITES[space];
    if (space in slots || wish === undefined || taken.has(wish)) continue;
    slots[space] = wish;
    taken.add(wish);
  }
  const reserved = new Set(Object.values(FAVOURITES));
  const free = [...Array(HUE_COUNT).keys()].filter((slot) => !taken.has(slot));
  const order = [...free.filter((slot) => !reserved.has(slot)), ...free.filter((slot) => reserved.has(slot))];
  for (const space of spaces) {
    if (!(space in slots)) slots[space] = order.shift() ?? STONE;
  }
  return slots;
}

/** Splits `proj:atlas` into its quiet prefix and the part people read. */
export function spaceParts(space) {
  const cut = space.indexOf(':');
  return cut > 0 && cut < space.length - 1
    ? { prefix: space.slice(0, cut + 1), name: space.slice(cut + 1) }
    : { prefix: '', name: space };
}
