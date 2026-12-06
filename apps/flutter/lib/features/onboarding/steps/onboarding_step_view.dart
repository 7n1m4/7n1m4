// SPDX-License-Identifier: GPL-3.0-or-later
// The one generic V3 first-run step widget.
//
// Every step is the same shape in the shared locale: a label, a subtitle, a
// title, a description, an optional companion greeting, and zero or more
// controls. Rather than hand-write 18 near-identical widgets, this file
// declares the 18 steps as data ([onboardingStepSpecs]) and renders whichever
// one the host asks for. A control writes straight into the in-memory
// [OnboardingDraft]; nothing here touches the daemon.

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:flutter/material.dart';

import '../draft_store.dart';
import '../onboarding_strings.dart';
import '../step_defs.dart';
import 'step_scaffold.dart';

/// One control a step renders.
sealed class OnboardingControl {
  const OnboardingControl();
}

/// A labelled text field bound to a draft string field.
final class OnboardingTextFieldControl extends OnboardingControl {
  const OnboardingTextFieldControl({
    required this.label,
    required this.field,
    this.placeholder,
    this.help,
    this.maxLines = 1,
  });

  final String label;
  final String field;
  final String? placeholder;
  final String? help;
  final int maxLines;
}

/// A single-choice group bound to a draft string field.
final class OnboardingChoiceControl extends OnboardingControl {
  const OnboardingChoiceControl({
    required this.label,
    required this.field,
    required this.options,
  });

  final String label;
  final String field;
  final List<({String value, String label})> options;
}

/// An on/off switch bound to a draft bool field.
final class OnboardingToggleControl extends OnboardingControl {
  const OnboardingToggleControl({
    required this.label,
    required this.field,
    this.description,
    this.defaultValue = false,
  });

  final String label;
  final String field;
  final String? description;
  final bool defaultValue;
}

/// A static informational section: a title, an optional description and chips.
final class OnboardingInfoControl extends OnboardingControl {
  const OnboardingInfoControl({
    required this.title,
    this.description,
    this.chips = const <String>[],
  });

  final String title;
  final String? description;
  final List<String> chips;
}

/// Everything the generic renderer needs for one step.
final class OnboardingStepSpec {
  const OnboardingStepSpec({
    required this.id,
    required this.title,
    required this.description,
    this.greeting,
    this.controls = const <OnboardingControl>[],
  });

  final OnboardingStepId id;
  final String title;
  final String description;
  final String? greeting;
  final List<OnboardingControl> controls;
}

