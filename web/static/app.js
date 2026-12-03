// Bare hx-post buttons (no enclosing form) still need the CSRF token in
// prod. Double-submit-cookie value comes from the meta tag in layout.
document.addEventListener("htmx:configRequest", function (e) {
  var t = document.querySelector('meta[name="csrf-token"]');
  if (t && t.content) e.detail.headers["X-CSRF-Token"] = t.content;
});
