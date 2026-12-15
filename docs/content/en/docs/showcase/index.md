# Feature Showcase

A visual walkthrough of everything this fork adds to Project Anima. Click any feature card to explore comprehensive screenshots, technical architectures, and live interaction surfaces.

---

## Getting Started & Onboarding

<div class="grid-container">

<div class="showcase-card" style="opacity:0.55">
  <div class="showcase-card-img">
    <img src="/showcase/onboarding-v3-quick-start.avif" alt="Onboarding V3 & Quick Start Cockpit" loading="lazy" />
  </div>
  <div class="showcase-card-body">
    <h3 class="showcase-card-title">Onboarding V3 & Quick Start Cockpit — RETIRED wave58</h3>
    <p class="showcase-card-label">Page purged in wave58; live onboarding is the Flutter `apps/flutter/lib/features/onboarding/` flow.</p>
  </div>
</div>

<div class="showcase-card" style="opacity:0.55">
  <div class="showcase-card-img">
    <img src="/showcase/hero-01-settings-hub.avif" alt="Settings Hub & The Engine Room" loading="lazy" />
  </div>
  <div class="showcase-card-body">
    <h3 class="showcase-card-title">Settings Hub & The Engine Room — RETIRED wave58</h3>
    <p class="showcase-card-label">Page purged in wave58; use the Configuration Guide (`docs/content/en/docs/manual/config/index.md`) and Flutter Settings.</p>
  </div>
</div>

</div>

---

## Character System

<div class="grid-container">

<a href="/en/docs/showcase/01-card-system" class="showcase-card">
  <div class="showcase-card-img">
    <img src="/showcase/hero-01-card-system.avif" alt="AIRI Card Character System" loading="lazy" />
  </div>
  <div class="showcase-card-body">
    <h3 class="showcase-card-title">AIRI Card Character System</h3>
    <p class="showcase-card-label">Import, export, and deeply configure characters with a 10-tab editor — native JSON plus SillyTavern PNG compatibility and full bundling.</p>
  </div>
</a>

<a href="/en/docs/showcase/02-animadex-wizard" class="showcase-card">
  <div class="showcase-card-img">
    <img src="/showcase/hero-02-animadex-wizard.avif" alt="AnimaDex Guided Card Creator" loading="lazy" />
  </div>
  <div class="showcase-card-body">
    <h3 class="showcase-card-title">AnimaDex Guided Card Creator</h3>
    <p class="showcase-card-label">Multi-step wizard for synthesizing cards from scratch with AI story suggestions, WD14 auto-tagging, and voice auto-assignment.</p>
  </div>
</a>

</div>

---

## Stage & Models

<div class="grid-container">

<div class="showcase-card" style="opacity:0.55">
  <div class="showcase-card-img">
    <img src="/showcase/hero-03-model-selector.avif" alt="Avatars & Model Selector" loading="lazy" />
  </div>
  <div class="showcase-card-body">
    <h3 class="showcase-card-title">Avatars & Model Selector — RETIRED wave58</h3>
    <p class="showcase-card-label">Page purged in wave58; live model rendering is Flutter stage/native surfaces (`apps/flutter/lib/features/stage/`, `packages/flutter_anima_render`).</p>
  </div>
</div>

<div class="showcase-card" style="opacity:0.55">
  <div class="showcase-card-img">
    <img src="/showcase/model-customizer-ai-curation.avif" alt="Live2D Interactive Runtime & DSL" loading="lazy" />
  </div>
  <div class="showcase-card-body">
    <h3 class="showcase-card-title">Live2D Interactive Runtime & DSL — RETIRED wave58</h3>
    <p class="showcase-card-label">Page purged in wave58; the former Rust Live2D DSL VM (`crates/anima-core/src/live2d_dsl/`) was RETIRED w7387.</p>
  </div>
</div>

</div>

---

## Chat & Desktop

<div class="grid-container">

<div class="showcase-card" style="opacity:0.55">
  <div class="showcase-card-img">
    <img src="/showcase/hero-05-chatbox-redesign.avif" alt="3-Column Chat Workspace & Grounding" loading="lazy" />
  </div>
  <div class="showcase-card-body">    <h3 class="showcase-card-title">3-Column Chat Workspace & Grounding — RETIRED wave58</h3>
    <p class="showcase-card-label">Page purged in wave58; live chat is the Flutter chat feature (`apps/flutter/lib/features/chat/`) over the daemon gateway.</p>
  </div>
</div>

