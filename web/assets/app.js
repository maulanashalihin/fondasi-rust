// App shell state (Alpine.data): mobile drawer + toast stack. Registered
// on alpine:init (app.js loads sync BEFORE the Alpine CDN script — see
// layout.templ head — because deferred scripts run after Alpine has
// already started). Toast behaviour mirrors be-ui's
// useAnimatedToastStack surface (4200ms default, limit 5,
// pause-on-hover/focus holds the countdown) without the morphing island
// pill/swipe. If the Alpine CDN fails, nav still renders server-side.
document.addEventListener("alpine:init", function () {
  window.Alpine.data("fondasiShell", function () {
    var defaultDuration = 4200;
    var limit = 5;
    function clearTimer(t) {
      if (t.timer) clearTimeout(t.timer);
      t.timer = null;
    }
    function schedule(self, toast) {
      clearTimer(toast);
      var duration = toast.duration || defaultDuration;
      if (!duration) return;
      toast.startedAt = Date.now();
      toast.remaining = duration;
      toast.paused = false;
      toast.timer = setTimeout(function () {
        self.dismissToast(toast.id);
      }, duration);
    }
    return {
      drawer: false,
      toasts: [],
      toastSeq: 0,
      pushToast: function (input) {
        var id = input.id || "toast-" + ++this.toastSeq;
        var existing = null;
        for (var i = 0; i < this.toasts.length; i++) {
          if (this.toasts[i].id === id) existing = this.toasts[i];
        }
        var toast = existing || Object.assign({}, input, {
          id: id,
          remaining: 0,
          startedAt: 0,
          paused: false,
          timer: null,
        });
        if (existing) {
          Object.assign(existing, input, { id: id });
        } else {
          this.toasts.push(toast);
          while (this.toasts.length > limit) {
            this.dismissToast(this.toasts[0].id);
          }
        }
        schedule(this, toast);
        return id;
      },
      dismissToast: function (id) {
        for (var i = 0; i < this.toasts.length; i++) {
          if (this.toasts[i].id === id) {
            clearTimer(this.toasts[i]);
            this.toasts.splice(i, 1);
            return;
          }
        }
      },
      pauseToast: function (id) {
        for (var i = 0; i < this.toasts.length; i++) {
          var t = this.toasts[i];
          if (t.id === id && !t.paused && t.timer) {
            t.remaining = Math.max(0, t.remaining - (Date.now() - t.startedAt));
            clearTimer(t);
            t.paused = true;
            return;
          }
        }
      },
      resumeToast: function (id) {
        for (var i = 0; i < this.toasts.length; i++) {
          var t = this.toasts[i];
          if (t.id === id && t.paused) {
            t.paused = false;
            var duration = t.duration || defaultDuration;
            if (!duration) return;
            var self = this;
            t.startedAt = Date.now();
            t.timer = setTimeout(function () {
              self.dismissToast(id);
            }, t.remaining);
            return;
          }
        }
      },
    };
  });
});

// HTMX without a <form> (delete button) still sends the CSRF token via header.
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
    b.addEventListener("click", function (e) {
      if (!window.__fondasiTheme) return;
      // Mouse/touch clicks carry client coords; keyboard activation reports
      // (0, 0) — reveal from the button centre instead.
      var r = b.getBoundingClientRect();
      var x = e.clientX || r.left + r.width / 2;
      var y = e.clientY || r.top + r.height / 2;
      window.__fondasiTheme.toggle(x, y);
    });
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", bind);
  } else {
    bind();
  }
})();

// Desktop sidebar collapse (authed shell): toggles the pre-paint class
// theme.js applies from localStorage (fondasi-sidebar). Mobile uses the
// Alpine drawer instead; this button is hidden below lg.
(function () {
  function bind() {
    var b = document.getElementById("sidebar-collapse-toggle");
    if (!b || b.dataset.bound) return;
    b.dataset.bound = "1";
    b.addEventListener("click", function () {
      var collapsed = document.documentElement.classList.toggle(
        "beui-sidebar-collapsed",
      );
      try {
        localStorage.setItem(
          "fondasi-sidebar",
          collapsed ? "collapsed" : "expanded",
        );
      } catch (e) {}
    });
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", bind);
  } else {
    bind();
  }
})();
