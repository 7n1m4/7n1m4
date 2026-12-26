// SPDX-License-Identifier: MIT

/// The V3 first-run steps, in canonical order.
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

/// The unfiltered list is indexed by step ID, never by a visible position.
final List<OnboardingStepDef> onboardingStepDefs =
    List<OnboardingStepDef>.unmodifiable(OnboardingStepId.values.map(_stepDef));

OnboardingStepDef _stepDef(OnboardingStepId id) {
  const s = OnboardingStrings.instance;
  OnboardingStepDef step(String label, String subtitle, [String? moduleKey]) =>
      OnboardingStepDef(
        id: id,
        label: label,
        subtitle: subtitle,
        moduleKey: moduleKey,
      );

  return switch (id) {
    OnboardingStepId.welcome => step(s.stepsWelcomeLabel, s.stepsWelcomeSubtitle),
    OnboardingStepId.triage => step(s.stepsTriageLabel, s.stepsTriageSubtitle),
    OnboardingStepId.appearance =>
      step(s.stepsAppearanceLabel, s.stepsAppearanceSubtitle),
    OnboardingStepId.experience =>
      step(s.stepsExperienceLabel, s.stepsExperienceSubtitle),
    OnboardingStepId.profile => step(s.stepsProfileLabel, s.stepsProfileSubtitle),
    OnboardingStepId.vessel => step(s.stepsVesselLabel, s.stepsVesselSubtitle),
    OnboardingStepId.consciousness =>
      step(s.stepsConsciousnessLabel, s.stepsConsciousnessSubtitle),
    OnboardingStepId.persona => step(s.stepsPersonaLabel, s.stepsPersonaSubtitle),
    OnboardingStepId.hearing =>
      step(s.stepsHearingLabel, s.stepsHearingSubtitle, 'hearing'),
    OnboardingStepId.speech =>
      step(s.stepsSpeechLabel, s.stepsSpeechSubtitle, 'speech'),
    OnboardingStepId.thinking =>
      step(s.stepsThinkingLabel, s.stepsThinkingSubtitle, 'thinking'),
    OnboardingStepId.emotions =>
      step(s.stepsEmotionsLabel, s.stepsEmotionsSubtitle, 'emotions'),
    OnboardingStepId.vision =>
      step(s.stepsVisionLabel, s.stepsVisionSubtitle, 'vision'),
    OnboardingStepId.screen =>
      step(s.stepsScreenLabel, s.stepsScreenSubtitle, 'screen'),
    OnboardingStepId.proactivity =>
      step(s.stepsProactivityLabel, s.stepsProactivitySubtitle, 'proactivity'),
    OnboardingStepId.artistry =>
      step(s.stepsArtistryLabel, s.stepsArtistrySubtitle, 'artistry'),
    OnboardingStepId.memory =>
      step(s.stepsMemoryLabel, s.stepsMemorySubtitle, 'memory'),
    OnboardingStepId.tools =>
      step(s.stepsToolsLabel, s.stepsToolsSubtitle, 'tools'),
    OnboardingStepId.finale => step(s.stepsFinaleLabel, s.stepsFinaleSubtitle),
  };
}

/// Stepper copy follows the canonical ID even for a caller-supplied definition.
String onboardingStepLabel(OnboardingStepDef step) =>
    onboardingStepDefs[step.id.index].label;

/// Resolve the matching subtitle independently of the caller's display fields.
String onboardingStepSubtitle(OnboardingStepDef step) =>
    onboardingStepDefs[step.id.index].subtitle;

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
