// SPDX-License-Identifier: GPL-3.0-or-later

/// The 18 V3 first-run steps, in canonical order.
///
/// Labels and subtitles mirror `ONBOARDING_V3_STEPS` in the Vue reference
/// (`onboarding/v3/types.ts`); the visible copy comes from the shared locale
/// getters in [OnboardingStrings].
library;

import 'onboarding_strings.dart';

/// One wizard step.
enum OnboardingStepId {
  welcome,
  triage,
  appearance,
  experience,
  profile,
  vessel,
  consciousness,
  persona,
  hearing,
  speech,
  thinking,
  emotions,
  vision,
  screen,
  proactivity,
  artistry,
  memory,
  tools,
  finale,
}

/// A step definition: its id, the module toggle that gates it (if any), and
/// the shared-locale label and subtitle.
final class OnboardingStepDef {
  const OnboardingStepDef({
    required this.id,
    required this.label,
    required this.subtitle,
    this.moduleKey,
  });

  final OnboardingStepId id;
  final String label;
  final String subtitle;

  /// The draft module toggle that enables this step; `null` steps always show.
  final String? moduleKey;
}

/// The canonical step list, in Vue declaration order.
const List<OnboardingStepDef> onboardingStepDefs = <OnboardingStepDef>[
  OnboardingStepDef(
    id: OnboardingStepId.welcome,
    label: 'Welcome',
    subtitle: 'Private Companion Studio',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.triage,
    label: 'Account',
    subtitle: 'Account Sign-In & Architecture',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.appearance,
    label: 'Appearance',
    subtitle: 'Language, Theme & Accent',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.experience,
    label: 'Experience',
    subtitle: 'Interaction Archetype',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.profile,
    label: 'User Profile',
    subtitle: 'Who Are You?',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.vessel,
    label: 'Physical Vessel',
    subtitle: 'Live2D / VRM Avatar Body',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.consciousness,
    label: 'Consciousness',
    subtitle: 'Reasoning Engine (LLM)',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.persona,
    label: 'Soul & Persona',
    subtitle: 'Personality Core',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.hearing,
    label: 'Hearing',
    subtitle: 'Voice Transcription (STT)',
    moduleKey: 'hearing',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.speech,
    label: 'Speech',
    subtitle: 'Neural Voice Studio (TTS)',
    moduleKey: 'speech',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.thinking,
    label: 'Thinking',
    subtitle: 'Pacing & Subconscious Asides',
    moduleKey: 'thinking',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.emotions,
    label: 'Emotions',
    subtitle: '2-Pass ACT Expression Bridge',
    moduleKey: 'emotions',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.vision,
    label: 'Vision',
    subtitle: 'Chat Photo & Image Analysis',
    moduleKey: 'vision',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.screen,
    label: 'Screen',
    subtitle: 'Desktop Screen Watching',
    moduleKey: 'screen',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.proactivity,
    label: 'Proactivity',
    subtitle: 'Daily Schedule & Heartbeats',
    moduleKey: 'proactivity',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.artistry,
    label: 'Artistry',
    subtitle: 'Image Journal (Deprecated)',
    moduleKey: 'artistry',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.memory,
    label: 'Memory',
    subtitle: 'Cognitive Memory Hierarchy',
    moduleKey: 'memory',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.tools,
    label: 'Tools',
    subtitle: 'Automation & Desktop MCP',
    moduleKey: 'tools',
  ),
  OnboardingStepDef(
    id: OnboardingStepId.finale,
    label: 'Stage Finale',
    subtitle: 'Pre-Flight Readiness & Launch',
  ),
];

