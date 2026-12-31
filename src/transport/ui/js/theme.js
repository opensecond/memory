// Runs before the first paint, so the page never flashes in the wrong colours.
(() => {
  const root = document.documentElement;
  const night = matchMedia('(prefers-color-scheme: dark)');
  let choice = null;
  try {
    choice = localStorage.getItem('osm.theme');
  } catch {
    // Without storage the page simply follows the system.
  }
  const apply = () => {
    const dark = choice ? choice === 'dark' : night.matches;
    root.dataset.theme = dark ? 'dark' : 'light';
    document.querySelector('meta[name="theme-color"]')?.setAttribute('content', dark ? '#121110' : '#fdfcf9');
    dispatchEvent(new CustomEvent('osm:theme'));
  };
  night.addEventListener('change', apply);
  window.osmTheme = {
    toggle() {
      const next = root.dataset.theme === 'dark' ? 'light' : 'dark';
      // Choosing what the system already shows means "follow the system" again.
      choice = (next === 'dark') === night.matches ? null : next;
      try {
        if (choice) localStorage.setItem('osm.theme', choice);
        else localStorage.removeItem('osm.theme');
      } catch {
        // The choice then lasts until the page closes.
      }
      apply();
    },
  };
  apply();
})();
