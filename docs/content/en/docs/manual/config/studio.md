---
title: Studio
description: Orchestrate multi-actor scenes, outfit changes, and atmospheric states without binding your character to a single static model or look.
---

# Studio

Anima's Studio (the concept stack, Base vs. Layer concepts, actor tokens, outfit pinning, and the deprecated Director generation seam) is daemon state rendered by the Flutter stage (`apps/flutter/lib/features/stage/`); the deleted `stage-ui` artistry stores are a behaviour reference in git history only.

> [!WARNING]
> AI image generation, including Autonomous Artistry and the Director generation loop, is deprecated and disabled. Existing images remain available as read-only background/journal history; Studio actor-token and static-asset routing still work.

See the [Feature Showcase: Production Studio & Autonomous Artistry](../../showcase/09-artistry) for the Studio surfaces (deprecated generation seam noted there), and `apps/flutter/lib/features/stage/stage_scene_manager.dart` for the live scene manager. The former `STUDIO-CONCEPTS.md` code-colocated doc was deleted with `packages/stage-ui`.