/// Resolve a step's localized label from the shared locale.
String onboardingStepLabel(OnboardingStepDef step) => switch (step.id) {
  OnboardingStepId.welcome => OnboardingStrings.instance.stepsWelcomeLabel,
  OnboardingStepId.triage => OnboardingStrings.instance.stepsTriageLabel,
  OnboardingStepId.appearance =>
    OnboardingStrings.instance.stepsAppearanceLabel,
  OnboardingStepId.experience =>
    OnboardingStrings.instance.stepsExperienceLabel,
  OnboardingStepId.profile => OnboardingStrings.instance.stepsProfileLabel,
  OnboardingStepId.vessel => OnboardingStrings.instance.stepsVesselLabel,
  OnboardingStepId.consciousness =>
    OnboardingStrings.instance.stepsConsciousnessLabel,
  OnboardingStepId.persona => OnboardingStrings.instance.stepsPersonaLabel,
  OnboardingStepId.hearing => OnboardingStrings.instance.stepsHearingLabel,
  OnboardingStepId.speech => OnboardingStrings.instance.stepsSpeechLabel,
  OnboardingStepId.thinking => OnboardingStrings.instance.stepsThinkingLabel,
  OnboardingStepId.emotions => OnboardingStrings.instance.stepsEmotionsLabel,
  OnboardingStepId.vision => OnboardingStrings.instance.stepsVisionLabel,
  OnboardingStepId.screen => OnboardingStrings.instance.stepsScreenLabel,
  OnboardingStepId.proactivity =>
    OnboardingStrings.instance.stepsProactivityLabel,
  OnboardingStepId.artistry => OnboardingStrings.instance.stepsArtistryLabel,
  OnboardingStepId.memory => OnboardingStrings.instance.stepsMemoryLabel,
  OnboardingStepId.tools => OnboardingStrings.instance.stepsToolsLabel,
  OnboardingStepId.finale => OnboardingStrings.instance.stepsFinaleLabel,
};

/// Resolve a step's localized subtitle from the shared locale.
String onboardingStepSubtitle(OnboardingStepDef step) => switch (step.id) {
  OnboardingStepId.welcome => OnboardingStrings.instance.stepsWelcomeSubtitle,
  OnboardingStepId.triage => OnboardingStrings.instance.stepsTriageSubtitle,
  OnboardingStepId.appearance =>
    OnboardingStrings.instance.stepsAppearanceSubtitle,
  OnboardingStepId.experience =>
    OnboardingStrings.instance.stepsExperienceSubtitle,
  OnboardingStepId.profile => OnboardingStrings.instance.stepsProfileSubtitle,
  OnboardingStepId.vessel => OnboardingStrings.instance.stepsVesselSubtitle,
  OnboardingStepId.consciousness =>
    OnboardingStrings.instance.stepsConsciousnessSubtitle,
  OnboardingStepId.persona => OnboardingStrings.instance.stepsPersonaSubtitle,
  OnboardingStepId.hearing => OnboardingStrings.instance.stepsHearingSubtitle,
  OnboardingStepId.speech => OnboardingStrings.instance.stepsSpeechSubtitle,
  OnboardingStepId.thinking => OnboardingStrings.instance.stepsThinkingSubtitle,
  OnboardingStepId.emotions => OnboardingStrings.instance.stepsEmotionsSubtitle,
  OnboardingStepId.vision => OnboardingStrings.instance.stepsVisionSubtitle,
  OnboardingStepId.screen => OnboardingStrings.instance.stepsScreenSubtitle,
  OnboardingStepId.proactivity =>
    OnboardingStrings.instance.stepsProactivitySubtitle,
  OnboardingStepId.artistry => OnboardingStrings.instance.stepsArtistrySubtitle,
  OnboardingStepId.memory => OnboardingStrings.instance.stepsMemorySubtitle,
  OnboardingStepId.tools => OnboardingStrings.instance.stepsToolsSubtitle,
  OnboardingStepId.finale => OnboardingStrings.instance.stepsFinaleSubtitle,
};

/// The steps to show for a draft: module-gated steps drop out, and the vessel
/// step disappears when the archetype binds no body. Mirrors `activeSteps` in
/// `onboarding-v3.vue`, including the re-indexing.
List<OnboardingStepDef> activeOnboardingSteps(
  Map<String, dynamic> modules, {
  required bool hasNoVessel,
}) {
  final visible = onboardingStepDefs
      .where((step) {
        if (step.id == OnboardingStepId.vessel) return !hasNoVessel;
        final key = step.moduleKey;
        if (key == null) return true;
        return modules[key] == true;
      })
      .toList(growable: false);
  return visible;
}
