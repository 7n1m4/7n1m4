# Rune UI reference: upstream AIRI Vue interface → `apps/anima`

Historical design comparison for the Rust/Rune rewrite. These layout proposals are not a product contract or a record of current feature coverage. Use the [pinned upstream comparison and migration contract](../ARCHITECTURE.md) for design decisions and the [native behavior checklist](feature-parity-checklist.md) for status. A live deployment may differ from the pinned source.

## 1. Navigation model and screen map

Upstream is route-driven (Nuxt file-based routing under `packages/stage-pages/src/pages/...`) with a single shared `Header` (`packages/stage-layouts/src/components/Layouts/Header.vue`) on every page: AIRI logo link (`HeaderLink.vue`) on the left, flux indicator + account avatar on the right. Settings pages use a `settings` layout with a `PageHeader` (title/subtitle) plus a scroll container (`settings.vue`).

Current Rune: `Screen` enum in `apps/anima/src/shell.rs`:

`Stage, Chat, Settings, Onboarding, Providers, Cards, Sessions, Appearance, About, Memory, Data, Voice, Story, Integrations`

Upstream collapses most of these into settings sub-routes (see §5). Rune splits them into top-level screens. Mapping:

| Rune `Screen` | Upstream equivalent | Notes |
|---|---|---|
| Stage | `pages/index.vue` (stage layout) | Character stage + chat rail |
| Chat | stage interactive area / detached chat | See §3 |
| Settings | `pages/settings/index.vue` | Hub of `settingsEntry` routes |
| Onboarding | (none in stage-web; handled by stage-ui stores) | Keep Rune's first-run |
| Providers | `pages/settings/providers/index.vue` + `[providerId].vue` | |
| Cards | `pages/settings/airi-card/index.vue` + `[cardId]/edit.vue` | |
| Sessions | chat session store | |
| Appearance | `pages/settings/system/color-scheme.vue` | |
| About | `pages/settings/...` (account) | |
| Memory | `pages/settings/memory/index.vue` + modules/memory-* | |
| Data | `pages/settings/data/index.vue` | |
| Voice | `pages/settings/modules/hearing/*`, speech | |
| Story | (devtools) | |
| Integrations | `pages/settings/modules/mcp.vue`, messaging-* | |

## 2. Stage / character page

Upstream `pages/index.vue`: full-viewport `BackgroundProvider` with sampled color; top header row (`px-0 py-1 md:px-3 md:py-3`); a flex row: model viewport (left, `ViewControlSlider` vertical slider pinned left `px-3`), then on desktop a right column with `CharacterRail` (variant `island`, tooltip-side left, editable) + `InteractiveArea` (resizable). Mobile uses `MobileInteractiveArea` teleported to body.

Current Rune `stage::view` (`apps/anima/src/stage/mod.rs`): full-viewport backdrop, floating 48px circular control dock bottom-left, "more" menu. No top header, no character rail on desktop, no view-control slider.

Keep: backdrop, character, floating controls, panel for backgrounds.
Change:
- Add a thin top bar with AIRI logo (left) + account/avatar (right) mirroring `Header.vue` (`mb-1 w-full flex items-center justify-between gap-2`, logo `h-8 w-8`, title `text-2xl` Nunito).
- Add right-side `CharacterRail` (56px wide, avatar circles 48px radius 24) + resizable chat `InteractiveArea` instead of detached window on desktop when width ≥ 840 (already `side` case in shell.rs but only 520px chat column). Widen to ~420–520 and make rail explicit.
- Add vertical `ViewControlSlider` on left for orbit/zoom.
- Mobile: use bottom drawer (`MobileInteractiveArea`) pattern, not full-screen adaptive only.
Why: upstream keeps the character visually centered with chat beside it; Rune's detached window breaks continuity.

## 3. Chat / composer

Upstream `ChatContainer.vue`: `rounded-xl`, `bg-primary-50/50 dark:bg-primary-950/70 backdrop-blur-md`. Header 44px: back button 32px rounded-lg, truncated title `text-sm font-medium`, mute button 32px. Composer (`ChatArea.vue`): panel with `rounded` border `border-t-2 border-primary-200/20 bg-primary-100/50 backdrop-blur-md`; textarea `min-h-[82px] max-h-[300px] px-3 pb-12 pt-2.5 font-medium`; toolbar absolutely positioned bottom `inset-x-1.5 bottom-1.5` with 36px circular buttons, send button primary-500. Voice presence pill above composer.

