// Bare hx-post buttons (no enclosing form) still need the CSRF token in
// prod. Double-submit-cookie value comes from the meta tag in layout.
document.addEventListener("htmx:configRequest", function (e) {
  var t = document.querySelector('meta[name="csrf-token"]');
  if (t && t.content) e.detail.headers["X-CSRF-Token"] = t.content;
});

// Theme toggle (progressive enhancement: initial theme already set sync by
// theme.js, so a missing/deferred app.js never breaks first paint).
// Modal focus trap: keep Tab cycling inside the given container.
// Wired via `@keydown.tab.prevent="__fondasiTrap($el, $event)"` so no
// inline script is needed (CSP-safe).
window.__fondasiTrap = function (container, e) {
  var f = Array.prototype.slice
    .call(container.querySelectorAll("input:not([disabled]),textarea:not([disabled]),button:not([disabled])"))
    .filter(function (el) {
      return el.offsetParent !== null;
    });
  if (!f.length) return;
  var i = f.indexOf(document.activeElement);
  var n = e.shiftKey ? (i <= 0 ? f.length - 1 : i - 1) : i === -1 || i === f.length - 1 ? 0 : i + 1;
  f[n].focus();
};
(function () {
  function bind() {
    var b = document.getElementById("theme-toggle");
    if (!b || b.dataset.bound) return;
    b.dataset.bound = "1";
    b.addEventListener("click", function () {
      if (window.__fondasiTheme) window.__fondasiTheme.toggle();
    });
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", bind);
  } else {
    bind();
  }
})();
