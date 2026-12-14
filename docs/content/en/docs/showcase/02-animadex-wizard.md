# AnimaDex Guided Card Creator — RETIRED (wave58)

> **RETIRED (wave58, 2026-12-14):** the AnimaDex guided wizard UI lived in the deleted Vue/TS tree and no AnimaDex wizard surface exists in the live Flutter app (`apps/flutter/lib/features/` has no animadex feature) or the Rust daemon. Card creation today is the Flutter cards feature over daemon `cards.*` verbs. Body below retained as history only.

![AnimaDex Guided Card Creator](/showcase/hero-02-animadex-wizard.avif)

The **AnimaDex Wizard** is an AI-assisted character synthesis suite that guides creators from a blank slate to a fully embodied character in minutes. Leveraging indexed anime character datasets, WD14 visual auto-tagging, and LLM story generation, AnimaDex matches characters to avatars, voices, and bespoke narrative scenarios automatically.

---

## Intelligent Character Discovery & Search

![Search Autocomplete](/showcase/animadex-search-autocomplete.avif)

The AnimaDex catalog features instantaneous, indexed full-text search across thousands of established anime and game characters:
- **Instant Autocomplete**: Real-time typeahead matching series names, character aliases, archetypes, and visual traits.
- **Custom Character Drafting**: For original characters (OCs), the Custom Character Modal provides structured forms to define visual descriptions, tropes, and behavioral quirks.

![Custom Character Creation Modal](/showcase/animadex-custom-character-modal.avif)

---

## Automated Embodiment & Alignment

### Visual Model Matching & WD14 Auto-Tagging

![Cast Gallery & Model Matching](/showcase/animadex-cast-gallery.avif)

AnimaDex connects character metadata directly to your 3D and 2D avatar collection:
- **WD14 Visual Tagger**: Analyzes installed VRM and Live2D models, extracting hair colors, eye traits, clothing styles, and facial features.
- **Automated Voice Assignment**: Scans the available TTS provider registry and auto-matches character gender, age, and accent profiles with fallback voice routing.

### Multi-Actor Cast Alignment

![Actor Alignment](/showcase/animadex-actor-alignment.avif)

For multi-actor or visual novel scenarios, AnimaDex organizes characters into cast rosters:
- Aligns actor identifiers (`actor_aqua`, `actor_nia`, etc.) with specific visual models and wardrobe assets.
- Preserves token bindings so multi-character conversations transition seamlessly on stage.

---

## AI Story & Scenario Generation

![AI Story & Scenario Generator](/showcase/animadex-story-generator.avif)

Step 3 of the wizard features an LLM scenario idea generator tailored to the character's archetype:
- **Trope-Driven Scenarios**: Select from narrative tropes (Slice of Life, Cyberpunk Heist, Fantasy Guild, Late Night Study) to generate three distinct scenario proposals.
- **Turn 0 Greeting Synthesis**: Produces fully formed first greetings containing inline acting tokens, emotional markers, and personalized `{{user}}` substitutions.
- **Action-Split Confirmation**: Allows inspecting, editing, or re-rolling proposals before committing the card to the stage.

---

## Key Capabilities

- **Indexed Anime Dataset Search**: Real-time autocomplete across thousands of established characters.
- **Custom Character Creator**: Fast drafting for original characters (OCs) and custom lore.
- **WD14 Visual Model Tagging**: Automatic visual trait extraction for intelligent model matching.
- **Auto-Assigned Voice Profiles**: Immediate speech capability matching character archetypes.
- **Multi-Actor Cast Rosters**: Seamless alignment of multi-character card assets.
- **AI Story Idea Suggester**: Generates 3 contextual scenario proposals with first-turn greetings and acting cues.
