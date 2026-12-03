// Sync theme init: runs pre-paint (no defer) so the first paint already
// matches. Storage key wins; otherwise OS prefers-color-scheme.
// Plain file (committed, not bundled) so it stays tiny + synchronous.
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
  try {
    document.documentElement.style.colorScheme = mode;
  } catch (e) {}
  window.__fondasiTheme = {
    toggle: function () {
      var dark = !document.documentElement.classList.contains("dark");
      document.documentElement.classList.toggle("dark", dark);
      try {
        document.documentElement.style.colorScheme = dark ? "dark" : "light";
        localStorage.setItem(key, dark ? "dark" : "light");
      } catch (e) {}
      return dark;
    },
  };
})();
