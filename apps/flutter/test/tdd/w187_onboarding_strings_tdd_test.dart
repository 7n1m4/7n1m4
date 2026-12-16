// SPDX-License-Identifier: MIT

// Coverage for OnboardingStrings (W187).
//
// The prod file is only a library declaration plus
// `part 'onboarding_strings.g.dart'`, which defines a single English,
// locale-less class: `const OnboardingStrings()` with a canonical
// `static const instance` and ~726 generated String getters. There is no
// locale parameter, factory, or fallback logic to exercise — every getter
// is a fixed literal. These tests pin sampled exact literals from every
// section so a regeneration typo, swapped getter, or empty string fails
// here, plus the singleton/canonicalization identity the wizard relies on
// (`const strings = OnboardingStrings.instance` in onboarding_flow.dart).

import 'package:anima_control/features/onboarding/onboarding_strings.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('identity and construction', () {
    test('instance is the const canonical object', () {
      expect(identical(OnboardingStrings.instance, const OnboardingStrings()),
          isTrue);
      expect(identical(OnboardingStrings.instance, OnboardingStrings.instance),
          isTrue);
    });

    test('fresh const instances are canonicalized equal', () {
      expect(identical(const OnboardingStrings(), const OnboardingStrings()),
          isTrue);
    });
  });

  group('shell and stepper chrome', () {
    const s = OnboardingStrings.instance;

    test('stepper labels', () {
      expect(s.stepperAriaLabel, 'Onboarding Progress');
      expect(s.stepperPrevStep, 'Previous step');
      expect(s.stepperNextStep, 'Next step');
      expect(s.stepperJumpToStep, 'Jump to any step');
      expect(s.stepperAllSteps, 'All Onboarding Steps ({count})');
      expect(s.stepperStepCount, 'Step {current} of {total}');
    });

    test('shell buttons and brand', () {
      expect(s.shellClose, 'Close');
      expect(s.shellFinish, 'Launch Stage');
      expect(s.shellPrevious, 'Back');
      expect(s.shellNext, 'Continue');
      expect(s.shellSkip, 'Setup Later');
      expect(s.shellBrand, 'Anima Companion Setup');
      expect(s.shellStageReady, 'Stage Ready');
      expect(s.shellCloseSetup, 'Close Setup (Save for Later)');
      expect(
        s.shellPlaceholderNotice,
        'This module configuration is being provisioned. '
        'You can proceed to the next step.',
      );
    });
  });

  group('welcome step', () {
    const s = OnboardingStrings.instance;

    test('hero copy and pills', () {
      expect(s.stepsWelcomeLabel, 'Welcome');
      expect(s.stepsWelcomeSubtitle, 'Private Companion Studio');
      expect(s.stepsWelcomeHeroTitle, 'Welcome to Anima');
      expect(
        s.stepsWelcomeHeroSubtitle,
        "Your companion's stage — set up in minutes, 100% on your machine.",
      );
      expect(s.stepsWelcomePillsWebgpu, 'Local WebGPU Core');
      expect(s.stepsWelcomePillsOffline, '100% Offline & Private');
      expect(s.stepsWelcomePillsSouls, 'Mix & Match Souls + Bodies');
      expect(s.stepsWelcomeActionsQuickStart, 'Quick Start (60s)');
      expect(s.stepsWelcomeActionsGuidedSetup, 'Guided Setup');
      expect(s.stepsWelcomeActionsSetupLater, 'Setup Later');
    });

    test('saved-for-later dialog: desktop and web variants differ', () {
      expect(s.stepsWelcomeDialogSavedTitle, 'Setup Saved for Later');
      expect(
        s.stepsWelcomeDialogSavedDescription,
        'You can reopen your companion setup anytime by clicking the '
        'Anima icon in your macOS menu bar / system tray:',
      );
      expect(s.stepsWelcomeDialogTrayItem, 'Companion Setup & Sign-In (V3)');
      expect(s.stepsWelcomeDialogContinue, 'Continue Setup');
      expect(s.stepsWelcomeDialogCloseToTray, 'Close to Tray');
      expect(s.stepsWelcomeDialogClose, 'Close');
      expect(s.stepsWelcomeDialogDesktopInstruction,
          'right-click the Anima system tray icon and click Companion Wizard.');
      expect(
        s.stepsWelcomeDialogWebInstruction,
        'tap the cog icon in the top-right to open Settings, then go '
        'Guided Tours → Companion Wizard.',
      );
      expect(s.stepsWelcomeDialogWebSettingsPath,
          'Settings → Guided Tours → Companion Wizard');
      // The two return-path instructions are genuinely different copy.
      expect(s.stepsWelcomeDialogDesktopInstruction,
          isNot(s.stepsWelcomeDialogWebInstruction));
    });

    test('companion quote is the full greeting, not a stub', () {
      expect(s.stepsWelcomeCompanionQuote, contains('autonomous digital companion'));
      expect(s.stepsWelcomeCompanionQuote, contains('voice conversation'));
      expect(s.stepsWelcomeCompanionQuote.length, greaterThan(100));
    });
  });

  group('triage (account) step', () {
    const s = OnboardingStrings.instance;

    test('labels and description', () {
      expect(s.stepsTriageLabel, 'Account');
      expect(s.stepsTriageSubtitle, 'Account Sign-In & Architecture');
      expect(s.stepsTriageTitle, 'Account Sign-In & Architecture');
      expect(s.stepsTriageDescription, contains('air-gapped'));
      expect(s.stepsTriageZeroTrustBadge, 'Zero-Trust');
      expect(s.stepsTriageStepBadge,
          'Architecture Triage · Step {current} of {total}');
    });

    test('local option copy, duplicated under two getter names', () {
      expect(s.stepsTriageLocalOptionTitle, 'Local Companion (Air-Gapped)');
      expect(s.stepsTriageLocalTitle, s.stepsTriageLocalOptionTitle);
      expect(s.stepsTriageLocalOptionDescription,
          s.stepsTriageLocalDescription);
      expect(s.stepsTriageLocalOptionDescription, contains('zero cloud telemetry'));
      expect(s.stepsTriageLocalOptionBadge, 'Offline First');
      expect(s.stepsTriageLocalBadge, 'Offline First');
      expect(s.stepsTriageLocalOptionAction, 'Continue Locally');
      expect(s.stepsTriageLocalSelectCta, 'Choose Local Mode');
      expect(s.stepsTriageLocalSelectedCta, 'Selected (Air-Gapped)');
    });

    test('local feature bullets', () {
      expect(s.stepsTriageLocalFeaturesF1, '100% offline on-device storage');
      expect(s.stepsTriageLocalFeaturesF2,
          'Zero cloud telemetry or external network calls');
      expect(s.stepsTriageLocalFeaturesF3, 'Instant startup with local database');
    });
  });

  group('appearance step', () {
    const s = OnboardingStrings.instance;

    test('sections and theme options', () {
      expect(s.stepsAppearanceLabel, 'Appearance');
      expect(s.stepsAppearanceSubtitle, 'Language, Theme & Accent');
      expect(s.stepsAppearanceTitle, 'Language & Appearance');
      expect(s.stepsAppearanceDescription,
          'Set your interface language, visual theme, and signature accent color.');
      expect(s.stepsAppearanceLanguageSectionTitle, 'Display Language');
      expect(s.stepsAppearanceThemeSectionTitle, 'Theme Mode');
      expect(s.stepsAppearanceThemeSectionDark, 'Dark');
      expect(s.stepsAppearanceThemeSectionLight, 'Light');
      expect(s.stepsAppearanceThemeSectionSystem, 'System Synchronized');
      expect(s.stepsAppearanceThemeSectionDarkDesc, 'Deep obsidian tones');
      expect(s.stepsAppearanceThemeSectionLightDesc, 'Bright daylit studio');
      expect(s.stepsAppearanceColorSectionTitle, 'Signature Accent Palette');
      expect(s.stepsAppearanceColorSectionDefaultColor, 'Default Cyan');
      expect(s.stepsAppearanceColorSectionCustom, 'Custom Hex');
      expect(s.stepsAppearanceColorSectionActiveColor, 'Active: {color}');
    });

    test('language names and count template', () {
      expect(s.stepsAppearanceLanguagesEn, 'English');
      expect(s.stepsAppearanceLanguagesJa, 'Japanese');
      expect(s.stepsAppearanceLanguagesZhHans, 'Simplified Chinese');
      expect(s.stepsAppearanceLanguagesZhHant, 'Traditional Chinese');
      expect(s.stepsAppearanceLanguagesKo, 'Korean');
      expect(s.stepsAppearanceLanguagesEs, 'Spanish');
      expect(s.stepsAppearanceLanguagesFr, 'French');
      expect(s.stepsAppearanceLanguagesRu, 'Russian');
      expect(s.stepsAppearanceLanguagesVi, 'Vietnamese');
      expect(s.stepsAppearanceLanguagesId, 'Indonesian');
      expect(s.stepsAppearanceLanguagesTh, 'Thai');
      expect(s.stepsAppearanceLanguageCount, '{count} languages available');
    });

    test('color names including the oddly-cased cyan getter', () {
      expect(s.stepsAppearanceColorsCrimson, 'Crimson');
      expect(s.stepsAppearanceColorsEmerald, 'Emerald');
      expect(s.stepsAppearanceColorsTeal, 'Teal');
      expect(s.stepsAppearanceColorsCyandefault, 'Cyan');
      expect(s.stepsAppearanceColorsIndigo, 'Indigo');
      expect(s.stepsAppearanceColorsRose, 'Rose');
      expect(s.stepsAppearanceResetToSignatureAiriCyan,
          'Reset to signature Anima cyan');
      expect(s.stepsAppearanceNextHint, 'Continue to Experience Archetype');
    });

    test('color group headings agree across the two namings', () {
      expect(s.stepsAppearanceColorSectionGroupsWarm, 'Warm & Fire');
      expect(s.stepsAppearanceColorGroupsWarm, 'Warm & Fire');
      expect(
          s.stepsAppearanceColorSectionGroupsFlora,
          s.stepsAppearanceColorGroupsEarth);
      expect(s.stepsAppearanceColorSectionGroupsOcean,
          s.stepsAppearanceColorGroupsOcean);
      expect(s.stepsAppearanceColorSectionGroupsRoyal,
          s.stepsAppearanceColorGroupsRoyal);
    });
  });

  group('experience step', () {
    const s = OnboardingStrings.instance;

    test('header and archetype titles', () {
      expect(s.stepsExperienceLabel, 'Experience');
      expect(s.stepsExperienceSubtitle, 'Interaction Archetype');
      expect(s.stepsExperienceTitle, 'Interaction Archetypes');
      expect(s.stepsExperienceArchetypesQuietObserverTitle, 'The Quiet Observer');
      expect(s.stepsExperienceArchetypesCasualCompanionTitle,
          'The Casual Companion');
      expect(s.stepsExperienceArchetypesCreativeMuseTitle, 'The Creative Muse');
      expect(s.stepsExperienceArchetypesExecutiveCopilotTitle,
          'The Executive Copilot');
      expect(s.stepsExperienceArchetypesAmbientRoommateTitle,
          'The Ambient Roommate');
      expect(s.stepsExperienceArchetypesSwissArmyTitle,
          'The Swiss Army Companion');
    });

    test('duplicate short-name archetypes mirror the long-name ones', () {
      expect(s.stepsExperienceArchetypesQuietTitle,
          s.stepsExperienceArchetypesQuietObserverTitle);
      expect(s.stepsExperienceArchetypesCasualTitle,
          s.stepsExperienceArchetypesCasualCompanionTitle);
      expect(s.stepsExperienceArchetypesMuseTitle,
          s.stepsExperienceArchetypesCreativeMuseTitle);
      expect(s.stepsExperienceArchetypesCopilotTitle,
          s.stepsExperienceArchetypesExecutiveCopilotTitle);
      expect(s.stepsExperienceArchetypesRoommateTitle,
          s.stepsExperienceArchetypesAmbientRoommateTitle);
      expect(s.stepsExperienceArchetypesSwissarmyTitle,
          s.stepsExperienceArchetypesSwissArmyTitle);
      expect(s.stepsExperienceArchetypesQuietSubtitle,
          'Text, Expressions & Memory');
      expect(s.stepsExperienceArchetypesCasualSubtitle, 'Voice Dialogue & Vision');
    });

    test('advanced module toggle labels', () {
      expect(s.stepsExperienceAdvancedToggle,
          'Advanced: Customize Individual Modules');
      expect(s.stepsExperienceAdvancedModulesHearing,
          'Hearing (Microphone Transcription)');
      expect(s.stepsExperienceAdvancedModulesSpeech,
          'Speech (Neural Voice Synthesis)');
      expect(s.stepsExperienceAdvancedModulesTools,
          'Tools (Web Search & Desktop MCP)');
    });
  });

  group('step labels and subtitles for every wizard step', () {
    const s = OnboardingStrings.instance;

    // The exact pairs step_defs.dart renders in the stepper rail.
    const expected = <String, (String, String)>{
      'welcome': ('Welcome', 'Private Companion Studio'),
      'triage': ('Account', 'Account Sign-In & Architecture'),
      'appearance': ('Appearance', 'Language, Theme & Accent'),
      'experience': ('Experience', 'Interaction Archetype'),
      'profile': ('User Profile', 'Who Are You?'),
      'vessel': ('Physical Vessel', 'Live2D / VRM Avatar Body'),
      'consciousness': ('Consciousness', 'Reasoning Engine (LLM)'),
      'persona': ('Soul & Persona', 'Personality Core'),
      'hearing': ('Hearing', 'Voice Transcription (STT)'),
      'speech': ('Speech', 'Neural Voice Studio (TTS)'),
      'thinking': ('Thinking', 'Pacing & Subconscious Asides'),
      'emotions': ('Emotions', '2-Pass ACT Expression Bridge'),
      'vision': ('Vision', 'Chat Photo & Image Analysis'),
      'screen': ('Screen', 'Desktop Screen Watching'),
      'proactivity': ('Proactivity', 'Daily Schedule & Heartbeats'),
      'artistry': ('Artistry', 'Image Journal (Deprecated)'),
      'memory': ('Memory', 'Cognitive Memory Hierarchy'),
      'tools': ('Tools', 'Automation & Desktop MCP'),
      'finale': ('Stage Finale', 'Pre-Flight Readiness & Launch'),
    };

    final actual = <String, (String, String)>{
      'welcome': (s.stepsWelcomeLabel, s.stepsWelcomeSubtitle),
      'triage': (s.stepsTriageLabel, s.stepsTriageSubtitle),
      'appearance': (s.stepsAppearanceLabel, s.stepsAppearanceSubtitle),
      'experience': (s.stepsExperienceLabel, s.stepsExperienceSubtitle),
      'profile': (s.stepsProfileLabel, s.stepsProfileSubtitle),
      'vessel': (s.stepsVesselLabel, s.stepsVesselSubtitle),
      'consciousness':
          (s.stepsConsciousnessLabel, s.stepsConsciousnessSubtitle),
      'persona': (s.stepsPersonaLabel, s.stepsPersonaSubtitle),
      'hearing': (s.stepsHearingLabel, s.stepsHearingSubtitle),
      'speech': (s.stepsSpeechLabel, s.stepsSpeechSubtitle),
      'thinking': (s.stepsThinkingLabel, s.stepsThinkingSubtitle),
      'emotions': (s.stepsEmotionsLabel, s.stepsEmotionsSubtitle),
      'vision': (s.stepsVisionLabel, s.stepsVisionSubtitle),
      'screen': (s.stepsScreenLabel, s.stepsScreenSubtitle),
      'proactivity': (s.stepsProactivityLabel, s.stepsProactivitySubtitle),
      'artistry': (s.stepsArtistryLabel, s.stepsArtistrySubtitle),
      'memory': (s.stepsMemoryLabel, s.stepsMemorySubtitle),
      'tools': (s.stepsToolsLabel, s.stepsToolsSubtitle),
      'finale': (s.stepsFinaleLabel, s.stepsFinaleSubtitle),
    };

    test('every step label/subtitle matches the stepper contract', () {
      expect(actual, expected);
    });

    test('no step label equals its subtitle (rail would be redundant)', () {
      for (final entry in actual.entries) {
        expect(entry.value.$1, isNot(entry.value.$2),
            reason: '${entry.key} label/subtitle must differ');
        expect(entry.value.$1, isNotEmpty, reason: '${entry.key} label');
        expect(entry.value.$2, isNotEmpty, reason: '${entry.key} subtitle');
      }
    });
  });

  group('capability steps', () {
    const s = OnboardingStrings.instance;

    test('profile, vessel, consciousness, persona headers', () {
      expect(s.stepsProfileTitle, 'Your Identity & Relationship');
      expect(s.stepsProfileUserNameLabel,
          'What should your companion call you?');
      expect(s.stepsVesselTitle, 'Choose a Physical Vessel');
      expect(s.stepsVesselFiltersAll, 'All Avatars');
      expect(s.stepsVesselFiltersInstalled, 'Installed Only');
      expect(s.stepsConsciousnessTitle, 'Consciousness & Reasoning Brain');
      expect(s.stepsConsciousnessTabsCloud, 'Cloud Providers (Recommended)');
      expect(s.stepsConsciousnessTabsLocal, 'Local Engines (Offline & Private)');
      expect(s.stepsPersonaTitle, 'Character Soul & Persona');
      expect(s.stepsPersonaPresetCardsAiri, 'Anima (Default Autonomous Spirit)');
      expect(s.stepsPersonaPresetCardsImport, 'Import Character Card (PNG / JSON)');
      expect(s.stepsPersonaFirstMessagePlaceholder,
          'What will your companion say when the stage boots up?');
    });

    test('hearing, speech, thinking, emotions headers', () {
      expect(s.stepsHearingTitle, 'Hearing & Voice Recognition');
      expect(s.stepsSpeechTitle, 'Speech & Voice Synthesis');
      expect(s.stepsSpeechVoiceCardsKokoro, 'Kokoro TTS (Local WebGPU / WASM)');
      expect(s.stepsSpeechVoiceCardsEdge, 'Edge TTS (Free Cloud)');
      expect(s.stepsSpeechPreviewVoice, 'Listen to Voice Sample');
      expect(s.stepsThinkingTitle, 'Thinking & Conversational Pacing');
      expect(s.stepsThinkingPresetsSnappyTitle, 'Snappy');
      expect(s.stepsThinkingPresetsBalancedTitle, 'Balanced');
      expect(s.stepsThinkingPresetsDeepCotTitle, 'Deep CoT');
      expect(s.stepsThinkingPresetsSnappyDescription,
          contains('200ms responses'));
      expect(s.stepsEmotionsTitle, 'Emotions & The ACT Bridge');
      expect(s.stepsEmotionsPass1Title, 'Pass 1: Expression Extraction');
      expect(s.stepsEmotionsPass2Title, 'Pass 2: Actor Directives');
      expect(s.stepsEmotionsPass1Desc,
          'Normalize model expressions into canonical <|ACT:*|> tokens.');
    });

    test('vision, screen, proactivity, artistry, memory headers', () {
      expect(s.stepsVisionTitle, 'Visual Perception (Chat VLM)');
      expect(s.stepsVisionTabsLocal, 'Local & Offline');
      expect(s.stepsVisionTabsLocalBadge, 'Air-Gapped');
      expect(s.stepsScreenTitle, 'Desktop Screen Watching');
      expect(s.stepsScreenDeliveryModeTitle, 'Notification Delivery Mode');
      expect(s.stepsScreenDeliveryModeVoiceAndBubble,
          'Voice & Bubble (Full Presence)');
      expect(s.stepsProactivityTitle, 'Ambient Routine & Proactivity');
      expect(s.stepsProactivityHeartbeats, 'Autonomous Ambient Heartbeats');
      // Artistry was retired: its copy must still say so, not dangle.
      expect(s.stepsArtistryTitle, 'Artistry is deprecated');
      expect(s.stepsArtistryDescription, 'Image generation has been disabled.');
      expect(s.stepsMemoryTitle, 'The 4 Temporal Memory Quadrants');
      expect(s.stepsMemoryQuadrantsStmmTitle,
          'Short-Term Working Memory (STMM)');
      expect(s.stepsMemoryWindowDays, '{count} days');
    });
  });

  group('tools and finale steps', () {
    const s = OnboardingStrings.instance;

    test('tools step copy and templates', () {
      expect(s.stepsToolsTitle, 'Automation, MCP & External Tools');
      expect(s.stepsToolsWebSearchTitle, 'Live Web Search (DuckDuckGo / Brave)');
      expect(s.stepsToolsDesktopMcpTitle,
          'Model Context Protocol (Desktop Filesystem)');
      expect(s.stepsToolsMotionGenTitle, 'Generative 3D Motion (FlowMDM)');
      expect(s.stepsToolsPreWarmDownloadEngine, 'Pre-warm Download Engine');
      expect(s.stepsToolsPreWarmedCached, 'Pre-warmed & Cached');
      expect(s.stepsToolsDownloadingShardsValue,
          'Downloading shards... {percentage15}%');
      expect(s.stepsToolsFooterToolsEnabled, '{count} tool(s) enabled');
      expect(s.stepsToolsSectionsWebSearch, 'Web Search');
      expect(s.stepsToolsSectionsDesktopMcp, 'Desktop MCP');
      expect(s.stepsToolsSectionsMotionGen, 'Generative Motion');
    });

    test('finale honesty matrix', () {
      expect(s.stepsFinaleTitle, 'Pre-Flight Honesty Matrix');
      expect(s.stepsFinalePillarsAudio, 'Audio Input & Hearing');
      expect(s.stepsFinalePillarsReasoning, 'Consciousness & Reasoning Core');
      expect(s.stepsFinalePillarsSpeech, 'Voice Synthesis Engine');
      expect(s.stepsFinalePillarsAvatar, 'Avatar Vessel & Stage Driver');
      expect(s.stepsFinaleStatusReady, 'Ready');
      expect(s.stepsFinaleStatusConfigured, 'Configured');
      expect(s.stepsFinaleStatusOptional, 'Optional / Skipped');
      expect(s.stepsFinaleStatusActionRequired, 'Action Required');
      expect(s.stepsFinaleGreetingCard, 'Opening Dialogue Preview (Turn 0)');
      expect(s.stepsFinaleLaunchButton, 'Launch Anima Stage');
      expect(s.stepsFinaleLaunching, 'Launching Stage...');
    });
  });

  group('quick start', () {
    const s = OnboardingStrings.instance;

    test('quick-start form labels', () {
      expect(s.quickStartTitle, '60-Second Quick Start');
      expect(s.quickStartSubtitle, 'Express companion setup using zero-config defaults.');
      expect(s.quickStartCompanionName, 'Companion Name');
      expect(s.quickStartVessel, 'Vessel Body');
      expect(s.quickStartBrain, 'Consciousness Brain');
      expect(s.quickStartVoice, 'Voice Profile');
      expect(s.quickStartLaunch, 'Complete Setup & Launch');
    });
  });

  group('template placeholders survive verbatim', () {
    const s = OnboardingStrings.instance;

    // Callers do `{count}`/`{current}` substitution on these strings; a
    // regeneration that drops or renames a placeholder breaks the wizard
    // silently, so pin the placeholder tokens themselves.
    test('count/current/total/color placeholders are present', () {
      final templated = <String, String>{
        'stepperAllSteps': s.stepperAllSteps,
        'stepperStepCount': s.stepperStepCount,
        'stepsTriageStepBadge': s.stepsTriageStepBadge,
        'stepsAppearanceColorSectionActiveColor':
            s.stepsAppearanceColorSectionActiveColor,
        'stepsAppearanceLanguageCount': s.stepsAppearanceLanguageCount,
        'stepsMemoryWindowDays': s.stepsMemoryWindowDays,
        'stepsToolsFooterToolsEnabled': s.stepsToolsFooterToolsEnabled,
        'stepsToolsDownloadingShardsValue': s.stepsToolsDownloadingShardsValue,
      };
      for (final entry in templated.entries) {
        expect(entry.value, contains('{'),
            reason: '${entry.key} must keep its placeholder braces');
        expect(entry.value, contains('}'),
            reason: '${entry.key} must keep its closing brace');
        expect(entry.value, isNotEmpty, reason: entry.key);
      }
      expect(s.stepperAllSteps, contains('{count}'));
      expect(s.stepperStepCount, contains('{current}'));
      expect(s.stepperStepCount, contains('{total}'));
      expect(s.stepsAppearanceColorSectionActiveColor, contains('{color}'));
      expect(s.stepsToolsDownloadingShardsValue, contains('{percentage15}'));
    });
  });

  group('cross-section sanity', () {
    const s = OnboardingStrings.instance;

    test('sampled getters across sections are non-empty and trimmed', () {
      final sampled = <String>[
        s.shellBrand,
        s.stepsWelcomeHeroTitle,
        s.stepsTriageDescription,
        s.stepsAppearanceDescription,
        s.stepsExperienceDescription,
        s.stepsProfileDescription,
        s.stepsVesselDescription,
        s.stepsConsciousnessDescription,
        s.stepsPersonaDescription,
        s.stepsHearingDescription,
        s.stepsSpeechDescription,
        s.stepsThinkingDescription,
        s.stepsEmotionsDescription,
        s.stepsVisionDescription,
        s.stepsScreenDescription,
        s.stepsProactivityDescription,
        s.stepsArtistryDescription,
        s.stepsMemoryDescription,
        s.stepsToolsDescription,
        s.stepsFinaleDescription,
        s.quickStartSubtitle,
      ];
      for (final value in sampled) {
        expect(value, isNotEmpty);
        expect(value, value.trim(), reason: 'no stray whitespace: $value');
      }
    });

    test('repeated reads are stable (pure literal getters)', () {
      expect(s.stepsWelcomeHeroTitle, s.stepsWelcomeHeroTitle);
      expect(const OnboardingStrings().shellFinish, 'Launch Stage');
      expect(const OnboardingStrings().stepsFinaleLaunchButton,
          'Launch Anima Stage');
    });
  });
}