<div class="showcase-card" style="opacity:0.55">
  <div class="showcase-card-img">
    <img src="/showcase/hero-06-control-strip.avif" alt="Desktop Embodiment & Floating Control Strip" loading="lazy" />
  </div>
  <div class="showcase-card-body">
    <h3 class="showcase-card-title">Desktop Embodiment & Control Strip — RETIRED wave58</h3>
    <p class="showcase-card-label">Page purged in wave58; live control strip is Flutter stage (`apps/flutter/lib/features/stage/stage_control_strip.dart`).</p>
  </div>
</div>

</div>

---

## AI & Cognition

<div class="grid-container">

<a href="/en/docs/showcase/07-producer-subsystem" class="showcase-card">
  <div class="showcase-card-img">
    <img src="/showcase/producer-directives-live-chat.avif" alt="AI Producer Subsystem & Intimacy Engine" loading="lazy" />
  </div>
  <div class="showcase-card-body">
    <h3 class="showcase-card-title">AI Producer Subsystem & Intimacy Engine</h3>
    <p class="showcase-card-label">Stateless suggestion engine (Producer Lite) plus campaign orchestration (Producer+) with intimacy engine and live chat directives.</p>
  </div>
</a>

<a href="/en/docs/showcase/08-situational-awareness" class="showcase-card">
  <div class="showcase-card-img">
    <img src="/showcase/hero-08-situational-awareness.avif" alt="Situational Awareness & Pacing" loading="lazy" />
  </div>
  <div class="showcase-card-body">
    <h3 class="showcase-card-title">Situational Awareness & Pacing</h3>
    <p class="showcase-card-label">Desktop perception, active-window telemetry, OS sensors, AFK gates, contextual spoken fillers, and interactive VLM simulator.</p>
  </div>
</a>

</div>

---

## Creative & Platforms

<div class="grid-container">

<a href="/en/docs/showcase/09-artistry" class="showcase-card">
  <div class="showcase-card-img">
    <img src="/showcase/hero-09-artistry-studio.avif" alt="Production Studio & Autonomous Artistry" loading="lazy" />
  </div>
  <div class="showcase-card-body">
    <h3 class="showcase-card-title">Production Studio & Autonomous Artistry</h3>
    <p class="showcase-card-label showcase-card-deprecated">Deprecated — AI image generation is disabled; existing images remain as read-only history. Image control is moving to an external SAI integration.</p>
    <p class="showcase-card-label">Director's Monitor, concept stacks (Base/Layer), ComfyUI BYOW pipeline, multi-actor handoff, Scene Vault, and World Bible directives. The generation pipeline is retained only as the seam for that integration.</p>
  </div>
</a>

<a href="/en/docs/showcase/10-discord-integration" class="showcase-card">
  <div class="showcase-card-img">
    <img src="/showcase/hero-10-discord-surfaces.avif" alt="Discord Gateway & Connected Surfaces" loading="lazy" />
  </div>
  <div class="showcase-card-body">
    <h3 class="showcase-card-title">Discord Gateway & Connected Surfaces</h3>
    <p class="showcase-card-label">Dual execution targets (Local Desktop Gateway vs Cloudflare Workers 24/7 Edge Relay), multi-channel context routing, and VLM image intake.</p>
  </div>
</a>

</div>

<style>
.grid-container {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(300px, 1fr));
  gap: 1.5rem;
  margin-top: 1rem;
  margin-bottom: 1.5rem;
}

.showcase-card {
  display: flex;
  flex-direction: column;
  border: 1px solid var(--vp-c-border);
  border-radius: 0.85rem;
  overflow: hidden;
  text-decoration: none !important;
  transition: border-color 0.2s, box-shadow 0.2s, transform 0.15s;
  background: var(--vp-c-bg-soft);
}

.showcase-card:hover {
  border-color: var(--vp-c-brand-1);
  box-shadow: 0 4px 20px rgba(0, 0, 0, 0.18);
  transform: translateY(-2px);
}

.showcase-card-img {
  aspect-ratio: 16 / 9;
  overflow: hidden;
  background: var(--vp-c-bg-mute);
  position: relative;
}

.showcase-card-img img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}

.showcase-card-body {
  padding: 0.85rem 1rem 1rem;
  display: flex;
  flex-direction: column;
  gap: 0.35rem;
}

.showcase-card-title {
  margin: 0 !important;
  font-size: 1rem !important;
  font-weight: 600 !important;
  color: var(--vp-c-text-1) !important;
  line-height: 1.3 !important;
}

.showcase-card-label {
  margin: 0 !important;
  font-size: 0.82rem;
  color: var(--vp-c-text-2);
  line-height: 1.45;
}

.showcase-card-deprecated {
  color: var(--vp-c-brand-1) !important;
  font-weight: 600;
}
</style>
