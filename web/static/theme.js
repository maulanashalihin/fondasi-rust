// Sync theme init: runs pre-paint (no defer) so the first paint already
// matches. Storage key wins; otherwise OS prefers-color-scheme.
// Plain file (copied, not bundled) so it stays tiny + synchronous.
// CSP-safe: external file, no inline script needed.
(function () {
  var key = "fondasi-theme";
  var mode = null;
  try {
    mode = localStorage.getItem(key);
  } catch (e) {}
  if (mode !== "dark" && mode !== "light") {
    mode = window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  if (mode === "dark") {
    document.documentElement.classList.add("dark");
  } else {
    document.documentElement.classList.remove("dark");
  }
  // Sidebar collapsed state (authed shell only): pre-paint like the theme so
  // a collapsed rail never flashes expanded. Toggled by app.js.
  try {
    if (localStorage.getItem("fondasi-sidebar") === "collapsed") {
      document.documentElement.classList.add("beui-sidebar-collapsed");
    }
  } catch (e) {}
  try {
    document.documentElement.style.colorScheme = mode;
  } catch (e) {}
  window.__fondasiTheme = {
    // toggle(x, y): optional click point for the circular View Transition
    // reveal (beUI theme-toggle behaviour). Falls back to an instant toggle
    // when VT is unsupported, the point is missing (keyboard), or the user
    // prefers reduced motion.
    toggle: function (x, y) {
      var dark = !document.documentElement.classList.contains("dark");
      function apply() {
        document.documentElement.classList.toggle("dark", dark);
        try {
          document.documentElement.style.colorScheme = dark ? "dark" : "light";
          localStorage.setItem(key, dark ? "dark" : "light");
        } catch (e) {}
      }
      var reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
      if (
        !reduce &&
        typeof x === "number" &&
        typeof y === "number" &&
        document.startViewTransition
      ) {
        // Exact end radius (farthest corner) so the circle lands exactly
        // on the viewport edges — no overshoot pop, and the browser
        // interpolates plain lengths instead of a max() expression.
        var dx = Math.max(x, window.innerWidth - x);
        var dy = Math.max(y, window.innerHeight - y);
        document.documentElement.style.setProperty("--beui-vt-x", x + "px");
        document.documentElement.style.setProperty("--beui-vt-y", y + "px");
        document.documentElement.style.setProperty(
          "--beui-vt-r",
          Math.hypot(dx, dy) + "px",
        );
        document.startViewTransition(apply);
      } else {
        apply();
      }
      return dark;
    },
  };
})();