Current Rune `chat::view`: header `min_h(44)`, rail 56px, session column 240px, composer radius 20, editor min_h 48. Empty state "A little space to talk".

Keep: session column, rail, empty state copy.
Change:
- Composer: taller min height (82), translucent primary-tinted panel with top border, absolute toolbar bottom, circular 36px action buttons, primary send.
- Header buttons 32px rounded-lg, title text-sm font-medium.
- Add `ChatReplyPreview`, archived/provider callouts above composer.
- Add voice presence pill.
Why: upstream composer is the "human" focal point; Rune's compact 48px editor feels machine-like.

## 4. Settings organization

Upstream `pages/settings/index.vue`: sticky search field at top; `RippleGrid` of `IconItem` cards (order by `meta.order`): card (1), modules (2), scene (3), model library (4), memory (5), providers (6), data (7), connection (8), system (9). Each card: rounded-lg, p-5, title text-lg, description text-sm, dotted background, hover gradient sweep 400ms, icon 24px bottom-right. `SettingsNeedsAttention` above list.

Rune already provides a searchable Settings hub with separate destinations. Preserve search, Back and focus restoration when comparing layouts; see `apps/anima/tests/settings.rs`. The upstream grid and needs-attention strip are design options, not missing search functionality.

## 5. Cards / library

Upstream `pages/settings/airi-card/index.vue` + `components/card-list-item.vue`, `card-detail.vue`, `CharacterCreate.vue`, `CharacterDialog.vue`, `DeleteCardDialog.vue`. Uses `card-wall` layout.

Current Rune `library.rs` refreshes list. Need inspect but keep.

Change: card wall grid (`card-wall`), item with avatar + name + manage/edit; create dialog; delete confirm. Keep Rune's outfit/model flows.

## 6. Onboarding

Upstream: handled by stage-ui stores; no dedicated page in stage-web (first-run via settings). Rune has `onboarding.rs` first-run. Keep Rune's, but style with same tokens (rounded 24, generous padding 24, title Nunito 20/600).

## 7. Memory

Upstream `pages/settings/memory/index.vue` + `modules/memory-long-term-memories.vue`, `memory-long-term-recipes`. Current Rune `memory.rs`. Keep data model; align layout to settings page (PageHeader, scroll container, section cards).

## 8. Visual language

- Spacing: page padding `px-3 py-0` (mobile) / `xl:px-4`; content `px-3 xl:px-4`; gaps 4/8/12/16; composer inset 0.5rem.
- Radii: buttons 8, fields 8, cards 8 (rounded-lg), panels 12–20 (rounded-xl/2xl), stage controls 24–28, avatars 24 (full circle).
- Typography: UI 14/400 lh20 (DM Sans); titles 20/600 lh28 (Nunito); small 12/400 lh18; composer font-medium; menu item title text-lg.
- Color: light bg `#fafbfe`, surface `#ffffff`, subtle `#f0f3f9`, text `#1b2330`, muted `#566171`, border `#e5e9f0`; dark bg `#0e1117`, surface `#171b24`, subtle `#202631`, text `#edf1f7`, muted `#aeb7c5`. Accent hue-dependent OKLCH chroma ~0.18+cos*0.04. Rune theme.rs already implements this palette — keep.
- Motion: hover/press tween 0.2s ease-in-out; ripple grid enter 250ms delay 80ms per unit; icon item hover 400ms; v-motion enter 500ms (scale 0.9→1, rotate 180→0). Reduced motion disables springs.
- Density: generous padding (p-5 cards, p-4 panels), 48px touch targets, rounded-full 36px icon buttons. "Human-oriented": warm translucent panels (primary tinted, backdrop-blur), dotted textures, animated gradient hover, character-centric stage, chat beside character, large composer.

## 9. Per-screen keep/change/why

See tables above. Bottom line: keep Rune's state/data model and theme tokens; change layout to upstream's character-centric stage + side chat + settings hub + translucent primary-tinted panels; remove detached-window-first chat on desktop in favor of side panel.
