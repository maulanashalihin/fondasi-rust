---
name: beui-fondasi-rust
description: Build or edit any UI in this fondasi-rust (Rust + Axum + Askama + HTMX + Alpine + Tailwind v4) starter with its beUI design system (token layer in web/assets/input.css, shell fragments in web/templates/_*.html, page bodies rendered via templates::s + page()). Use for pages, auth forms, layouts, cards, tables, menus, badges, toasts, theme toggle, profile, and porting new be-ui (beui.dev) components to server-rendered HTML, so generated apps keep one consistent beUI visual language instead of inventing a parallel style. This template stays HTML — never introduce React/Vue/Svelte or a client component runtime.
---

# beUI for fondasi-rust (Askama)

This starter renders server-side HTML (Axum + Askama templates + HTMX
partials + Alpine sprinkles + Tailwind v4). beUI is adopted as a **token
layer + class maps**, not as components: no React, no `motion/react`, no
client build beyond the existing esbuild asset bundle. Every UI must look
right as plain server-rendered HTML with JS disabled; Alpine/HTMX are
progressive enhancement only (see AGENTS.md "HTMX vs Alpine" and "UI
definition of done" — those rules win over anything here).

Rendering model: page bodies are Askama templates rendered to `String`
via `templates::s(...)` in handlers, then wrapped by `templates::page(ctx,
body)` (`src/templates.rs`). Shared chrome lives in fragments included from
`layout.html`: `_brand.html` / `_brand_mark.html`, `_theme_toggle.html`,
`_sidebar_nav.html`, `_sidebar.html`, `_drawer.html`, `_authed_header.html`,
`_toast_stack.html`. Fragments inherit the Layout context (`title`, `user`,
`csrf`, `flash`, `toast_init`, `body`); nav fragments also read the matched
`u` from `{% match user %}`. There are no templ-style components — page-level
patterns (PageHeader, QuickCard) are repeated inline markup: copy them from
the pages noted in §2, don't invent new variants.

## 1. Token layer — the only palette

Source of truth: `web/assets/input.css` (adapted verbatim-value copy of
be-ui's `lib/theme-css.ts` `THEME_CSS` consumer subset). Semantic tokens
switch under `.dark` on `<html>` (set sync pre-paint by `web/assets/theme.js`):

`--background`, `--foreground`, `--card`, `--card-foreground`, `--popover`,
`--primary`, `--primary-foreground`, `--secondary`, `--muted`,
`--muted-foreground`, `--accent`, `--destructive` (= `--danger`), `--success`,
`--warning`, `--border`, `--border-strong`, `--input`, `--ring`, plus ease
tokens `--ease-out`, `--ease-in-out`, `--ease-drawer` (Tailwind `ease-out`
etc. utilities).

Rules:

- Use semantic utilities only: `bg-background`, `bg-card`, `bg-popover`,
  `bg-primary`, `bg-muted`, `text-foreground`, `text-muted-foreground`,
  `text-primary-foreground`, `text-destructive`, `text-success`,
  `border-border`, `border-input`, `ring-ring`, `outline-foreground`.
- **Never** `gray-*`/`red-*`/`green-*` palette classes for themed surfaces,
  and **never** `dark:` variants for them — tokens already flip under
  `.dark`. Sole exception: `dark:hidden`/`dark:block` on the theme-toggle
  sun/moon icons in `_theme_toggle.html`.
- Hardcoded hex is banned in templates (Google-button brand SVG fills and
  the logo tile `#171717`/`#FAFAFA` are the exceptions — fixed brand marks).
- Overlays that must stay dark in both modes (modal/drawer backdrop) use
  `bg-black/50`, directly, both modes.

## 2. Primitive & pattern inventory (reuse before inventing)

Class maps live inline in the templates (Askama has no component
registry); these are the patterns to copy:

- **Pill inputs** — single-line: `min-h-[44px] w-full rounded-full
  border border-border bg-background px-4 text-base text-foreground`
  (focus `border-foreground/40 ring-2 ring-ring/40`); error variant
  `border-destructive` + `ring-destructive/25` + icon message (`role="alert"`,
  `aria-invalid`, `aria-describedby`). Textareas: `rounded-2xl ... px-4 py-3`.
  Auth forms in `login.html`/`register.html` show the exact error pattern.
  Inputs stay `text-base` (16px) so iOS Safari doesn't zoom.
- **Buttons** — primary pill (`rounded-full bg-primary
  text-primary-foreground`, hover `bg-primary/90`, press
  `active:scale-[0.97]` with `transition duration-150 ease-out` — the CSS
  scale stands in for beUI's spring press); secondary pill (`border-border
  bg-background hover:bg-muted`). All interactive rows/buttons are
  `min-h-[44px]` (fondasi touch standard; beUI `md` is `h-10` — 44px wins,
  except menu rows which follow beUI metrics, see ToastStack/menus below).
- **Cards** — `rounded-2xl border border-border bg-card text-card-foreground`
  (auth panels, list rows, stat cards). Popovers/menus/dialogs use
  `bg-popover`/`bg-background` + soft shadow
  `shadow-[0_8px_24px_-8px_rgb(0_0_0/0.16)]`; plain cards get **no** shadow.
- **PageHeader pattern** — title block left (`text-2xl sm:text-3xl font-bold
  tracking-tight` + `mt-1 text-sm text-muted-foreground` description), primary
  action right. Copy from `todos.html` / `notes.html` / `profile.html`.
- **QuickCard pattern** — whole-card `<a>` link: icon chip
  (`h-9 w-9 rounded-xl bg-foreground/[0.06]`) via inline svg, title row with
  sliding arrow (`group-hover:translate-x-0.5`), muted description,
  `hover:border-strong`. Copy from `home.html`.
- **Brand / BrandMark** (`_brand.html`, `_brand_mark.html`) — the app logo
  lockup, following Dulak's `Brand` proportions (28px mark, `gap-2`, 15px
  bold wordmark): a stroke-drawn F-on-a-slab glyph on a rounded tile. The
  tile stays fixed dark (#171717) with a light glyph in BOTH modes (never
  invert to a white tile in dark mode — it reads flat), edged by a hairline
  `border-strong` ring; the slab is fixed Rust orange `#F46623` (not the
  cyan `--accent` the Go edition uses — this edition's mark is orange).
  `web/assets/favicon.svg`
  is the same geometry at 64px — keep the two in sync. Never set the
  wordmark alone without the mark.
- **ThemeToggleButton** (`_theme_toggle.html`) — circle toggle; behaviour in
  `theme.js`/`app.js` (circular View Transition reveal from the click point,
  `startViewTransition` + `--beui-vt-x/y/r` + `beui-theme-reveal` in
  `input.css`, 700ms easeOutQuint; sun/moon icons crossfade + rotate via
  pure CSS stacking, no template change); instant fallback for reduced
  motion / no VT / keyboard.
  It carries **no** `ml-auto` — alignment comes from its container (guest
  bare row `justify-between`; authed header puts `ml-auto` on the bell).
- **ToastStack** (`_toast_stack.html`, state in `web/assets/app.js`
  `Alpine.data("fondasiShell")`) — server flash seeds a toast via the
  `x-init="{{ toast_init }}"` span (`flash_toast_call` in `templates.rs`:
  success → "Done", error → "Something went wrong", info → message as
  title), and the header bell pushes the demo info toast ("No new
  notifications" — same as dulak-beui; there is no notifications backend).
  Behaviour mirrors be-ui's `useAnimatedToastStack`: 4200ms default,
  limit 5, pause-on-hover/focus holds the countdown, `.beui-toast-in`
  entrance. Rows: `bg-card` + ring, status chip `bg-foreground/[0.06]` with
  success/destructive/primary SVG icon, title+description, 44px dismiss.
  Deviations: independent stacked cards (no morphing island pill/swipe),
  instant unmount, flash is one seed toast per page load.
- **Shell** (`_sidebar.html`, `_drawer.html`, `_authed_header.html`,
  `_sidebar_nav.html`) — Dulak-style shell for logged-in pages. Guests get
  the marketing header on home/errors (transparent, wide container) and a
  **separate auth shell** on auth pages (no header at all — centered card,
  corner theme toggle only). Never share one shell across guest and auth.
  Desktop: fixed sidebar expanded 264px / rail 76px (`.beui-sidebar-*` CSS
  in `input.css` keyed off `html.beui-sidebar-collapsed`, set pre-paint by
  `theme.js` from `localStorage fondasi-sidebar`, toggled by `app.js`
  `#sidebar-collapse-toggle`), labels hide + icons center when collapsed
  (`aria-label`/`title` keep the name). Header: collapse toggle + active
  section label + notifications bell (**right**, beside the theme toggle)
  + theme toggle. Footer: user dropdown opening upward (name/email header,
  profile/admin rows, destructive log out — rows follow beUI
  `MENU_ITEM_CLASS` metrics verbatim: `px-3 py-1.5` rows, `size-4`
  stroke-2 icons, `p-2` panel, `-mx-2 my-1` separators; don't improvise
  menu padding/heights). Mobile: drawer sheet (264px, `ease-drawer` slide,
  backdrop, Esc/backdrop close, body scroll-lock, focus moves to the close
  button) — never the rail. Content stays `max-w-3xl` centered in the
  remaining column. Deviations from Dulak by decision: no ⌘K command
  palette (three destinations — a palette here is demo chrome), active pill
  is a static tint (no shared-layout glide). The bell is a demo toast
  trigger (no notifications backend), same as dulak-beui — don't present
  it as real. Server-rendered expanded by default, so no-JS still navigates.
- **Profile page** (`profile.html`, handlers `src/handler/profile.rs`):
  account summary card (initials avatar, verified + role badges), display-name
  form (blank falls back to email), password form (current-password verified,
  skipped for Google-only accounts; other sessions revoked via
  `db::sessions::delete_other`, current stays). Email is read-only
  (changing it needs a re-verification flow). Avatar is the initials chip —
  no uploads (fondasi-rust has no upload storage; separate design decision).
- **Dashboard stats** — compact cards: value `text-xl font-bold tabular-nums`
  first, label `mt-0.5 text-sm text-muted-foreground` below (home overview,
  admin counters use the label-first admin variant — copy the nearest page).
- **Empty states** — dashed `border-border bg-card/60` card with centered
  icon chip + title + muted description (see `todos.html`/`notes_list.html`).

## 3. The vibe (non-negotiable) — copy patterns, never improvise

Fondasi beUI = quiet, hairline, pill-shaped, token-colored, lowercase copy.
Every page must look like it belongs to the same family as home/todos/
notes/profile today — light airy surfaces, subtle borders, one primary
action per block, generous but systematic spacing.

DO:

- Semantic tokens only (§1); hairline `border-border` surfaces;
  shadows **only** on menus, toasts, and dialogs — plain cards stay flat.
- Pill buttons/inputs, `rounded-2xl` cards, `rounded-xl`/full icon chips
  (`bg-foreground/[0.06]`), stroke icons (size-4 in menus, size-5 in nav,
  stroke 1.5–2, round caps).
- PageHeader + composer/search card + card rows for list pages; stat row +
  QuickCards for dashboards; centered hero only for the guest landing.
- Fondasi copy voice: lowercase titles/labels, sentence-case descriptions,
  no emojis (SVG icons only; geometric glyphs like × ✓ → may function as icons).
- `min-h-[44px]` on primary actions/nav rows; 16px (`text-base`) inputs.

DON'T (each of these has shipped as a bug before):

- Invent menu/item metrics, paddings, radii, or shadows. If Dulak or be-ui
  has the equivalent (menu rows, toast rows, dialog, dashboard stat),
  copy its class map verbatim and note any deviation in a comment.
- New palettes, hex colors, or gradients at all (the guest hero is a plain
  background — no glow/wash effects). No `gray-*`/`dark:` shortcuts.
- Centered text on content pages (hero and auth cards only), hover-only
  affordances, placeholder-only labels, fake data (counts must come from
  real queries), demo chrome presented as real (palette, fake notifications).
- One-off component copies when a pattern in §2 exists — extend the pattern.

Before writing UI: find the Dulak/be-ui equivalent (Dulak page/component
path or be-ui `components/motion/<slug>`), copy its metrics, then
screenshot-compare against the nearest existing fondasi-rust page of the
same family (list/auth/dashboard) at desktop + 390px in light and dark.

## 4. Page patterns (recipes — copy these structures)

- **List page** (todos/notes): PageHeader (+primary action right) →
  composer/search card (borderless input inside `bg-card` shell,
  `focus-within:border-foreground/40 ring-ring/40`) → `mt-3` list region
  (`#list`, HTMX swaps only this) of card rows → pill pagination.
  Rows: icon chip or round toggle, title (link for notes), destructive
  hover icon button; `hover:border-strong` on the row card.
- **Dashboard/home authed**: PageHeader greeting ("welcome back" +
  signed-in email) → stat row (real counts) → QuickCard grid. Guest home:
  wide container (`max-w-6xl`) + marketing header; centered hero
  (announcement pill, 7xl headline with inline brand mark, subcopy, big
  pill CTAs, plain background — no glow) + app mock window + QuickCard
  feature grid. See `home.html`.
- **Auth** (login/register/forgot/reset/verify): OWN shell, never the guest
  marketing header — Layout renders no header (theme toggle in the top-right
  corner only), `<main>` is `flex min-h-screen items-center justify-center
  p-6`, card is `w-full max-w-[420px] rounded-3xl shadow-xl` with the brand
  centered in its header, `text-2xl` semibold title + muted description,
  pill fields with per-field errors, full-width primary pill submit;
  below-card switch link. Copy `login.html`/`register.html` exact structure.
- **Detail/edit form** (note edit/new): `max-w-xl` column, PageHeader-like
  title block, card containing the form, primary+secondary pill actions row.
- **Settings/profile**: PageHeader → summary card (avatar, badges) → one
  card per form section (h2 + muted hint + fields + full-width submit).
  See `profile.html`.
- **Admin/data**: PageHeader → stat cards → one `bg-card` table/list card
  with `divide-border` rows, pill role badges, success-dot verified state.
  Wide tables wrap in `overflow-x-auto` inside their card.
- **Error**: centered stack (big `text-4xl` number, muted description,
  primary pill action, `max-w-sm` column). See `error.html`.

## 5. Porting a new be-ui component here

1. Read the upstream source in the be-ui repo (`components/motion/<slug>.tsx`
   — class maps in `button.ts`/`card.ts`-style siblings). Copy the class
   maps verbatim; swap any hardcoded palette (emerald/amber/hex) for the
   §1 tokens.
2. Decide the interaction owner by the AGENTS rule: **server data → HTMX
   partial** (keep `method`+`action` no-JS fallback), **local state →
   Alpine** (`x-data`, `x-show`, `x-cloak` on gated markup, `aria-expanded`
   kept in sync), **pure looks → CSS**.
3. Rust/Askama shape: pure-looks pieces become fragments in
   `web/templates/_<name>.html` included from `layout.html` (shell pieces)
   or inline markup in the page template (page pieces). New page = struct
   in `src/templates.rs` (frag! macro or explicit derive) + handler in
   `src/handler/<domain>.rs` with `routes()` merged in `handler.rs::router`
   behind `require_auth`. DB work = one typed fn in `src/db/<domain>.rs`
   (+ test in same file); reads via `db::blocking`, writes via `db::write`.
4. Translate motion: beUI springs/shared-layout → CSS transitions/keyframes
   with the token eases (`duration-150 ease-out`, `.beui-*` plain-CSS
   animations in `input.css` when state is JS-driven); `useReducedMotion`
   → `prefers-reduced-motion` media query. Document every deviation in a
   comment (template/HTML comment or handler doc comment) — what upstream
   does, what replaces it.
5. Keep fondasi-rust invariants that differ from upstream: touch targets
   `min-h-[44px]` (beUI `md` is `h-10` — 44px wins for buttons/nav rows;
   menu rows are the documented exception, they follow upstream metrics),
   pill inputs stay `text-base`, no emojis, CSRF hidden field on every
   POST form, lowercase copy.

Known non-portable upstream behaviours (simplify, don't fake): spring
physics/velocity, shared-layout pill glides and morphing trigger→panel
(use static active state / scale+fade enter), morphing toast island
(stacked cards, see ToastStack), swipe/drag gestures, exit animations for
HTMX-swapped-out content (new content animates *in* via CSS; old content
is replaced instantly).

## 6. Build constraints (Askama-specific, learned the hard way)

- Templates are compiled by Askama derive — no generation step, but
  `build.rs` must keep `cargo:rerun-if-changed=web/templates` or the
  binary goes stale. After template/CSS/JS edits: `just css` (rebuilds
  committed `web/static/app.css`; fingerprint covers `input.css` +
  all `web/templates/**/*.html`) and `just js` (bundles `app.js` always,
  each `*.ts`/`*.tsx` entry to `web/static/<stem>.js`, copies `theme.js`).
  `web/static/*` outputs are committed — rebuild and commit them too.
- Tailwind scans **only** `web/templates/**/*.html` (the `@source` list in
  `input.css`, with `@source not` exclusions for everything else). Classes
  that exist only in Rust strings will not be generated — put JS-state
  styles in plain CSS classes in `input.css` (`.beui-toast-in`,
  `.beui-sidebar-*` are the patterns). Rust code must pass only semantic
  state (booleans like `is_auth`/`is_guest_home` in `templates.rs`); the
  classes themselves belong in the templates — if a spacing/size class
  exists only in a Rust string it silently fails to generate (shipped
  once as a footer flush against the cards). Put such classes in scanned
  markup (e.g. `mb-16` on the section) or plain
  CSS, then grep the built `web/static/app.css` for the utility before
  trusting it. If you add a new text extension
  Tailwind can read, add its `@source not` glob too.
- **Never regex-strip `dark:` across Askama templates.** Conditional
  classes live inside tag attributes (`class="... {% if x %}dark:a{% else %}b{% endif %}"`,
  where a dark token may sit directly against `{%`), and a greedy
  `dark:[^\s"]+` match eats the following `{%`, corrupting the template.
  Stop token matches at `{`/`%`/`"` or edit class-by-class.
  Askama `{% match %}` on `Option` needs `{% when Some with (u) %}` —
  a bare `{% when Some %}` inside a tag fails to compile.
- CSP: no `onclick="..."` attributes and no inline `<script>` blocks
  (both blocked). Behaviour JS goes in `web/assets/app.js` (bundled);
  `theme.js` stays a plain copied sync pre-paint file, never bundled.
- Alpine timing: `layout.html` loads `app.js` **sync, before** the Alpine
  CDN script, and `app.js` registers `Alpine.data("fondasiShell")` on
  `alpine:init`. Deferred scripts run after Alpine has already started
  (registering `Alpine.data` there silently fails — components undefined
  in console). Don't reorder the head scripts or re-add `defer` to app.js.
  SRI integrity hashes for the CDN scripts must match byte-for-byte
  (one wrong character blocks the whole script silently behind CSP console
  errors — copy from the working Go fondasi layout, don't retype).
- `templates.rs` unit tests assert rendered shell substrings (user/flash/
  theme toggle). When you change shell markup, update those assertions in
  the same change instead of deleting them.
- This skill ships through the scaffolder (`tools/new` mirrors the layout;
  new gitignored dirs go in its strip list, new build-relevant renames in
  its `rename_crate`) — keep it accurate.

## 7. Responsive / mobile UX (mandatory, not polish)

Most traffic is mobile. Verify at 360–390px in the browser before desktop
is considered (AGENTS "UI definition of done" already requires this):

- Touch targets ≥44px (`min-h-[44px]` on every button/link/row), ≥8px gaps.
  Sole exception: menu rows inside panels follow upstream `py-1.5` metrics
  (they're compact by design everywhere, incl. Dulak mobile).
- No hover-only functionality: dropdowns/modals open via tap/click and
  keyboard (Esc), focus-visible styles everywhere.
- Text inputs `text-base` (16px) on touch — no iOS focus zoom. Dialogs
  inset from viewport edges (`p-4`) and fit 360px wide; bottom sheets
  start anchored to the bottom edge.
- Tables/lists never squeeze: wrap wide content in `overflow-x-auto`.
- Authed pages get the drawer sheet on mobile (never the rail); guest
  marketing header hides its center links on mobile, auth pages keep only
  the corner theme toggle. Keep primary actions reachable
  — never the sole path to a feature tucked behind a hover or a tap target
  under 44px.

## 8. Verify before calling UI work done

```bash
just css && just js && cargo test --workspace && cargo clippy --workspace --all-targets --tests -- -D warnings
```

Then via the dev lifecycle manager (`just dev-bg` / `dev-status` /
`dev-stop` — never raw `cargo run`/`cargo watch`): console zero errors,
screenshot every touched page in light **and** dark (theme toggle) and at
360–390px, click/toggle every control (default/hover/focus/active/disabled/
empty states), compare against the Dulak/be-ui equivalent you copied from,
and run the core flows JS-disabled (register → verify → login →
todos/notes/profile → logout). A 200 error-fragment on failed HTMX
validation is expected, not an error. After any CSS/template change:
grep the BUILT `web/static/app.css` for every new utility class and
measure the affected computed spacing/size in the browser — a class
written in source is not proof it generated. The same goes for sources:
no `class="` or utility strings anywhere in `src/**/*.rs` (enforced by
`templates::tests::no_tailwind_classes_in_rust_sources`). Audit before finishing: no
`gray-`/`red-`/`green-` classes and no `dark:` variants in
`web/templates/*.html` except the theme-icon `dark:hidden`/`dark:block`
split (Google SVG fills and the logo tile hex are the only exceptions,
both in SVG fill attributes, not classes).
