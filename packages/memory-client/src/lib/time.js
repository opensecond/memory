// Times the way people say them. All inputs are Unix seconds.

const DAY = 86400;
const format = (options) => new Intl.DateTimeFormat('en-GB', options);
const SHORT = format({ day: 'numeric', month: 'short' });
const SHORT_YEAR = format({ day: 'numeric', month: 'short', year: 'numeric' });
const LONG = format({ weekday: 'long', day: 'numeric', month: 'long' });
const LONG_YEAR = format({ day: 'numeric', month: 'long', year: 'numeric' });
const WEEKDAY = format({ weekday: 'long' });
const CLOCK = format({ hour: '2-digit', minute: '2-digit' });
const FULL = format({ day: 'numeric', month: 'short', year: 'numeric', hour: '2-digit', minute: '2-digit' });

const nowSecs = () => Date.now() / 1000;
const valid = (secs) => typeof secs === 'number' && Number.isFinite(secs);
const date = (secs) => new Date(secs * 1000);

/** Whole calendar days between two moments, in the reader's own time zone. */
function daysBetween(from, to) {
  const start = date(from);
  const end = date(to);
  start.setHours(0, 0, 0, 0);
  end.setHours(0, 0, 0, 0);
  return Math.round((end - start) / (DAY * 1000));
}

export function ago(secs, now = nowSecs()) {
  if (!valid(secs)) return '';
  const passed = Math.max(0, now - secs);
  const days = daysBetween(secs, now);
  if (passed < 50) return 'just now';
  if (passed < 3600) return `${Math.max(1, Math.round(passed / 60))} min ago`;
  if (days === 0) return `${Math.round(passed / 3600)} h ago`;
  if (days === 1) return 'yesterday';
  if (days < 7) return WEEKDAY.format(date(secs));
  return shortDate(secs, now);
}

export function shortDate(secs, now = nowSecs()) {
  if (!valid(secs)) return '';
  const sameYear = date(secs).getFullYear() === date(now).getFullYear();
  return (sameYear ? SHORT : SHORT_YEAR).format(date(secs));
}

export function dayHeading(secs, now = nowSecs()) {
  if (!valid(secs)) return '';
  const days = daysBetween(secs, now);
  if (days === 0) return 'Today';
  if (days === 1) return 'Yesterday';
  const sameYear = date(secs).getFullYear() === date(now).getFullYear();
  return (sameYear ? LONG : LONG_YEAR).format(date(secs));
}

/** For how much longer something lasts, as the end of a sentence. */
export function lasts(until, now = nowSecs()) {
  if (!valid(until)) return '';
  const days = daysBetween(now, until);
  if (days <= 0) return 'until later today';
  if (days === 1) return 'until tomorrow';
  if (days < 14) return `for ${days} more days`;
  return `until about ${days < 300 ? SHORT.format(date(until)) : shortDate(until, now)}`;
}

export const clock = (secs) => (valid(secs) ? CLOCK.format(date(secs)) : '');
export const fullDate = (secs) => (valid(secs) ? FULL.format(date(secs)) : '');

export function greeting(at = new Date()) {
  const hour = at.getHours();
  if (hour >= 5 && hour < 12) return 'Good morning';
  if (hour >= 12 && hour < 18) return 'Good afternoon';
  return 'Good evening';
}