/// The 18 steps, in canonical order, with their copy and controls.
final List<OnboardingStepSpec> onboardingStepSpecs = <OnboardingStepSpec>[
  OnboardingStepSpec(
    id: OnboardingStepId.welcome,
    title: OnboardingStrings.instance.stepsWelcomeHeroTitle,
    description: OnboardingStrings.instance.stepsWelcomeHeroSubtitle,
    greeting: OnboardingStrings.instance.stepsWelcomeCompanionQuote,
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.triage,
    title: OnboardingStrings.instance.stepsTriageTitle,
    description: OnboardingStrings.instance.stepsTriageDescription,
    greeting: OnboardingStrings.instance.stepsTriageCompanionGreeting,
    controls: <OnboardingControl>[
      OnboardingChoiceControl(
        label: OnboardingStrings.instance.stepsTriageTitle,
        field: 'architecture',
        options: <({String value, String label})>[
          (
            value: 'local',
            label: OnboardingStrings.instance.stepsTriageLocalOptionTitle,
          ),
        ],
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.appearance,
    title: OnboardingStrings.instance.stepsAppearanceTitle,
    description: OnboardingStrings.instance.stepsAppearanceDescription,
    greeting: OnboardingStrings.instance.stepsAppearanceCompanionGreeting,
    controls: <OnboardingControl>[
      OnboardingChoiceControl(
        label: OnboardingStrings.instance.stepsAppearanceThemeSectionTitle,
        field: 'themeMode',
        options: <({String value, String label})>[
          (
            value: 'dark',
            label: OnboardingStrings.instance.stepsAppearanceThemeSectionDark,
          ),
          (
            value: 'light',
            label: OnboardingStrings.instance.stepsAppearanceThemeSectionLight,
          ),
          (
            value: 'system',
            label: OnboardingStrings.instance.stepsAppearanceThemeSectionSystem,
          ),
        ],
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.experience,
    title: OnboardingStrings.instance.stepsExperienceTitle,
    description: OnboardingStrings.instance.stepsExperienceDescription,
    greeting: OnboardingStrings.instance.stepsExperienceCompanionGreeting,
    controls: <OnboardingControl>[
      OnboardingChoiceControl(
        label: OnboardingStrings.instance.stepsExperienceLabel,
        field: 'experienceArchetype',
        options: <({String value, String label})>[
          (
            value: 'quiet',
            label:
                OnboardingStrings.instance.stepsExperienceArchetypesQuietTitle,
          ),
          (
            value: 'casual',
            label:
                OnboardingStrings.instance.stepsExperienceArchetypesCasualTitle,
          ),
          (
            value: 'muse',
            label:
                OnboardingStrings.instance.stepsExperienceArchetypesMuseTitle,
          ),
          (
            value: 'copilot',
            label: OnboardingStrings
                .instance
                .stepsExperienceArchetypesCopilotTitle,
          ),
          (
            value: 'roommate',
            label: OnboardingStrings
                .instance
                .stepsExperienceArchetypesRoommateTitle,
          ),
          (
            value: 'swiss-army',
            label: OnboardingStrings
                .instance
                .stepsExperienceArchetypesSwissArmyTitle,
          ),
        ],
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.profile,
    title: OnboardingStrings.instance.stepsProfileTitle,
    description: OnboardingStrings.instance.stepsProfileDescription,
    greeting: OnboardingStrings.instance.stepsProfileCompanionGreeting,
    controls: <OnboardingControl>[
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsProfileUserNameLabel,
        field: 'userName',
        placeholder: OnboardingStrings.instance.stepsProfileUserNamePlaceholder,
        help: OnboardingStrings.instance.stepsProfileUserNameHelp,
      ),
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsProfileUserBioLabel,
        field: 'userDescription',
        placeholder: OnboardingStrings.instance.stepsProfileUserBioPlaceholder,
        help: OnboardingStrings.instance.stepsProfileUserBioHelp,
        maxLines: 3,
      ),
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsProfileVisualPromptLabel,
        field: 'userPrompt',
        placeholder: OnboardingStrings.instance.stepsProfileVisualPromptHint,
        help: OnboardingStrings.instance.stepsProfileVisualPromptHelp,
        maxLines: 2,
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.vessel,
    title: OnboardingStrings.instance.stepsVesselTitle,
    description: OnboardingStrings.instance.stepsVesselDescription,
    greeting: OnboardingStrings.instance.stepsVesselCompanionGreeting,
    controls: <OnboardingControl>[
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsVesselSelectedAvatar,
        field: 'vesselDisplayModelId',
        help: OnboardingStrings.instance.stepsVesselVisualStyleDescriptor,
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.consciousness,
    title: OnboardingStrings.instance.stepsConsciousnessTitle,
    description: OnboardingStrings.instance.stepsConsciousnessDescription,
    controls: <OnboardingControl>[
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsConsciousnessTabsCloud,
        field: 'llmProvider',
      ),
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsConsciousnessModel,
        field: 'llmModel',
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.persona,
    title: OnboardingStrings.instance.stepsPersonaTitle,
    description: OnboardingStrings.instance.stepsPersonaDescription,
    controls: <OnboardingControl>[
      OnboardingChoiceControl(
        label: OnboardingStrings.instance.stepsPersonaCharacterName,
        field: 'personaCardId',
        options: <({String value, String label})>[
          (
            value: 'default',
            label: OnboardingStrings.instance.stepsPersonaPresetCardsAiri,
          ),
        ],
      ),
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsPersonaCharacterName,
        field: 'companionName',
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.hearing,
    title: OnboardingStrings.instance.stepsHearingTitle,
    description: OnboardingStrings.instance.stepsHearingDescription,
    greeting: OnboardingStrings.instance.stepsHearingAssistantMessage,
    controls: <OnboardingControl>[
      OnboardingChoiceControl(
        label: OnboardingStrings.instance.stepsHearingLocalWhisper,
        field: 'sttProvider',
        options: <({String value, String label})>[
          (
            value: 'whisper-local',
            label: OnboardingStrings.instance.stepsHearingLocalWhisper,
          ),
          (
            value: 'browser',
            label: OnboardingStrings.instance.stepsHearingWebSpeechApi,
          ),
        ],
      ),
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsHearingWhisperWebgpuModel,
        field: 'sttModel',
      ),
      OnboardingChoiceControl(
        label: OnboardingStrings.instance.stepsHearingPushToTalkTriggerKey,
        field: 'sttTriggerKey',
        options: <({String value, String label})>[
          (
            value: 'Caps',
            label:
                OnboardingStrings.instance.stepsHearingHotkeyOptionsCapsLabel,
          ),
          (
            value: 'Num',
            label: OnboardingStrings.instance.stepsHearingHotkeyOptionsNumLabel,
          ),
          (
            value: 'Scroll',
            label:
                OnboardingStrings.instance.stepsHearingHotkeyOptionsScrollLabel,
          ),
        ],
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.speech,
    title: OnboardingStrings.instance.stepsSpeechTitle,
    description: OnboardingStrings.instance.stepsSpeechDescription,
    controls: <OnboardingControl>[
      OnboardingChoiceControl(
        label: OnboardingStrings.instance.stepsSpeechVoiceCardsKokoro,
        field: 'ttsProvider',
        options: <({String value, String label})>[
          (
            value: 'kokoro-local',
            label: OnboardingStrings.instance.stepsSpeechVoiceCardsKokoro,
          ),
          (
            value: 'pocket-tts-local',
            label: OnboardingStrings.instance.stepsSpeechVoiceCardsEdge,
          ),
        ],
      ),
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsSpeechVoiceSelect,
        field: 'ttsVoiceId',
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.thinking,
    title: OnboardingStrings.instance.stepsThinkingTitle,
    description: OnboardingStrings.instance.stepsThinkingDescription,
    controls: <OnboardingControl>[
      OnboardingChoiceControl(
        label: OnboardingStrings.instance.stepsThinkingLabel,
        field: 'pacingPreset',
        options: <({String value, String label})>[
          (
            value: 'snappy',
            label: OnboardingStrings.instance.stepsThinkingPresetsSnappyTitle,
          ),
          (
            value: 'balanced',
            label: OnboardingStrings.instance.stepsThinkingPresetsBalancedTitle,
          ),
          (
            value: 'deep',
            label: OnboardingStrings.instance.stepsThinkingPresetsDeepCotTitle,
          ),
        ],
      ),
      OnboardingToggleControl(
        label: OnboardingStrings.instance.stepsThinkingSubconsciousAsides,
        field: 'subconsciousAsides',
        description: OnboardingStrings.instance.stepsThinkingAsidesDescription,
        defaultValue: true,
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.emotions,
    title: OnboardingStrings.instance.stepsEmotionsHeading,
    description: OnboardingStrings.instance.stepsEmotionsDescription,
    greeting: OnboardingStrings.instance.stepsEmotionsCompanionGreeting,
    controls: <OnboardingControl>[
      OnboardingInfoControl(
        title: OnboardingStrings.instance.stepsEmotionsPass1Title,
        description: OnboardingStrings.instance.stepsEmotionsPass1Desc,
      ),
      OnboardingInfoControl(
        title: OnboardingStrings.instance.stepsEmotionsPass2Title,
        description: OnboardingStrings.instance.stepsEmotionsPass2Desc,
        chips: <String>[
          OnboardingStrings.instance.stepsEmotionsTestExpressionsHappy,
          OnboardingStrings.instance.stepsEmotionsTestExpressionsFlustered,
          OnboardingStrings.instance.stepsEmotionsTestExpressionsThinking,
        ],
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.vision,
    title: OnboardingStrings.instance.stepsVisionTitle,
    description: OnboardingStrings.instance.stepsVisionDescription,
    controls: <OnboardingControl>[
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsVisionEngineTitle,
        field: 'visionProvider',
      ),
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsVisionEngineTitle,
        field: 'visionModel',
      ),
      OnboardingChoiceControl(
        label: OnboardingStrings.instance.stepsVisionTestPrompt,
        field: 'visionStrategy',
        options: <({String value, String label})>[
          (
            value: 'direct',
            label: OnboardingStrings.instance.stepsVisionTabsLocal,
          ),
          (
            value: 'forward',
            label: OnboardingStrings.instance.stepsVisionTabsCustom,
          ),
        ],
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.screen,
    title: OnboardingStrings.instance.stepsScreenTitle,
    description: OnboardingStrings.instance.stepsScreenDescription,
    controls: <OnboardingControl>[
      OnboardingToggleControl(
        label: OnboardingStrings.instance.stepsScreenScreenWatchingActive,
        field: 'screenWatcherEnabled',
        description: OnboardingStrings
            .instance
            .stepsScreenEnableBackgroundDesktopFrameCapturesPromotesSignificantVisualDifferenc,
        defaultValue: true,
      ),
      OnboardingChoiceControl(
        label: OnboardingStrings.instance.stepsScreenReactionDeliveryMode,
        field: 'screenWatcherMode',
        options: <({String value, String label})>[
          (
            value: 'voice-and-bubble',
            label: OnboardingStrings
                .instance
                .stepsScreenReactionModesVoiceandbubbleTitle,
          ),
          (
            value: 'bubble-only',
            label: OnboardingStrings
                .instance
                .stepsScreenReactionModesBubbleonlyTitle,
          ),
          (
            value: 'voice-only',
            label: OnboardingStrings
                .instance
                .stepsScreenReactionModesVoiceonlyTitle,
          ),
          (
            value: 'muted',
            label:
                OnboardingStrings.instance.stepsScreenReactionModesMutedTitle,
          ),
        ],
      ),
      OnboardingChoiceControl(
        label: OnboardingStrings.instance.stepsScreenPerceptionEngineTier,
        field: 'screenWatcherTier',
        options: <({String value, String label})>[
          (
            value: 'lightweight',
            label: OnboardingStrings
                .instance
                .stepsScreenVisionTiersLightweightTitle,
          ),
          (
            value: 'moondream',
            label:
                OnboardingStrings.instance.stepsScreenVisionTiersMoondreamTitle,
          ),
        ],
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.proactivity,
    title: OnboardingStrings.instance.stepsProactivityTitle,
    description: OnboardingStrings.instance.stepsProactivityDescription,
    greeting: OnboardingStrings.instance.stepsProactivityCompanionGreeting,
    controls: <OnboardingControl>[
      OnboardingToggleControl(
        label: OnboardingStrings.instance.stepsProactivityHeartbeats,
        field: 'heartbeatsEnabled',
        description: OnboardingStrings.instance.stepsProactivityHeartbeatsDesc,
        defaultValue: true,
      ),
      OnboardingToggleControl(
        label: OnboardingStrings.instance.stepsProactivityQuietHours,
        field: 'operatingScheduleEnabled',
        description: OnboardingStrings.instance.stepsProactivityQuietHoursDesc,
        defaultValue: true,
      ),
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsProactivityScheduleFrom,
        field: 'bedTime',
      ),
      OnboardingTextFieldControl(
        label: OnboardingStrings.instance.stepsProactivityScheduleTo,
        field: 'wakeUpTime',
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.artistry,
    title: OnboardingStrings.instance.stepsArtistryDeprecatedTitle,
    description: OnboardingStrings.instance.stepsArtistryDescription,
    controls: <OnboardingControl>[
      OnboardingInfoControl(
        title: OnboardingStrings.instance.stepsArtistryDeprecatedTitle,
        description: OnboardingStrings.instance.stepsArtistryDeprecatedNotice,
      ),
      OnboardingInfoControl(
        title: OnboardingStrings.instance.stepsArtistryLabel,
        description:
            OnboardingStrings.instance.stepsArtistryDeprecatedPreserved,
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.memory,
    title: OnboardingStrings.instance.stepsMemoryTitle,
    description: OnboardingStrings.instance.stepsMemoryDescription,
    greeting: OnboardingStrings.instance.stepsMemoryCompanionGreeting,
    controls: <OnboardingControl>[
      OnboardingInfoControl(
        title: OnboardingStrings.instance.stepsMemoryQuadrantsStmmTitle,
        description: OnboardingStrings.instance.stepsMemoryQuadrantsStmmDesc,
      ),
      OnboardingInfoControl(
        title: OnboardingStrings.instance.stepsMemoryQuadrantsLtmmTitle,
        description: OnboardingStrings.instance.stepsMemoryQuadrantsLtmmDesc,
      ),
      OnboardingInfoControl(
        title:
            OnboardingStrings.instance.stepsMemoryQuadrantsEternalThreadTitle,
        description:
            OnboardingStrings.instance.stepsMemoryQuadrantsEternalThreadDesc,
      ),
      OnboardingInfoControl(
        title: OnboardingStrings.instance.stepsMemoryQuadrantsDreamingTitle,
        description:
            OnboardingStrings.instance.stepsMemoryQuadrantsDreamingDesc,
      ),
      OnboardingToggleControl(
        label: OnboardingStrings.instance.stepsMemoryRecentContextTitle,
        field: 'memoryShortTermEnabled',
        defaultValue: true,
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.tools,
    title: OnboardingStrings.instance.stepsToolsTitle,
    description: OnboardingStrings.instance.stepsToolsDescription,
    greeting: OnboardingStrings.instance.stepsToolsGreeting,
    controls: <OnboardingControl>[
      OnboardingToggleControl(
        label: OnboardingStrings.instance.stepsToolsWebSearchTitle,
        field: 'mcpWebSearchEnabled',
        description: OnboardingStrings.instance.stepsToolsWebSearchDesc,
      ),
      OnboardingToggleControl(
        label: OnboardingStrings.instance.stepsToolsDesktopMcpTitle,
        field: 'mcpFilesystemEnabled',
        description: OnboardingStrings.instance.stepsToolsDesktopMcpDesc,
      ),
      OnboardingToggleControl(
        label: OnboardingStrings.instance.stepsToolsMotionGenTitle,
        field: 'toolMotionGeneratorEnabled',
        description: OnboardingStrings.instance.stepsToolsMotionGenDesc,
      ),
    ],
  ),
  OnboardingStepSpec(
    id: OnboardingStepId.finale,
    title: OnboardingStrings.instance.stepsFinaleTitle,
    description: OnboardingStrings.instance.stepsFinaleDescription,
    controls: <OnboardingControl>[
      OnboardingInfoControl(
        title: OnboardingStrings.instance.stepsFinaleGreetingCard,
        chips: <String>[
          OnboardingStrings.instance.stepsFinalePillarsAudio,
          OnboardingStrings.instance.stepsFinalePillarsReasoning,
          OnboardingStrings.instance.stepsFinalePillarsSpeech,
          OnboardingStrings.instance.stepsFinalePillarsAvatar,
        ],
      ),
    ],
  ),
];

/// The generic step renderer: looks up [spec] by id and renders it.
class OnboardingStepView extends StatelessWidget implements OnboardingStep {
  const OnboardingStepView({
    super.key,
    required this.spec,
    required this.draft,
    required this.onNext,
    this.onPrevious,
    this.busy = false,
  });

  final OnboardingStepSpec spec;
  @override
  final OnboardingDraft draft;
  @override
  final VoidCallback onNext;
  @override
  final VoidCallback? onPrevious;

  /// The finale is committing the starter card.
  final bool busy;

  @override
  OnboardingStepDef get step => OnboardingStepDef(
    id: spec.id,
    label: onboardingStepLabel(
      onboardingStepDefs.firstWhere((def) => def.id == spec.id),
    ),
    subtitle: onboardingStepSubtitle(
      onboardingStepDefs.firstWhere((def) => def.id == spec.id),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final isFinale = spec.id == OnboardingStepId.finale;
    return OnboardingStepFrame(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          OnboardingStepHeading(
            title: spec.title,
            description: spec.description,
            greeting: spec.greeting,
          ),
          for (final control in spec.controls) _render(context, control),
          OnboardingStepFooter(
            onPrevious: onPrevious,
            onNext: onNext,
            launch: isFinale,
            busy: busy,
          ),
        ],
      ),
    );
  }

  Widget _render(BuildContext context, OnboardingControl control) {
    final theme = Theme.of(context);
    return switch (control) {
      OnboardingTextFieldControl(
        :final label,
        :final field,
        :final placeholder,
        :final help,
        :final maxLines,
      ) =>
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 6),
          child: OnboardingTextField(
            label: label,
            initialValue: draft[field] is String ? draft[field] as String : '',
            placeholder: placeholder,
            help: help,
            maxLines: maxLines,
            onChanged: (value) => draft[field] = value,
          ),
        ),
      OnboardingChoiceControl(:final label, :final field, :final options) =>
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 6),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              Text(label, style: theme.textTheme.titleSmall),
              Wrap(
                children: <Widget>[
                  for (final option in options)
                    OnboardingChoiceChip(
                      label: option.label,
                      selected: draft[field] == option.value,
                      onSelected: () {
                        if (field == 'experienceArchetype') {
                          draft.setExperienceArchetype(option.value);
                        } else {
                          draft[field] = option.value;
                        }
                        onNext();
                      },
                    ),
                ],
              ),
            ],
          ),
        ),
      OnboardingToggleControl(
        :final label,
        :final field,
        :final description,
        :final defaultValue,
      ) =>
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 6),
          child: OnboardingToggleRow(
            label: label,
            description: description,
            value: draft[field] is bool ? draft[field] as bool : defaultValue,
            onChanged: (value) => draft[field] = value,
          ),
        ),
      OnboardingInfoControl(:final title, :final description, :final chips) =>
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 6),
          child: OnboardingSection(
            title: title,
            description: description,
            child: Wrap(
              spacing: 8,
              runSpacing: 4,
              children: <Widget>[
                for (final chip in chips) Chip(label: Text(chip)),
              ],
            ),
          ),
        ),
    };
  }
}
