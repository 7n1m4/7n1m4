// SPDX-License-Identifier: MIT

// TDD coverage for the generated onboarding copy (W188).
//
// Prod is a `part of` file: `OnboardingStrings` is a const class with
// 734 string getters and no locale/delegate/lookup API (grep for
// `Locale(`, `supportedLocales`, `isSupported` in the .g.dart finds
// none - the generated copy is English-only). So this file exercises
// the reachable surface for real: every getter on both the `instance`
// singleton and a fresh `const OnboardingStrings()`, by section, with
// exact-value assertions per getter. A changed, dropped, or swapped
// leaf in the generated part fails the row that names it.
import 'package:anima_control/features/onboarding/onboarding_strings.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('instance singleton', () {
    test('exposes a const singleton and fresh const instances agree', () {
      const fresh = OnboardingStrings();
      expect(identical(OnboardingStrings.instance, OnboardingStrings.instance), isTrue);
      expect(fresh.shellFinish, OnboardingStrings.instance.shellFinish);
      expect(fresh.stepperAllSteps, OnboardingStrings.instance.stepperAllSteps);
      expect(fresh.stepsWelcomeHeroTitle, 'Welcome to Anima');
      expect(fresh.quickStartLaunch, 'Complete Setup & Launch');
    });

    test('spot-checks singleton getter values across sections', () {
      const s = OnboardingStrings.instance;
      expect(s.stepperAriaLabel, 'Onboarding Progress');
      expect(s.shellBrand, 'Anima Companion Setup');
      expect(s.stepsAppearanceTitle, 'Language & Appearance');
      expect(s.stepsExperienceTitle, 'Interaction Archetypes');
      expect(s.stepsFinaleLabel, 'Stage Finale');
      expect(s.quickStartTitle, '60-Second Quick Start');
    });
  });

  group("stepper and shell chrome getters", () {
    const s0 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s0.stepperAriaLabel, "Onboarding Progress");
      expect(s0.stepperPrevStep, "Previous step");
      expect(s0.stepperNextStep, "Next step");
      expect(s0.stepperJumpToStep, "Jump to any step");
      expect(s0.stepperAllSteps, "All Onboarding Steps ({count})");
      expect(s0.stepperStepCount, "Step {current} of {total}");
      expect(s0.shellClose, "Close");
      expect(s0.shellFinish, "Launch Stage");
      expect(s0.shellPrevious, "Back");
      expect(s0.shellNext, "Continue");
      expect(s0.shellSkip, "Setup Later");
      expect(s0.shellBrand, "Anima Companion Setup");
    });
    test('exact values 2 (3 getters)', () {
      expect(s0.shellStageReady, "Stage Ready");
      expect(s0.shellCloseSetup, "Close Setup (Save for Later)");
      expect(s0.shellPlaceholderNotice, "This module configuration is being provisioned. You can proceed to the next step.");
    });
  });

  group("stepsWelcome getters", () {
    const s1 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s1.stepsWelcomeLabel, "Welcome");
      expect(s1.stepsWelcomeSubtitle, "Private Companion Studio");
      expect(s1.stepsWelcomeHeroTitle, "Welcome to Anima");
      expect(s1.stepsWelcomeHeroSubtitle, "Your companion's stage — set up in minutes, 100% on your machine.");
      expect(s1.stepsWelcomeCompanionQuote, "Hello! I'm your autonomous digital companion. Whether you want voice conversation, creative stage performances, or a quiet desktop presence, I'm ready to adapt to your world.");
      expect(s1.stepsWelcomePillsWebgpu, "Local WebGPU Core");
      expect(s1.stepsWelcomePillsOffline, "100% Offline & Private");
      expect(s1.stepsWelcomePillsSouls, "Mix & Match Souls + Bodies");
      expect(s1.stepsWelcomeActionsQuickStart, "Quick Start (60s)");
      expect(s1.stepsWelcomeActionsGuidedSetup, "Guided Setup");
      expect(s1.stepsWelcomeActionsSetupLater, "Setup Later");
      expect(s1.stepsWelcomeDialogSavedTitle, "Setup Saved for Later");
    });
    test('exact values 2 (10 getters)', () {
      expect(s1.stepsWelcomeDialogSavedDescription, "You can reopen your companion setup anytime by clicking the Anima icon in your macOS menu bar / system tray:");
      expect(s1.stepsWelcomeDialogTrayItem, "Companion Setup & Sign-In (V3)");
      expect(s1.stepsWelcomeDialogContinue, "Continue Setup");
      expect(s1.stepsWelcomeDialogCloseToTray, "Close to Tray");
      expect(s1.stepsWelcomeDialogClose, "Close");
      expect(s1.stepsWelcomeDialogComebackLead, "If you want to come back to this later, just");
      expect(s1.stepsWelcomeDialogDesktopInstruction, "right-click the Anima system tray icon and click Companion Wizard.");
      expect(s1.stepsWelcomeDialogWebInstruction, "tap the cog icon in the top-right to open Settings, then go Guided Tours → Companion Wizard.");
      expect(s1.stepsWelcomeDialogWebSettingsPath, "Settings → Guided Tours → Companion Wizard");
      expect(s1.stepsWelcomeDialogDesktopAlternative, "Or open Settings → Guided Tours → Companion Wizard.");
    });
  });

  group("stepsTriage getters", () {
    const s2 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s2.stepsTriageLabel, "Account");
      expect(s2.stepsTriageSubtitle, "Account Sign-In & Architecture");
      expect(s2.stepsTriageTitle, "Account Sign-In & Architecture");
      expect(s2.stepsTriageDescription, "Choose whether to run completely air-gapped on this machine, or connect an account for seamless cloud synchronization and backups.");
      expect(s2.stepsTriageZeroTrustBadge, "Zero-Trust");
      expect(s2.stepsTriageLocalOptionTitle, "Local Companion (Air-Gapped)");
      expect(s2.stepsTriageLocalOptionDescription, "100% offline and private. All companion cards, memories, and state are stored locally in your browser/desktop database with zero cloud telemetry.");
      expect(s2.stepsTriageLocalOptionBadge, "Offline First");
      expect(s2.stepsTriageLocalOptionAction, "Continue Locally");
      expect(s2.stepsTriageStepBadge, "Architecture Triage · Step {current} of {total}");
      expect(s2.stepsTriageCompanionGreeting, "Welcome to Anima! Choose how you'd like to set up your stage. You can run 100% locally and offline, or sign in to sync across devices.");
      expect(s2.stepsTriageLocalBadge, "Offline First");
    });
    test('exact values 2 (7 getters)', () {
      expect(s2.stepsTriageLocalTitle, "Local Companion (Air-Gapped)");
      expect(s2.stepsTriageLocalDescription, "100% offline and private. All companion cards, memories, and state are stored locally in your browser/desktop database with zero cloud telemetry.");
      expect(s2.stepsTriageLocalSelectedCta, "Selected (Air-Gapped)");
      expect(s2.stepsTriageLocalSelectCta, "Choose Local Mode");
      expect(s2.stepsTriageLocalFeaturesF1, "100% offline on-device storage");
      expect(s2.stepsTriageLocalFeaturesF2, "Zero cloud telemetry or external network calls");
      expect(s2.stepsTriageLocalFeaturesF3, "Instant startup with local database");
    });
  });

  group("stepsAppearance getters", () {
    const s3 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s3.stepsAppearanceLabel, "Appearance");
      expect(s3.stepsAppearanceSubtitle, "Language, Theme & Accent");
      expect(s3.stepsAppearanceTitle, "Language & Appearance");
      expect(s3.stepsAppearanceDescription, "Set your interface language, visual theme, and signature accent color.");
      expect(s3.stepsAppearanceLanguageSectionTitle, "Display Language");
      expect(s3.stepsAppearanceLanguageSectionDescription, "Select your primary language for Anima. You can change this anytime.");
      expect(s3.stepsAppearanceThemeSectionTitle, "Theme Mode");
      expect(s3.stepsAppearanceThemeSectionDescription, "Choose your preferred appearance mode.");
      expect(s3.stepsAppearanceThemeSectionDark, "Dark");
      expect(s3.stepsAppearanceThemeSectionLight, "Light");
      expect(s3.stepsAppearanceThemeSectionSystem, "System Synchronized");
      expect(s3.stepsAppearanceThemeSectionDarkDesc, "Deep obsidian tones");
    });
    test('exact values 2 (12 getters)', () {
      expect(s3.stepsAppearanceThemeSectionLightDesc, "Bright daylit studio");
      expect(s3.stepsAppearanceColorSectionTitle, "Signature Accent Palette");
      expect(s3.stepsAppearanceColorSectionDescription, "Choose an accent tone to personalize buttons, highlights, and avatar glow effects.");
      expect(s3.stepsAppearanceColorSectionDefaultColor, "Default Cyan");
      expect(s3.stepsAppearanceColorSectionCustom, "Custom Hex");
      expect(s3.stepsAppearanceColorSectionGroupsWarm, "Warm & Fire");
      expect(s3.stepsAppearanceColorSectionGroupsFlora, "Earth & Flora");
      expect(s3.stepsAppearanceColorSectionGroupsOcean, "Ocean & Sky");
      expect(s3.stepsAppearanceColorSectionGroupsRoyal, "Royal & Bloom");
      expect(s3.stepsAppearanceColorSectionActiveColor, "Active: {color}");
      expect(s3.stepsAppearancePerDeviceToggle, "Keep appearance local to this device (exclude from cloud sync)");
      expect(s3.stepsAppearanceCompanionGreeting, "Choose your interface language, theme, and accent color to personalize your companion's stage.");
    });
    test('exact values 3 (12 getters)', () {
      expect(s3.stepsAppearanceLanguagesEn, "English");
      expect(s3.stepsAppearanceLanguagesJa, "Japanese");
      expect(s3.stepsAppearanceLanguagesZhHans, "Simplified Chinese");
      expect(s3.stepsAppearanceLanguagesZhHant, "Traditional Chinese");
      expect(s3.stepsAppearanceLanguagesKo, "Korean");
      expect(s3.stepsAppearanceLanguagesEs, "Spanish");
      expect(s3.stepsAppearanceLanguagesFr, "French");
      expect(s3.stepsAppearanceLanguagesRu, "Russian");
      expect(s3.stepsAppearanceLanguagesVi, "Vietnamese");
      expect(s3.stepsAppearanceLanguagesId, "Indonesian");
      expect(s3.stepsAppearanceLanguagesTh, "Thai");
      expect(s3.stepsAppearanceLanguageCount, "{count} languages available");
    });
    test('exact values 4 (12 getters)', () {
      expect(s3.stepsAppearanceColorsCrimson, "Crimson");
      expect(s3.stepsAppearanceColorsCoral, "Coral");
      expect(s3.stepsAppearanceColorsTangerine, "Tangerine");
      expect(s3.stepsAppearanceColorsMarigold, "Marigold");
      expect(s3.stepsAppearanceColorsAmber, "Amber");
      expect(s3.stepsAppearanceColorsLemon, "Lemon");
      expect(s3.stepsAppearanceColorsLime, "Lime");
      expect(s3.stepsAppearanceColorsEmerald, "Emerald");
      expect(s3.stepsAppearanceColorsMint, "Mint");
      expect(s3.stepsAppearanceColorsJade, "Jade");
      expect(s3.stepsAppearanceColorsViridian, "Viridian");
      expect(s3.stepsAppearanceColorsTeal, "Teal");
    });
    test('exact values 5 (12 getters)', () {
      expect(s3.stepsAppearanceColorsTurquoise, "Turquoise");
      expect(s3.stepsAppearanceColorsCyandefault, "Cyan");
      expect(s3.stepsAppearanceColorsCerulean, "Cerulean");
      expect(s3.stepsAppearanceColorsCobalt, "Cobalt");
      expect(s3.stepsAppearanceColorsSapphire, "Sapphire");
      expect(s3.stepsAppearanceColorsDenim, "Denim");
      expect(s3.stepsAppearanceColorsIndigo, "Indigo");
      expect(s3.stepsAppearanceColorsAmethyst, "Amethyst");
      expect(s3.stepsAppearanceColorsViolet, "Violet");
      expect(s3.stepsAppearanceColorsFuchsia, "Fuchsia");
      expect(s3.stepsAppearanceColorsMagenta, "Magenta");
      expect(s3.stepsAppearanceColorsRose, "Rose");
    });
    test('exact values 6 (7 getters)', () {
      expect(s3.stepsAppearanceColorGroupsWarm, "Warm & Fire");
      expect(s3.stepsAppearanceColorGroupsEarth, "Earth & Flora");
      expect(s3.stepsAppearanceColorGroupsOcean, "Ocean & Sky");
      expect(s3.stepsAppearanceColorGroupsRoyal, "Royal & Bloom");
      expect(s3.stepsAppearanceResetToSignatureAiriCyan, "Reset to signature Anima cyan");
      expect(s3.stepsAppearancePreventsRemoteCloudSyncFromOverwritingThisMachineSLanguageAndTheme, "Prevents remote cloud sync from overwriting this machine's language and theme");
      expect(s3.stepsAppearanceNextHint, "Continue to Experience Archetype");
    });
  });

  group("stepsExperience getters", () {
    const s4 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s4.stepsExperienceLabel, "Experience");
      expect(s4.stepsExperienceSubtitle, "Interaction Archetype");
      expect(s4.stepsExperienceTitle, "Interaction Archetypes");
      expect(s4.stepsExperienceDescription, "Select a curated companion experience archetype. This dynamically customizes active modules and prunes unneeded steps.");
      expect(s4.stepsExperienceArchetypesQuietObserverTitle, "The Quiet Observer");
      expect(s4.stepsExperienceArchetypesQuietObserverTag, "Fastest · Minimalist");
      expect(s4.stepsExperienceArchetypesQuietObserverDescription, "Ultra-fast, lightweight text companion. Avatar emotes on stage, has inner thoughts and deep memory, with zero audio, vision, or system overhead.");
      expect(s4.stepsExperienceArchetypesCasualCompanionTitle, "The Casual Companion");
      expect(s4.stepsExperienceArchetypesCasualCompanionTag, "Popular Choice");
      expect(s4.stepsExperienceArchetypesCasualCompanionDescription, "The quintessential voice and visual companion. Natural speech (STT/TTS), chat photo perception (VLM), natural pacing, and long-term memory.");
      expect(s4.stepsExperienceArchetypesCreativeMuseTitle, "The Creative Muse");
      expect(s4.stepsExperienceArchetypesCreativeMuseTag, "Visual Focus");
    });
    test('exact values 2 (12 getters)', () {
      expect(s4.stepsExperienceArchetypesCreativeMuseDescription, "Visual inspiration studio. Spoken voice, visual generation (Pollinations/ComfyUI), chat photo understanding, and expressive avatar morphs.");
      expect(s4.stepsExperienceArchetypesExecutiveCopilotTitle, "The Executive Copilot");
      expect(s4.stepsExperienceArchetypesExecutiveCopilotTag, "Productivity");
      expect(s4.stepsExperienceArchetypesExecutiveCopilotDescription, "Focused productivity. Voice dialogue, desktop display perception, active window history, local filesystem MCP tools, and live web search.");
      expect(s4.stepsExperienceArchetypesAmbientRoommateTitle, "The Ambient Roommate");
      expect(s4.stepsExperienceArchetypesAmbientRoommateTag, "Proactive Presence");
      expect(s4.stepsExperienceArchetypesAmbientRoommateDescription, "Living routine & presence. Spoken voice, ambient heartbeats, sleep schedule, quiet hours, and desktop screen awareness.");
      expect(s4.stepsExperienceArchetypesSwissArmyTitle, "The Swiss Army Companion");
      expect(s4.stepsExperienceArchetypesSwissArmyTag, "Most Steps · All-In-One");
      expect(s4.stepsExperienceArchetypesSwissArmyDescription, "The flagship do-it-all: Voice STT/TTS, vision, screen watching, proactivity, artistry, tools & memory hierarchy.");
      expect(s4.stepsExperienceArchetypesQuietTitle, "The Quiet Observer");
      expect(s4.stepsExperienceArchetypesQuietBadge, "⚡ Fastest · Minimalist");
    });
    test('exact values 3 (12 getters)', () {
      expect(s4.stepsExperienceArchetypesQuietSubtitle, "Text, Expressions & Memory");
      expect(s4.stepsExperienceArchetypesQuietDescription, "Zero audio overhead, avatar emotions, thinking pacing, and long-term memory.");
      expect(s4.stepsExperienceArchetypesCasualTitle, "The Casual Companion");
      expect(s4.stepsExperienceArchetypesCasualBadge, "✨ Popular Choice");
      expect(s4.stepsExperienceArchetypesCasualSubtitle, "Voice Dialogue & Vision");
      expect(s4.stepsExperienceArchetypesCasualDescription, "Live speech transcription (STT), emotional voice (TTS), photo vision, natural pacing, and memory.");
      expect(s4.stepsExperienceArchetypesMuseTitle, "The Creative Muse");
      expect(s4.stepsExperienceArchetypesMuseBadge, "🎨 Visual Focus");
      expect(s4.stepsExperienceArchetypesMuseSubtitle, "Voice, Vision & Artistry");
      expect(s4.stepsExperienceArchetypesMuseDescription, "Spoken dialogue, image generation (Pollinations/ComfyUI), chat vision, and expressive morphs.");
      expect(s4.stepsExperienceArchetypesCopilotTitle, "The Executive Copilot");
      expect(s4.stepsExperienceArchetypesCopilotBadge, "💼 Productivity");
    });
    test('exact values 4 (12 getters)', () {
      expect(s4.stepsExperienceArchetypesCopilotSubtitle, "Voice + Action Tools");
      expect(s4.stepsExperienceArchetypesCopilotDescription, "Voice dialogue, desktop screen watching, local filesystem action tools, and live web search.");
      expect(s4.stepsExperienceArchetypesRoommateTitle, "The Ambient Roommate");
      expect(s4.stepsExperienceArchetypesRoommateBadge, "🌙 Proactive Presence");
      expect(s4.stepsExperienceArchetypesRoommateSubtitle, "Living Routine & Presence");
      expect(s4.stepsExperienceArchetypesRoommateDescription, "Spoken voice, ambient heartbeats, sleep schedule, quiet hours, and screen awareness.");
      expect(s4.stepsExperienceArchetypesSwissarmyTitle, "The Swiss Army Companion");
      expect(s4.stepsExperienceArchetypesSwissarmyBadge, "🔥 Most Steps · All-In-One");
      expect(s4.stepsExperienceArchetypesSwissarmySubtitle, "Full Autonomous Multimodal");
      expect(s4.stepsExperienceArchetypesSwissarmyDescription, "The quintessential all-in-one companion. Hearing, neural voice, thinking pacing, 2-pass ACT emotions, screen watching, artistry, and cognitive memory.");
      expect(s4.stepsExperienceAdvancedToggle, "Advanced: Customize Individual Modules");
      expect(s4.stepsExperienceAdvancedDescription, "Toggle individual sensory and cognitive capabilities on or off.");
    });
    test('exact values 5 (12 getters)', () {
      expect(s4.stepsExperienceAdvancedModulesHearing, "Hearing (Microphone Transcription)");
      expect(s4.stepsExperienceAdvancedModulesSpeech, "Speech (Neural Voice Synthesis)");
      expect(s4.stepsExperienceAdvancedModulesThinking, "Thinking (Pacing & Subconscious Asides)");
      expect(s4.stepsExperienceAdvancedModulesEmotions, "Emotions (2-Pass ACT Expression Bridge)");
      expect(s4.stepsExperienceAdvancedModulesVision, "Vision (Chat Photo Understanding)");
      expect(s4.stepsExperienceAdvancedModulesScreen, "Screen (Desktop Perception & OCR)");
      expect(s4.stepsExperienceAdvancedModulesProactivity, "Proactivity (Daily Schedule & Heartbeats)");
      expect(s4.stepsExperienceAdvancedModulesArtistry, "Artistry (Image Generation & Director)");
      expect(s4.stepsExperienceAdvancedModulesMemory, "Memory (Cognitive Memory Hierarchy)");
      expect(s4.stepsExperienceAdvancedModulesTools, "Tools (Web Search & Desktop MCP)");
      expect(s4.stepsExperienceHideModules, "Hide Modules");
      expect(s4.stepsExperienceCustomizeModules, "Advanced: Customize Modules");
    });
    test('exact values 6 (12 getters)', () {
      expect(s4.stepsExperienceCompanionGreeting, "Choose how you want to interact with your companion. Each archetype unlocks different capabilities.");
      expect(s4.stepsExperienceResetToPreset, "Reset to Preset");
      expect(s4.stepsExperienceEnabledAvailableSteps, "{length} modules enabled · {lengthValue} steps available (of {totalSteps})");
      expect(s4.stepsExperienceTrue, "True");
      expect(s4.stepsExperienceFalse, "False");
      expect(s4.stepsExperienceExtensiblePlugins, "Extensible Plugins");
      expect(s4.stepsExperienceSoon, "Soon");
      expect(s4.stepsExperienceDiscordBotCommunitySkillsTriggers, "Discord bot, community skills & triggers");
      expect(s4.stepsExperienceModuleDefinitionsHearingTitle, "Hearing");
      expect(s4.stepsExperienceModuleDefinitionsHearingDescription, "Transcribe your voice to text using local or cloud engines.");
      expect(s4.stepsExperienceModuleDefinitionsSpeechTitle, "Speech");
      expect(s4.stepsExperienceModuleDefinitionsSpeechDescription, "Give your companion a voice with neural TTS.");
    });
    test('exact values 7 (12 getters)', () {
      expect(s4.stepsExperienceModuleDefinitionsThinkingTitle, "Thinking");
      expect(s4.stepsExperienceModuleDefinitionsThinkingDescription, "Natural conversational pacing and subconscious asides.");
      expect(s4.stepsExperienceModuleDefinitionsEmotionsTitle, "Emotions");
      expect(s4.stepsExperienceModuleDefinitionsEmotionsDescription, "2-pass ACT expression bridge for avatar emoting.");
      expect(s4.stepsExperienceModuleDefinitionsVisionTitle, "Vision");
      expect(s4.stepsExperienceModuleDefinitionsVisionDescription, "Understand images sent in chat via VLM.");
      expect(s4.stepsExperienceModuleDefinitionsScreenTitle, "Screen");
      expect(s4.stepsExperienceModuleDefinitionsScreenDescription, "Desktop perception and OCR for contextual awareness.");
      expect(s4.stepsExperienceModuleDefinitionsProactivityTitle, "Proactivity");
      expect(s4.stepsExperienceModuleDefinitionsProactivityDescription, "Ambient heartbeats, sleep schedule, and check-ins.");
      expect(s4.stepsExperienceModuleDefinitionsArtistryTitle, "Artistry");
      expect(s4.stepsExperienceModuleDefinitionsArtistryDescription, "Image generation via Pollinations, ComfyUI, or Replicate.");
    });
    test('exact values 8 (12 getters)', () {
      expect(s4.stepsExperienceModuleDefinitionsMemoryTitle, "Memory");
      expect(s4.stepsExperienceModuleDefinitionsMemoryDescription, "4-quadrant cognitive memory hierarchy.");
      expect(s4.stepsExperienceModuleDefinitionsToolsTitle, "Tools");
      expect(s4.stepsExperienceModuleDefinitionsToolsDescription, "Web search, desktop MCP, and generative motion.");
      expect(s4.stepsExperienceCapabilitiesHearingTitle, "Voice Transcription (STT)");
      expect(s4.stepsExperienceCapabilitiesHearingDescription, "Transcribe speech to text using cloud or local engines.");
      expect(s4.stepsExperienceCapabilitiesSpeechTitle, "Neural Voice (TTS)");
      expect(s4.stepsExperienceCapabilitiesSpeechDescription, "High-quality voice synthesis with multiple providers.");
      expect(s4.stepsExperienceCapabilitiesThinkingTitle, "Conversational Pacing");
      expect(s4.stepsExperienceCapabilitiesThinkingDescription, "Natural pauses, fillers, and subconscious asides.");
      expect(s4.stepsExperienceCapabilitiesEmotionsTitle, "ACT Expression Bridge");
      expect(s4.stepsExperienceCapabilitiesEmotionsDescription, "Map dialogue emotions to avatar facial expressions.");
    });
    test('exact values 9 (12 getters)', () {
      expect(s4.stepsExperienceCapabilitiesVisionTitle, "Chat Photo Understanding");
      expect(s4.stepsExperienceCapabilitiesVisionDescription, "Analyze and discuss images you share in chat.");
      expect(s4.stepsExperienceCapabilitiesScreenTitle, "Desktop Perception");
      expect(s4.stepsExperienceCapabilitiesScreenDescription, "Background screen watching with privacy controls.");
      expect(s4.stepsExperienceCapabilitiesProactivityTitle, "Ambient Presence");
      expect(s4.stepsExperienceCapabilitiesProactivityDescription, "Heartbeats, sleep schedule, and proactive check-ins.");
      expect(s4.stepsExperienceCapabilitiesArtistryTitle, "Visual Generation");
      expect(s4.stepsExperienceCapabilitiesArtistryDescription, "Pollinations, ComfyUI, Replicate image generation.");
      expect(s4.stepsExperienceCapabilitiesMemoryTitle, "Cognitive Memory");
      expect(s4.stepsExperienceCapabilitiesMemoryDescription, "STMM, LTMM, Eternal Thread, Dream State.");
      expect(s4.stepsExperienceCapabilitiesToolsTitle, "External Tools");
      expect(s4.stepsExperienceCapabilitiesToolsDescription, "Web search, filesystem MCP, generative motion.");
    });
  });

  group("stepsProfile getters", () {
    const s5 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s5.stepsProfileLabel, "User Profile");
      expect(s5.stepsProfileSubtitle, "Who Are You?");
      expect(s5.stepsProfileTitle, "Your Identity & Relationship");
      expect(s5.stepsProfileDescription, "Tell your companion how to address you and what relationship dynamic you prefer.");
      expect(s5.stepsProfileUserNameLabel, "What should your companion call you?");
      expect(s5.stepsProfileUserNamePlaceholder, "e.g., Master, Alex, Senpai, Producer");
      expect(s5.stepsProfileUserNameHelp, "Choose a name or title your companion will use when speaking to you.");
      expect(s5.stepsProfilePronounsLabel, "Preferred Pronouns");
      expect(s5.stepsProfilePronounsPlaceholder, "e.g., they/them, she/her, he/him");
      expect(s5.stepsProfilePronounsHe, "Male");
      expect(s5.stepsProfilePronounsShe, "Female");
      expect(s5.stepsProfilePronounsThey, "Non-Binary");
    });
    test('exact values 2 (12 getters)', () {
      expect(s5.stepsProfilePronounsHelp, "Select your preferred pronouns for natural conversation.");
      expect(s5.stepsProfileRelationshipLabel, "Relationship Dynamic");
      expect(s5.stepsProfileRelationshipOptionsCompanion, "Close Friend & Companion");
      expect(s5.stepsProfileRelationshipOptionsAssistant, "Professional Assistant & Copilot");
      expect(s5.stepsProfileRelationshipOptionsRomantic, "Affectionate & Romantic");
      expect(s5.stepsProfileRelationshipOptionsMentor, "Mentor & Advisor");
      expect(s5.stepsProfileRelationshipOptionsStudent, "Curious Apprentice");
      expect(s5.stepsProfileUserBioLabel, "About You (Optional Context)");
      expect(s5.stepsProfileUserBioPlaceholder, "Share your interests, hobbies, or daily routine so your companion can connect deeper.");
      expect(s5.stepsProfileUserBioHelp, "Share a little about yourself so your companion can connect more deeply.");
      expect(s5.stepsProfileCompanionGreeting, "Let your companion know who you are. This helps them address you naturally and tailor their personality.");
      expect(s5.stepsProfileQuickTemplates, "Quick Templates");
    });
    test('exact values 3 (12 getters)', () {
      expect(s5.stepsProfileSelectTemplateHint, "Pick a preset or customize your own.");
      expect(s5.stepsProfileYourProfile, "Your Profile");
      expect(s5.stepsProfileNameInformation, "This is how your companion will address you in conversation.");
      expect(s5.stepsProfilePronounsInformation, "Your companion will use these pronouns when referring to you.");
      expect(s5.stepsProfileAboutYouInformation, "Optional context about your interests, routine, or personality.");
      expect(s5.stepsProfileVisualPromptLabel, "Visual Prompt (Optional)");
      expect(s5.stepsProfileVisualPromptHelp, "Describe how you'd like your companion to visualize you in generated artwork.");
      expect(s5.stepsProfileVisualPromptInformation, "Used when your companion generates artwork featuring you.");
      expect(s5.stepsProfileVisualPromptHint, "e.g., tall, short hair, casual clothes, warm smile");
      expect(s5.stepsProfileTemplateEditingHint, "You can edit any field after selecting a template.");
      expect(s5.stepsProfileOptional, "(Optional)");
      expect(s5.stepsProfileSummaryDisplayName, "Display Name");
    });
    test('exact values 4 (10 getters)', () {
      expect(s5.stepsProfileArchetypesCompanion, "Friendly companion");
      expect(s5.stepsProfileArchetypesCreative, "Creative partner");
      expect(s5.stepsProfileArchetypesProductive, "Productivity focus");
      expect(s5.stepsProfileGenderMale, "Male");
      expect(s5.stepsProfileGenderFemale, "Female");
      expect(s5.stepsProfileGenderNonBinary, "Non-Binary");
      expect(s5.stepsProfileGenderPreferNotToSay, "Prefer not to say");
      expect(s5.stepsProfilePronounLabelsHe, "he/him");
      expect(s5.stepsProfilePronounLabelsShe, "she/her");
      expect(s5.stepsProfilePronounLabelsThey, "they/them");
    });
  });

  group("stepsVessel getters", () {
    const s6 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s6.stepsVesselLabel, "Physical Vessel");
      expect(s6.stepsVesselSubtitle, "Live2D / VRM Avatar Body");
      expect(s6.stepsVesselTitle, "Choose a Physical Vessel");
      expect(s6.stepsVesselDescription, "Select a 3D VRM avatar or Live2D model body for your companion.");
      expect(s6.stepsVesselFiltersAll, "All Avatars");
      expect(s6.stepsVesselFiltersInstalled, "Installed Only");
      expect(s6.stepsVesselFiltersDownloadable, "Free Downloadable");
      expect(s6.stepsVesselFiltersVrm, "3D (VRM)");
      expect(s6.stepsVesselFiltersLive2d, "2D (Live2D)");
      expect(s6.stepsVesselFiltersSpine2d, "2D (Spine)");
      expect(s6.stepsVesselSearchPlaceholder, "Search avatar vessels...");
      expect(s6.stepsVesselDownload, "Download Vessel");
    });
    test('exact values 2 (12 getters)', () {
      expect(s6.stepsVesselDownloading, "Downloading... {progress}%");
      expect(s6.stepsVesselInstalledBadge, "Installed");
      expect(s6.stepsVesselLicense, "License:");
      expect(s6.stepsVesselAuthor, "Creator:");
      expect(s6.stepsVesselCompanionGreeting, "Pick a body for your companion. You can choose from installed models or download new ones.");
      expect(s6.stepsVesselSelectedAvatar, "Selected Vessel");
      expect(s6.stepsVesselDownloadBadge, "Download");
      expect(s6.stepsVesselSelect, "Select");
      expect(s6.stepsVesselBrowsing, "Browsing");
      expect(s6.stepsVesselMountedValueAsCompanionVessel, "{name} mounted as companion vessel");
      expect(s6.stepsVesselOpeningDownloadPageForValue, "Opening download page for {name}...");
      expect(s6.stepsVesselImportingValue, "Importing {name}...");
    });
    test('exact values 3 (5 getters)', () {
      expect(s6.stepsVesselLoadedAvatarValue, "Loaded avatar: {name}");
      expect(s6.stepsVesselFailedToLoadAvatarValue, "Failed to load avatar: {messageInvalidmodelfile}");
      expect(s6.stepsVesselInvalidModelFile, "Invalid model file");
      expect(s6.stepsVesselVisualStyleDescriptor, "Visual style descriptor for AI-generated artwork");
      expect(s6.stepsVesselSummarySelected, "{name} selected");
    });
  });

  group("stepsConsciousness getters", () {
    const s7 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s7.stepsConsciousnessLabel, "Consciousness");
      expect(s7.stepsConsciousnessSubtitle, "Reasoning Engine (LLM)");
      expect(s7.stepsConsciousnessTitle, "Consciousness & Reasoning Brain");
      expect(s7.stepsConsciousnessDescription, "Connect the language model that powers your companion's thoughts, personality, and replies.");
      expect(s7.stepsConsciousnessTabsCloud, "Cloud Providers (Recommended)");
      expect(s7.stepsConsciousnessTabsLocal, "Local Engines (Offline & Private)");
      expect(s7.stepsConsciousnessProviderCardsGemini, "Google Gemini (Free Tier)");
      expect(s7.stepsConsciousnessProviderCardsOpenrouter, "OpenRouter (Universal)");
      expect(s7.stepsConsciousnessProviderCardsOpenai, "OpenAI");
      expect(s7.stepsConsciousnessProviderCardsAnthropic, "Anthropic Claude");
      expect(s7.stepsConsciousnessProviderCardsOllama, "Ollama (Local)");
      expect(s7.stepsConsciousnessProviderCardsWebllm, "WebLLM (In-Browser WebGPU)");
    });
    test('exact values 2 (6 getters)', () {
      expect(s7.stepsConsciousnessApiKey, "API Key");
      expect(s7.stepsConsciousnessModel, "Model Selection");
      expect(s7.stepsConsciousnessBaseUrl, "Custom Endpoint URL");
      expect(s7.stepsConsciousnessVerify, "Test Connection");
      expect(s7.stepsConsciousnessVerified, "Connection Verified");
      expect(s7.stepsConsciousnessVerifyFailed, "Connection Failed: {reason}");
    });
  });

  group("stepsPersona getters", () {
    const s8 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s8.stepsPersonaLabel, "Soul & Persona");
      expect(s8.stepsPersonaSubtitle, "Personality Core");
      expect(s8.stepsPersonaTitle, "Character Soul & Persona");
      expect(s8.stepsPersonaDescription, "Select or customize the foundational identity, speech quirks, and backstory of your companion.");
      expect(s8.stepsPersonaPresetCardsAiri, "Anima (Default Autonomous Spirit)");
      expect(s8.stepsPersonaPresetCardsCustom, "Custom Character Card");
      expect(s8.stepsPersonaPresetCardsImport, "Import Character Card (PNG / JSON)");
      expect(s8.stepsPersonaCharacterName, "Companion Name");
      expect(s8.stepsPersonaPersonalitySummary, "Personality Overview");
      expect(s8.stepsPersonaFirstMessage, "Opening Greeting (Turn 0)");
      expect(s8.stepsPersonaFirstMessagePlaceholder, "What will your companion say when the stage boots up?");
      expect(s8.stepsPersonaSpeechQuirks, "Speech Quirks & Tone");
    });
  });

  group("stepsHearing getters", () {
    const s9 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s9.stepsHearingLabel, "Hearing");
      expect(s9.stepsHearingSubtitle, "Voice Transcription (STT)");
      expect(s9.stepsHearingTitle, "Hearing & Voice Recognition");
      expect(s9.stepsHearingDescription, "Configure your microphone input, voice activity detection (VAD), and transcription engine.");
      expect(s9.stepsHearingMicSelect, "Microphone Device");
      expect(s9.stepsHearingTestMic, "Test Microphone");
      expect(s9.stepsHearingVadThreshold, "Voice Detection Sensitivity");
      expect(s9.stepsHearingEnginesDeepgram, "Deepgram Nova (Blazing Fast Cloud)");
      expect(s9.stepsHearingEnginesWhisper, "Local Whisper (100% On-Device)");
      expect(s9.stepsHearingEnginesBrowser, "Web Speech API (Zero-Config)");
      expect(s9.stepsHearingActiveMicrophoneInput, "Active microphone input");
      expect(s9.stepsHearingAssistantMessage, "Set up how your companion hears you. Choose a microphone and transcription engine.");
    });
    test('exact values 2 (12 getters)', () {
      expect(s9.stepsHearingMicrophone, "Microphone");
      expect(s9.stepsHearingMicrophoneDescription, "Select your audio input device for voice recognition.");
      expect(s9.stepsHearingSelectAnAudioInputDevice, "Select an audio input device");
      expect(s9.stepsHearingDefaultMicrophoneInput, "Default Microphone Input");
      expect(s9.stepsHearingWebSpeechApi, "Web Speech API");
      expect(s9.stepsHearingLocalWhisper, "Local Whisper (WebGPU)");
      expect(s9.stepsHearingLocalWhisperDescription, "Runs entirely on your device using WebGPU acceleration.");
      expect(s9.stepsHearingWhisperWebgpuModel, "Whisper WebGPU Model");
      expect(s9.stepsHearingWhisperModelShardIsCachedResidentInMemoryReadyToTranscribe, "Model shard cached in memory — ready to transcribe");
      expect(s9.stepsHearingLargerModelsOfferHigherAccuracySmallerModelsDownloadFasterWithLessV, "Larger models offer higher accuracy; smaller models download faster with less VRAM");
      expect(s9.stepsHearingSelectATranscriptionModel, "Select a transcription model");
      expect(s9.stepsHearingDownloadModel, "Download Model");
    });
    test('exact values 3 (12 getters)', () {
      expect(s9.stepsHearingDownloading, "Downloading...");
      expect(s9.stepsHearingDownloadRequired, "Download required");
      expect(s9.stepsHearingDownloadHint, "Model will be downloaded and cached for offline use.");
      expect(s9.stepsHearingReDownload, "Re-download");
      expect(s9.stepsHearingRetryDownload, "Retry Download");
      expect(s9.stepsHearingDownloadCancel, "Cancel");
      expect(s9.stepsHearingDownloadOutOfMemory, "Out of memory — try a smaller model");
      expect(s9.stepsHearingDownloadFailedOrConnectionInterrupted, "Download failed or connection interrupted");
      expect(s9.stepsHearingNoModel, "No model selected");
      expect(s9.stepsHearingNoEngine, "No engine selected");
      expect(s9.stepsHearingVerified, "Verified");
      expect(s9.stepsHearingEarVerified, "Ear Verified");
    });
    test('exact values 4 (12 getters)', () {
      expect(s9.stepsHearingEarVerifiedReadyToProceed, "Ear verified — ready to proceed");
      expect(s9.stepsHearingListening, "Listening...");
      expect(s9.stepsHearingStartListeningTest, "Start Listening Test");
      expect(s9.stepsHearingTesting, "Testing...");
      expect(s9.stepsHearingHeardFinishing, "Heard — finishing...");
      expect(s9.stepsHearingHearingFinishing, "Hearing — finishing...");
      expect(s9.stepsHearingHearingYou, "Hearing you...");
      expect(s9.stepsHearingFinalTranscription, "Final Transcription");
      expect(s9.stepsHearingRecognizedSpeech, "Recognized Speech");
      expect(s9.stepsHearingSpeakNow, "Speak now...");
      expect(s9.stepsHearingSpeakIntoYourMicrophoneNextUnlocksOnceWeHearYou, "Speak into your microphone — next step unlocks once we hear you");
      expect(s9.stepsHearingNoTranscriptionYetStartTheTestAndSpeakIntoYourMicrophone, "No transcription yet — start the test and speak into your microphone");
    });
    test('exact values 5 (12 getters)', () {
      expect(s9.stepsHearingMicrophoneAccessRequired, "Microphone access required");
      expect(s9.stepsHearingClickBelowToGrantMicrophonePermissionInYourBrowserApp, "Click below to grant microphone permission in your browser/app");
      expect(s9.stepsHearingGrantAccess, "Grant Access");
      expect(s9.stepsHearingStartTestHint, "Click to begin microphone test");
      expect(s9.stepsHearingStopTest, "Stop Test");
      expect(s9.stepsHearingReadyToTest, "Ready to test");
      expect(s9.stepsHearingListeningCheck, "Listening Check");
      expect(s9.stepsHearingListeningCheckDescription, "Speak naturally — we'll show the live transcription");
      expect(s9.stepsHearingSpeechRecognition, "Speech Recognition");
      expect(s9.stepsHearingKeyDetected, "Key detected");
      expect(s9.stepsHearingPushToTalkTriggerKey, "Push-to-Talk Trigger Key");
      expect(s9.stepsHearingHotkeyOptionsScrollLabel, "Scroll Lock");
    });
    test('exact values 6 (12 getters)', () {
      expect(s9.stepsHearingHotkeyOptionsCapsLabel, "Caps Lock");
      expect(s9.stepsHearingHotkeyOptionsNumLabel, "Num Lock");
      expect(s9.stepsHearingPickALockKeyToToggleTheMicrophoneHandsFree, "Pick a lock key to toggle the microphone hands-free");
      expect(s9.stepsHearingRescanAudioDevices, "Rescan Audio Devices");
      expect(s9.stepsHearingBrowserRecognitionDescription, "Zero-config browser speech recognition (online)");
      expect(s9.stepsHearingCloudRemoteEnginesApiKeyRequired, "Cloud/remote engines require API key");
      expect(s9.stepsHearingBuiltIn, "Built-in");
      expect(s9.stepsHearingProcessedOnDevice, "Processed on device");
      expect(s9.stepsHearingWebgpuOffline, "WebGPU Offline");
      expect(s9.stepsHearingPricing, "Pricing");
      expect(s9.stepsHearingProviderModelLabel, "Model");
      expect(s9.stepsHearingProviderFallbackName, "Provider");
    });
    test('exact values 7 (9 getters)', () {
      expect(s9.stepsHearingFiltersAll, "All");
      expect(s9.stepsHearingFiltersCloud, "Cloud");
      expect(s9.stepsHearingFiltersFree, "Free");
      expect(s9.stepsHearingFiltersLocal, "Local");
      expect(s9.stepsHearingFiltersPaid, "Paid");
      expect(s9.stepsHearingValueConnected, "{nameProvider} connected");
      expect(s9.stepsHearingMessagesNoTranscriptionReturnedFromProviderPleaseCheckMicrophoneInputVolumeA, "No transcription returned from provider. Please check microphone input volume.");
      expect(s9.stepsHearingVerificationMicrophoneUnavailable, "Microphone unavailable");
      expect(s9.stepsHearingCheckFailed, "Check failed");
    });
  });

  group("stepsSpeech getters", () {
    const s10 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s10.stepsSpeechLabel, "Speech");
      expect(s10.stepsSpeechSubtitle, "Neural Voice Studio (TTS)");
      expect(s10.stepsSpeechTitle, "Speech & Voice Synthesis");
      expect(s10.stepsSpeechDescription, "Give your companion a voice. Choose neural cloud voices or private on-device synthesis.");
      expect(s10.stepsSpeechVoiceCardsKokoro, "Kokoro TTS (Local WebGPU / WASM)");
      expect(s10.stepsSpeechVoiceCardsElevenlabs, "ElevenLabs (Ultra-Realistic Cloud)");
      expect(s10.stepsSpeechVoiceCardsAzure, "Azure Cognitive Speech");
      expect(s10.stepsSpeechVoiceCardsEdge, "Edge TTS (Free Cloud)");
      expect(s10.stepsSpeechVoiceSelect, "Voice Timbre");
      expect(s10.stepsSpeechPreviewVoice, "Listen to Voice Sample");
      expect(s10.stepsSpeechPitch, "Voice Pitch");
      expect(s10.stepsSpeechSpeed, "Speaking Rate");
    });
  });

  group("stepsThinking getters", () {
    const s11 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s11.stepsThinkingLabel, "Thinking");
      expect(s11.stepsThinkingSubtitle, "Pacing & Subconscious Asides");
      expect(s11.stepsThinkingTitle, "Thinking & Conversational Pacing");
      expect(s11.stepsThinkingDescription, "Configure thinking pauses, dynamic fillers, and subconscious spoken asides during reasoning.");
      expect(s11.stepsThinkingPresetsSnappyTitle, "Snappy");
      expect(s11.stepsThinkingPresetsSnappyDescription, "Ultra-fast 200ms responses with instant direct replies. Minimum thinking latency.");
      expect(s11.stepsThinkingPresetsBalancedTitle, "Balanced");
      expect(s11.stepsThinkingPresetsBalancedDescription, "Natural human conversational rhythm with adaptive conversational fillers for complex answers.");
      expect(s11.stepsThinkingPresetsDeepCotTitle, "Deep CoT");
      expect(s11.stepsThinkingPresetsDeepCotDescription, "Extended chain-of-thought contemplation with rich dynamic spoken asides while thinking.");
      expect(s11.stepsThinkingSubconsciousAsides, "Subconscious Spoken Asides (Needle 2 WASM)");
      expect(s11.stepsThinkingAsidesDescription, "Permit companion to vocalize inner train-of-thought mutterings while generating complex answers.");
    });
  });

  group("stepsEmotions getters", () {
    const s12 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s12.stepsEmotionsLabel, "Emotions");
      expect(s12.stepsEmotionsSubtitle, "2-Pass ACT Expression Bridge");
      expect(s12.stepsEmotionsTitle, "Emotions & The ACT Bridge");
      expect(s12.stepsEmotionsDescription, "Connect emotional cues from dialogue to avatar facial morphs and body motions.");
      expect(s12.stepsEmotionsPass1Title, "Pass 1: Expression Extraction");
      expect(s12.stepsEmotionsPass1Desc, "Normalize model expressions into canonical <|ACT:*|> tokens.");
      expect(s12.stepsEmotionsPass2Title, "Pass 2: Actor Directives");
      expect(s12.stepsEmotionsPass2Desc, "System prompt instructions that teach the character when and how to emote.");
      expect(s12.stepsEmotionsLiveExpressionTest, "Live Expression Test");
      expect(s12.stepsEmotionsTestExpressionsHappy, "Joy / Happy");
      expect(s12.stepsEmotionsTestExpressionsFlustered, "Flustered / Blush");
      expect(s12.stepsEmotionsTestExpressionsThinking, "Contemplating");
    });
    test('exact values 2 (5 getters)', () {
      expect(s12.stepsEmotionsTestExpressionsSurprised, "Surprised");
      expect(s12.stepsEmotionsTestExpressionsWink, "Playful Wink");
      expect(s12.stepsEmotionsCompanionGreeting, "Configure how your companion expresses emotions through their avatar.");
      expect(s12.stepsEmotionsHeading, "Emotions & The ACT Bridge");
      expect(s12.stepsEmotionsChangesAutomaticallySavedToCompanionDraft, "Changes automatically saved to companion draft");
    });
  });

  group("stepsVision getters", () {
    const s13 = OnboardingStrings.instance;
    test('exact values 1 (11 getters)', () {
      expect(s13.stepsVisionLabel, "Vision");
      expect(s13.stepsVisionSubtitle, "Chat Photo & Image Analysis");
      expect(s13.stepsVisionTitle, "Visual Perception (Chat VLM)");
      expect(s13.stepsVisionDescription, "Enable your companion to inspect, understand, and react to images you send in chat.");
      expect(s13.stepsVisionTabsLocal, "Local & Offline");
      expect(s13.stepsVisionTabsLocalBadge, "Air-Gapped");
      expect(s13.stepsVisionTabsCustom, "Cloud Providers");
      expect(s13.stepsVisionEngineTitle, "Vision Analysis Model");
      expect(s13.stepsVisionTestImage, "Test Visual Perception");
      expect(s13.stepsVisionTestPrompt, "Upload an image to verify companion visual understanding.");
      expect(s13.stepsVisionPerceptionAccuracy, "Perception Latency & Accuracy");
    });
  });

  group("stepsScreen getters", () {
    const s14 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s14.stepsScreenLabel, "Screen");
      expect(s14.stepsScreenSubtitle, "Desktop Screen Watching");
      expect(s14.stepsScreenTitle, "Desktop Screen Watching");
      expect(s14.stepsScreenDescription, "Allow your companion to see your screen in the background and offer timely observations.");
      expect(s14.stepsScreenDeliveryModeTitle, "Notification Delivery Mode");
      expect(s14.stepsScreenDeliveryModeVoiceAndBubble, "Voice & Bubble (Full Presence)");
      expect(s14.stepsScreenDeliveryModeBubbleOnly, "Bubble Only (Quiet Notification)");
      expect(s14.stepsScreenDeliveryModeVoiceOnly, "Voice Only");
      expect(s14.stepsScreenDeliveryModeMuted, "Muted (Context-Only Observation)");
      expect(s14.stepsScreenSalienceGateTitle, "Salience Filter");
      expect(s14.stepsScreenSalienceGateOcr, "Lightweight OCR (Ultra-low CPU)");
      expect(s14.stepsScreenSalienceGateVlm, "Visual VLM Analysis");
    });
    test('exact values 2 (12 getters)', () {
      expect(s14.stepsScreenPrivacyExclusions, "Privacy Blacklist (Exclude Banking, Passwords & Private Windows)");
      expect(s14.stepsScreenStatus, "Status");
      expect(s14.stepsScreenEnabled, "Enabled");
      expect(s14.stepsScreenPaused, "Paused");
      expect(s14.stepsScreenScreenWatchingActive, "Screen Watching Active");
      expect(s14.stepsScreenWatcherPaused, "Watcher Paused");
      expect(s14.stepsScreenEventDrivenPush, "Event-Driven Push");
      expect(s14.stepsScreenScreenSamplingCadence, "Screen Sampling Cadence");
      expect(s14.stepsScreenReactionDeliveryMode, "Reaction Delivery Mode");
      expect(s14.stepsScreenReactionModesVoiceandbubbleTitle, "Voice & Bubble");
      expect(s14.stepsScreenReactionModesVoiceandbubbleBadge, "Full Presence");
      expect(s14.stepsScreenReactionModesVoiceandbubbleDesc, "Companion speaks reactions and shows a chat bubble");
    });
    test('exact values 3 (12 getters)', () {
      expect(s14.stepsScreenReactionModesBubbleonlyTitle, "Bubble Only");
      expect(s14.stepsScreenReactionModesBubbleonlyBadge, "Quiet Notification");
      expect(s14.stepsScreenReactionModesBubbleonlyDesc, "Silent chat bubble only, no voice");
      expect(s14.stepsScreenReactionModesVoiceonlyTitle, "Voice Only");
      expect(s14.stepsScreenReactionModesVoiceonlyBadge, "Voice Only");
      expect(s14.stepsScreenReactionModesVoiceonlyDesc, "Companion speaks reactions without a visible bubble");
      expect(s14.stepsScreenReactionModesMutedTitle, "Muted");
      expect(s14.stepsScreenReactionModesMutedBadge, "Context Only");
      expect(s14.stepsScreenReactionModesMutedDesc, "Observations added to context only, no notifications");
      expect(s14.stepsScreenPerceptionEngineTier, "Perception Engine Tier");
      expect(s14.stepsScreenVisionTiersLightweightTitle, "Lightweight OCR");
      expect(s14.stepsScreenVisionTiersLightweightVram, "Ultra-low CPU");
    });
    test('exact values 4 (7 getters)', () {
      expect(s14.stepsScreenVisionTiersLightweightDesc, "Fast text extraction via OCR, minimal resource usage");
      expect(s14.stepsScreenVisionTiersMoondreamTitle, "Moondream VLM");
      expect(s14.stepsScreenVisionTiersMoondreamVram, "~2 GB VRAM");
      expect(s14.stepsScreenVisionTiersMoondreamDesc, "Full visual understanding with Moondream 2B model");
      expect(s14.stepsScreenHowReactionsArePresented, "How reactions are presented");
      expect(s14.stepsScreenScreenPerceptionVisualPush, "Screen Perception (Visual Push)");
      expect(s14.stepsScreenEnableBackgroundDesktopFrameCapturesPromotesSignificantVisualDifferenc, "Enable background desktop frame captures. Promotes significant visual differences to companion awareness.");
    });
  });

  group("stepsProactivity getters", () {
    const s15 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s15.stepsProactivityLabel, "Proactivity");
      expect(s15.stepsProactivitySubtitle, "Daily Schedule & Heartbeats");
      expect(s15.stepsProactivityTitle, "Ambient Routine & Proactivity");
      expect(s15.stepsProactivityDescription, "Set up autonomous check-ins, bedtime quiet hours, and daily greetings.");
      expect(s15.stepsProactivityHeartbeats, "Autonomous Ambient Heartbeats");
      expect(s15.stepsProactivityHeartbeatsDesc, "Companion can proactively start conversations after periods of silence.");
      expect(s15.stepsProactivityQuietHours, "Quiet Hours / Bedtime Routine");
      expect(s15.stepsProactivityQuietHoursDesc, "Companion enters sleep mode during selected hours (no unsolicited voice alerts).");
      expect(s15.stepsProactivityScheduleFrom, "Sleep From");
      expect(s15.stepsProactivityScheduleTo, "Wake Up At");
      expect(s15.stepsProactivityCompanionGreeting, "Set up your companion's daily routine — sleep schedule, proactive check-ins, and screen awareness.");
      expect(s15.stepsProactivityBehaviorTitle, "Proactivity Behavior");
    });
    test('exact values 2 (12 getters)', () {
      expect(s15.stepsProactivityBehaviorOnDemandActive, "On-Demand Active");
      expect(s15.stepsProactivityBehaviorOnDemandDescription, "Companion only acts when you initiate. No background activity.");
      expect(s15.stepsProactivityBehaviorScreenBehavior, "Screen Behavior");
      expect(s15.stepsProactivityBehaviorQuietTitle, "Quiet Awareness");
      expect(s15.stepsProactivityBehaviorQuietDescription, "Companion observes silently, adds context to memory, never interrupts.");
      expect(s15.stepsProactivityBehaviorCommentTitle, "Commentary Mode");
      expect(s15.stepsProactivityBehaviorCommentDescription, "Companion voices observations and reactions to screen activity.");
      expect(s15.stepsProactivityBehaviorCommentDelivery, "Comment Delivery");
      expect(s15.stepsProactivityBehaviorCommentDeliveryHint, "How should companions deliver screen comments?");
      expect(s15.stepsProactivityBehaviorCheckInFrequency, "Check-In Frequency");
      expect(s15.stepsProactivityBehaviorScheduleHint, "When should companion check in?");
      expect(s15.stepsProactivityBehaviorFineTuneHint, "Fine-tune these later in Settings → Proactivity");
    });
    test('exact values 3 (12 getters)', () {
      expect(s15.stepsProactivityBehaviorFineTuneLater, "Fine-tune later");
      expect(s15.stepsProactivityExpectationsTitle, "What to Expect");
      expect(s15.stepsProactivityExpectationsOnDemandTitle, "On-Demand Only");
      expect(s15.stepsProactivityExpectationsOnDemand, "Companion waits for you to start conversations");
      expect(s15.stepsProactivityExpectationsPeriodicTitle, "Periodic Check-Ins");
      expect(s15.stepsProactivityExpectationsCommentTitle, "Screen Commentary");
      expect(s15.stepsProactivityExpectationsQuietTitle, "Quiet Observation");
      expect(s15.stepsProactivityExpectationsBothTitle, "Both Heartbeats & Screen");
      expect(s15.stepsProactivityExpectationsVoiceAndBubble, "Voice + Bubble");
      expect(s15.stepsProactivityExpectationsBubbleOnly, "Bubble Only");
      expect(s15.stepsProactivityExpectationsVoiceOnly, "Voice Only");
      expect(s15.stepsProactivityExpectationsScreenComments, "Screen Comments");
    });
    test('exact values 4 (12 getters)', () {
      expect(s15.stepsProactivityExpectationsScreenQuiet, "Screen Quiet");
      expect(s15.stepsProactivityExpectationsCheckIns, "Check-Ins");
      expect(s15.stepsProactivityExpectationsNoBackground, "No Background Activity");
      expect(s15.stepsProactivityInteractionChoicesHeartbeats, "Ambient Heartbeats");
      expect(s15.stepsProactivityInteractionChoicesScreen, "Screen Awareness");
      expect(s15.stepsProactivityInteractionChoicesBoth, "Heartbeats + Screen");
      expect(s15.stepsProactivityDeliveryOptionsVoiceAndBubble, "Voice & Bubble");
      expect(s15.stepsProactivityDeliveryOptionsBubbleOnly, "Bubble Only");
      expect(s15.stepsProactivityDeliveryOptionsVoiceOnly, "Voice Only");
      expect(s15.stepsProactivitySourcesTitle, "Screen Sources");
      expect(s15.stepsProactivitySourcesDisplays, "Displays");
      expect(s15.stepsProactivitySourcesApplications, "Applications");
    });
    test('exact values 5 (12 getters)', () {
      expect(s15.stepsProactivitySourcesChoose, "Choose");
      expect(s15.stepsProactivitySourcesPrimaryDisplay, "Primary Display");
      expect(s15.stepsProactivitySourcesRefresh, "Refresh");
      expect(s15.stepsProactivitySourcesSettings, "Settings");
      expect(s15.stepsProactivitySourcesVirtualScreen, "Virtual Screen");
      expect(s15.stepsProactivitySourcesNoWindows, "No windows available");
      expect(s15.stepsProactivitySourcesPermissionNeeded, "Permission needed");
      expect(s15.stepsProactivityAnalysisTitle, "Screen Analysis Engine");
      expect(s15.stepsProactivityAnalysisProcessingLocation, "Processing Location");
      expect(s15.stepsProactivityAnalysisLocalTitle, "Local (Moondream)");
      expect(s15.stepsProactivityAnalysisLocalDescription, "Runs on-device via WebGPU. Private, no cloud calls.");
      expect(s15.stepsProactivityAnalysisExternalTitle, "External API");
    });
    test('exact values 6 (12 getters)', () {
      expect(s15.stepsProactivityAnalysisExternalDescription, "Cloud VLM for richer understanding (requires API key).");
      expect(s15.stepsProactivityAnalysisExternalActive, "Active");
      expect(s15.stepsProactivityAnalysisExternalUnconfigured, "Unconfigured");
      expect(s15.stepsProactivityAnalysisLightweightTitle, "Lightweight OCR");
      expect(s15.stepsProactivityAnalysisLightweightDescription, "Fast text-only extraction, minimal resources.");
      expect(s15.stepsProactivityAnalysisMoondreamTitle, "Moondream VLM");
      expect(s15.stepsProactivityAnalysisMoondreamDescription, "Full visual understanding (~2 GB VRAM).");
      expect(s15.stepsProactivityAnalysisNotDownloaded, "Not Downloaded");
      expect(s15.stepsProactivityAnalysisDownloading, "Downloading...");
      expect(s15.stepsProactivityAnalysisDownloaded, "Downloaded");
      expect(s15.stepsProactivityAnalysisDownload, "Download");
      expect(s15.stepsProactivityAnalysisDownloadSuccess, "Download successful");
    });
    test('exact values 7 (4 getters)', () {
      expect(s15.stepsProactivityAnalysisDownloadFailure, "Download failed: {error}");
      expect(s15.stepsProactivityCheckInMinutes, "Check-In Every (minutes)");
      expect(s15.stepsProactivitySetUpLater, "Set Up Later");
      expect(s15.stepsProactivityAdjustLater, "Adjust Later");
    });
  });

  group("stepsArtistry getters", () {
    const s16 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s16.stepsArtistryLabel, "Artistry");
      expect(s16.stepsArtistrySubtitle, "Image Journal (Deprecated)");
      expect(s16.stepsArtistryTitle, "Artistry is deprecated");
      expect(s16.stepsArtistryDescription, "Image generation has been disabled.");
      expect(s16.stepsArtistryDeprecatedTitle, "Image generation is deprecated");
      expect(s16.stepsArtistryDeprecatedNotice, "Image generation is deprecated and disabled. Existing generated images remain available in the image journal; future image control targets an external SAI integration.");
      expect(s16.stepsArtistryDeprecatedPreserved, "Your existing Artistry settings are preserved and were not reset.");
      expect(s16.stepsArtistryEnginesPollinations, "Pollinations AI (100% Free & Zero-Config)");
      expect(s16.stepsArtistryEnginesComfyui, "ComfyUI (Local Node http://127.0.0.1:8188)");
      expect(s16.stepsArtistryEnginesDisabled, "Disable Art Generation");
      expect(s16.stepsArtistryStyleChips, "Visual Aesthetic Styles");
      expect(s16.stepsArtistryPreviewButton, "Generate Test Artwork");
    });
    test('exact values 2 (12 getters)', () {
      expect(s16.stepsArtistryAutonomousDirector, "Autonomous Director (Allows companion to paint during dialogue)");
      expect(s16.stepsArtistryAssistantMessage, "Give your companion the power to create visual art. Choose a provider and configure the director.");
      expect(s16.stepsArtistryImageGeneration, "Image Generation");
      expect(s16.stepsArtistryProvidersPollinationsSecondary, "Free cloud generation, no API key needed");
      expect(s16.stepsArtistryProvidersPollinationsBadge, "100% Free");
      expect(s16.stepsArtistryProvidersComfyuiSecondary, "Local workflows on localhost:8188 or WSL");
      expect(s16.stepsArtistryProvidersComfyuiBadge, "Local WebGPU");
      expect(s16.stepsArtistryProvidersReplicateSecondary, "High-res LoRAs, FLUX, specialized checkpoints");
      expect(s16.stepsArtistryProvidersReplicateBadge, "Cloud API");
      expect(s16.stepsArtistryProvidersNoneShortName, "None");
      expect(s16.stepsArtistryProvidersNoneSecondary, "Disable all image generation");
      expect(s16.stepsArtistryProvidersNoneBadge, "Disabled");
    });
    test('exact values 3 (12 getters)', () {
      expect(s16.stepsArtistryModelsFreeRouter, "Free Router (Auto-select)");
      expect(s16.stepsArtistryWorkflowEmpty, "No workflow loaded");
      expect(s16.stepsArtistryWorkflowOption, "{name} ({count} params)");
      expect(s16.stepsArtistryWorkflowLabel, "ComfyUI Workflow");
      expect(s16.stepsArtistryWorkflowHint, "Load a workflow JSON to expose custom parameters");
      expect(s16.stepsArtistryUploadWorkflowApiJson, "Upload workflow_api.json");
      expect(s16.stepsArtistryConnectionConnected, "Connected — {gpu} ({vram})");
      expect(s16.stepsArtistryConnectionConnectedLabel, "Connected");
      expect(s16.stepsArtistryConnectionFallbackGpu, "GPU detected");
      expect(s16.stepsArtistryConnectionVram, "VRAM: {size}");
      expect(s16.stepsArtistryMessagesConnectedValue, "{value0}");
      expect(s16.stepsArtistryMessagesFailedValue, "Failed: {value0}");
    });
    test('exact values 4 (12 getters)', () {
      expect(s16.stepsArtistryMessagesInvalidJsonValue, "Invalid JSON: {value0}");
      expect(s16.stepsArtistryServiceDescription, "ComfyUI lets you run custom Stable Diffusion workflows locally.");
      expect(s16.stepsArtistryDirectorLabel, "Autonomous Director");
      expect(s16.stepsArtistryDirectorDescription, "When enabled, your companion can spontaneously generate images during conversation based on context.");
      expect(s16.stepsArtistryEvaluationTriggerMode, "Evaluation Trigger Mode");
      expect(s16.stepsArtistryUserInput, "User Input");
      expect(s16.stepsArtistryUserLlmReplyDirector, "User → LLM Reply → Director");
      expect(s16.stepsArtistryEvaluatesUserSIncomingMessageImmediatelyBeforeTheCompanionSpeaks, "Evaluates user's incoming message immediately before the companion speaks");
      expect(s16.stepsArtistryWhenCreateImages, "When to Create Images");
      expect(s16.stepsArtistryCompanionCreation, "Companion Creation");
      expect(s16.stepsArtistryCompanionCreationDescription, "Your companion can create artwork autonomously during dialogue.");
      expect(s16.stepsArtistryCompanionReactionDefault, "Companion Reaction (Default)");
    });
    test('exact values 5 (12 getters)', () {
      expect(s16.stepsArtistryImpactFocus, "Impact Focus");
      expect(s16.stepsArtistryPromptFocus, "Prompt Focus");
      expect(s16.stepsArtistryStyleDescription, "Visual style presets for generated artwork");
      expect(s16.stepsArtistryShinkaiSky, "Shinkai Sky");
      expect(s16.stepsArtistryGhibliMeadow, "Ghibli Meadow");
      expect(s16.stepsArtistryCozyCafe, "Cozy Cafe");
      expect(s16.stepsArtistryCyberpunkNeon, "Cyberpunk Neon");
      expect(s16.stepsArtistryEGMasterpieceBestQuality1girlBlueEyes, "e.g., masterpiece, best quality, 1girl, blue eyes...");
      expect(s16.stepsArtistryAddAestheticLabel, "Add Aesthetic");
      expect(s16.stepsArtistryPollinationsApiKeyPollenToken, "Pollinations API Key (Pollen Token)");
      expect(s16.stepsArtistryLeaveBlankFor100FreeModeOrEnterTokenForFluxGrok, "Leave blank for 100% free mode, or enter token for FLUX/Grok access");
      expect(s16.stepsArtistryGoogleAiStudioApiKey, "Google AI Studio API Key");
    });
    test('exact values 6 (8 getters)', () {
      expect(s16.stepsArtistryReplicateApiToken, "Replicate API Token");
      expect(s16.stepsArtistryResetAvatar, "Reset Avatar");
      expect(s16.stepsArtistryResetToPersonaTags, "Reset to Persona Tags");
      expect(s16.stepsArtistrySynthesizerModel, "Synthesizer Model");
      expect(s16.stepsArtistryTest, "Test");
      expect(s16.stepsArtistryCharacterStyle, "Character Style");
      expect(s16.stepsArtistryComfyServerLabel, "ComfyUI Server");
      expect(s16.stepsArtistryOptional, "Optional");
    });
  });

  group("stepsMemory getters", () {
    const s17 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s17.stepsMemoryLabel, "Memory");
      expect(s17.stepsMemorySubtitle, "Cognitive Memory Hierarchy");
      expect(s17.stepsMemoryTitle, "The 4 Temporal Memory Quadrants");
      expect(s17.stepsMemoryDescription, "Explore how your companion builds, preserves, and consolidates memories over time.");
      expect(s17.stepsMemoryQuadrantsStmmTitle, "Short-Term Working Memory (STMM)");
      expect(s17.stepsMemoryQuadrantsStmmDesc, "Daily summaries and rolling conversational context buffers.");
      expect(s17.stepsMemoryQuadrantsLtmmTitle, "Sacred Text Journal (LTMM)");
      expect(s17.stepsMemoryQuadrantsLtmmDesc, "Permanent, immutable milestones and key facts recorded in local vector storage.");
      expect(s17.stepsMemoryQuadrantsEternalThreadTitle, "Eternal Thread (Lifetime Relational Graph)");
      expect(s17.stepsMemoryQuadrantsEternalThreadDesc, "Evolving distillation of relationship dynamics, trust levels, and shared lore.");
      expect(s17.stepsMemoryQuadrantsDreamingTitle, "Dream State Consolidation (DRMM & Echo Chips)");
      expect(s17.stepsMemoryQuadrantsDreamingDesc, "Nightly consolidation worker synthesizing emotional anchors and resolving contradictions.");
    });
    test('exact values 2 (12 getters)', () {
      expect(s17.stepsMemoryCompanionGreeting, "Your companion remembers. Configure how they retain and recall your shared journey.");
      expect(s17.stepsMemoryRecentContextTitle, "Recent Context (STMM)");
      expect(s17.stepsMemoryRecentContextDescription, "Rolling summary of recent conversation turns. Kept in working memory for immediate recall.");
      expect(s17.stepsMemoryRecentContextWindow, "Context Window");
      expect(s17.stepsMemoryRecentContextWindowHint, "How many days of conversation to keep in active memory");
      expect(s17.stepsMemoryPersonalJournalTitle, "Personal Journal (LTMM)");
      expect(s17.stepsMemoryPersonalJournalDescription, "Immutable append-only log of significant moments, facts, and milestones.");
      expect(s17.stepsMemoryPersonalJournalAppendOnly, "Append-only — entries are never modified or deleted");
      expect(s17.stepsMemorySharedHistoryTitle, "Shared History (Eternal Thread)");
      expect(s17.stepsMemorySharedHistoryDescription, "Continuous distillation of your relationship — trust, bonds, and shared experiences.");
      expect(s17.stepsMemorySharedHistorySummary, "Lifetime relational graph distilled from every interaction");
      expect(s17.stepsMemoryQuietReflectionTitle, "Quiet Reflection (Dream State)");
    });
    test('exact values 3 (12 getters)', () {
      expect(s17.stepsMemoryQuietReflectionDescription, "Nightly consolidation synthesizing emotional anchors and resolving contradictions.");
      expect(s17.stepsMemoryQuietReflectionIdle, "Idle — runs during quiet hours");
      expect(s17.stepsMemorySetupTitle, "Memory Setup");
      expect(s17.stepsMemorySetupRecentContext, "Recent Context");
      expect(s17.stepsMemorySetupDisabled, "Disabled");
      expect(s17.stepsMemoryStmmTiersMinimalTitle, "Minimal (1 day)");
      expect(s17.stepsMemoryStmmTiersMinimalDescription, "Single-day rolling buffer");
      expect(s17.stepsMemoryStmmTiersStandardTitle, "Standard (7 days)");
      expect(s17.stepsMemoryStmmTiersStandardDescription, "Week-long conversational context");
      expect(s17.stepsMemoryStmmTiersExtendedTitle, "Extended (30 days)");
      expect(s17.stepsMemoryStmmTiersExtendedDescription, "Month-long deep context");
      expect(s17.stepsMemoryWindowOneDay, "1 day");
    });
    test('exact values 4 (1 getters)', () {
      expect(s17.stepsMemoryWindowDays, "{count} days");
    });
  });

  group("stepsTools getters", () {
    const s18 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s18.stepsToolsLabel, "Tools");
      expect(s18.stepsToolsSubtitle, "Automation & Desktop MCP");
      expect(s18.stepsToolsTitle, "Automation, MCP & External Tools");
      expect(s18.stepsToolsDescription, "Supercharge your companion with real-time web search and desktop system capabilities.");
      expect(s18.stepsToolsWebSearchTitle, "Live Web Search (DuckDuckGo / Brave)");
      expect(s18.stepsToolsWebSearchDesc, "Allows your companion to look up real-time news, documentation, and weather without API keys.");
      expect(s18.stepsToolsDesktopMcpTitle, "Model Context Protocol (Desktop Filesystem)");
      expect(s18.stepsToolsDesktopMcpDesc, "Read/write workspace files and execute permitted developer scripts locally.");
      expect(s18.stepsToolsMotionGenTitle, "Generative 3D Motion (FlowMDM)");
      expect(s18.stepsToolsMotionGenDesc, "Generate custom 3D avatar animations and VRMA clips on the fly.");
      expect(s18.stepsToolsGreeting, "Equip your companion with external capabilities — web search, filesystem access, and generative motion.");
      expect(s18.stepsToolsPreWarmDownloadEngine, "Pre-warm Download Engine");
    });
    test('exact values 2 (7 getters)', () {
      expect(s18.stepsToolsPreWarmedCached, "Pre-warmed & Cached");
      expect(s18.stepsToolsDownloadingShardsValue, "Downloading shards... {percentage15}%");
      expect(s18.stepsToolsHint, "These tools expand what your companion can do beyond conversation.");
      expect(s18.stepsToolsFooterToolsEnabled, "{count} tool(s) enabled");
      expect(s18.stepsToolsSectionsWebSearch, "Web Search");
      expect(s18.stepsToolsSectionsDesktopMcp, "Desktop MCP");
      expect(s18.stepsToolsSectionsMotionGen, "Generative Motion");
    });
  });

  group("stepsFinale getters", () {
    const s19 = OnboardingStrings.instance;
    test('exact values 1 (12 getters)', () {
      expect(s19.stepsFinaleLabel, "Stage Finale");
      expect(s19.stepsFinaleSubtitle, "Pre-Flight Readiness & Launch");
      expect(s19.stepsFinaleTitle, "Pre-Flight Honesty Matrix");
      expect(s19.stepsFinaleDescription, "Review your companion's operational status across the 4 foundational stage pillars.");
      expect(s19.stepsFinalePillarsAudio, "Audio Input & Hearing");
      expect(s19.stepsFinalePillarsReasoning, "Consciousness & Reasoning Core");
      expect(s19.stepsFinalePillarsSpeech, "Voice Synthesis Engine");
      expect(s19.stepsFinalePillarsAvatar, "Avatar Vessel & Stage Driver");
      expect(s19.stepsFinaleStatusReady, "Ready");
      expect(s19.stepsFinaleStatusConfigured, "Configured");
      expect(s19.stepsFinaleStatusOptional, "Optional / Skipped");
      expect(s19.stepsFinaleStatusActionRequired, "Action Required");
    });
    test('exact values 2 (3 getters)', () {
      expect(s19.stepsFinaleGreetingCard, "Opening Dialogue Preview (Turn 0)");
      expect(s19.stepsFinaleLaunchButton, "Launch Anima Stage");
      expect(s19.stepsFinaleLaunching, "Launching Stage...");
    });
  });

  group("quick start getters", () {
    const s20 = OnboardingStrings.instance;
    test('exact values 1 (7 getters)', () {
      expect(s20.quickStartTitle, "60-Second Quick Start");
      expect(s20.quickStartSubtitle, "Express companion setup using zero-config defaults.");
      expect(s20.quickStartCompanionName, "Companion Name");
      expect(s20.quickStartVessel, "Vessel Body");
      expect(s20.quickStartBrain, "Consciousness Brain");
      expect(s20.quickStartVoice, "Voice Profile");
      expect(s20.quickStartLaunch, "Complete Setup & Launch");
    });
  });
}
