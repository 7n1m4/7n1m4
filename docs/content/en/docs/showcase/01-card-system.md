# AIRI Card Character System

![AIRI Card Character System](/showcase/hero-01-card-system.avif)

The **AIRI Card Character System** turns characters into portable, multi-faculty entities — one asset that bundles the 3D/2D vessel, wardrobe, voice profile, acting directives, and operating schedule.

Card identity is daemon-owned (`crates/anima-core/src/cards.rs`, `cards.*` verbs) and rendered by the Flutter client (`apps/flutter/lib/features/cards/`); the former 10-tab editor in the deleted `stage-pages`/`stage-ui` is a behaviour reference in git history only. CCv2/CCv3 + `extensions.airi` schema and PNG interop survive in the Rust card code.

See the [airi-card-editor-wizard](https://github.com/7n1m4/AnimA/blob/main/.agents/skills/airi-card-editor-wizard/SKILL.md) and [airi-card-schema](https://github.com/7n1m4/AnimA/blob/main/.agents/skills/airi-card-schema/SKILL.md) skill documents for the editor tab map and schema bindings as behaviour references.

> [!NOTE]
> The former **Artistry & Autonomous Director** tab is deprecated and disabled; image generation no longer runs. Existing visual assets remain viewable and are preserved on export/import.