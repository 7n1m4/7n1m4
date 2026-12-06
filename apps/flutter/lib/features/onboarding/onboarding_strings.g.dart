// SPDX-License-Identifier: GPL-3.0-or-later

// GENERATED from `packages/i18n/src/locales/en/onboarding.yaml`, the shared
// locale file the Vue reference consumes. Flutter has no YAML runtime
// dependency, so every leaf is emitted as a getter on [OnboardingStrings].
// Regenerate this part whenever the shared onboarding copy changes; the
// generated getters are the wizard's only copy source.

part of 'onboarding_strings.dart';

/// English copy for the first-run wizard, generated from the shared locale.
final class OnboardingStrings {
  const OnboardingStrings();

  static const OnboardingStrings instance = OnboardingStrings();
  String get stepperAriaLabel => 'Onboarding Progress';
  String get stepperPrevStep => 'Previous step';
  String get stepperNextStep => 'Next step';
  String get stepperJumpToStep => 'Jump to any step';
  String get stepperAllSteps => 'All Onboarding Steps ({count})';
  String get stepperStepCount => 'Step {current} of {total}';
  String get shellClose => 'Close';
  String get shellFinish => 'Launch Stage';
  String get shellPrevious => 'Back';
  String get shellNext => 'Continue';
  String get shellSkip => 'Setup Later';
  String get shellBrand => 'Anima Companion Setup';
  String get shellStageReady => 'Stage Ready';
  String get shellCloseSetup => 'Close Setup (Save for Later)';
  String get shellPlaceholderNotice =>
      'This module configuration is being provisioned. You can proceed to the next step.';
  String get stepsWelcomeLabel => 'Welcome';
  String get stepsWelcomeSubtitle => 'Private Companion Studio';
  String get stepsWelcomeHeroTitle => 'Welcome to Anima';
  String get stepsWelcomeHeroSubtitle =>
      'Your companion\'s stage — set up in minutes, 100% on your machine.';
  String get stepsWelcomeCompanionQuote =>
      'Hello! I\'m your autonomous digital companion. Whether you want voice conversation, creative stage performances, or a quiet desktop presence, I\'m ready to adapt to your world.';
  String get stepsWelcomePillsWebgpu => 'Local WebGPU Core';
  String get stepsWelcomePillsOffline => '100% Offline & Private';
  String get stepsWelcomePillsSouls => 'Mix & Match Souls + Bodies';
  String get stepsWelcomeActionsQuickStart => 'Quick Start (60s)';
  String get stepsWelcomeActionsGuidedSetup => 'Guided Setup';
  String get stepsWelcomeActionsSetupLater => 'Setup Later';
  String get stepsWelcomeDialogSavedTitle => 'Setup Saved for Later';
  String get stepsWelcomeDialogSavedDescription =>
      'You can reopen your companion setup anytime by clicking the Anima icon in your macOS menu bar / system tray:';
  String get stepsWelcomeDialogTrayItem => 'Companion Setup & Sign-In (V3)';
  String get stepsWelcomeDialogContinue => 'Continue Setup';
  String get stepsWelcomeDialogCloseToTray => 'Close to Tray';
  String get stepsWelcomeDialogClose => 'Close';
  String get stepsWelcomeDialogComebackLead =>
      'If you want to come back to this later, just';
  String get stepsWelcomeDialogDesktopInstruction =>
      'right-click the Anima system tray icon and click Companion Wizard.';
  String get stepsWelcomeDialogWebInstruction =>
      'tap the cog icon in the top-right to open Settings, then go Guided Tours → Companion Wizard.';
  String get stepsWelcomeDialogWebSettingsPath =>
      'Settings → Guided Tours → Companion Wizard';
  String get stepsWelcomeDialogDesktopAlternative =>
      'Or open Settings → Guided Tours → Companion Wizard.';
  String get stepsTriageLabel => 'Account';
  String get stepsTriageSubtitle => 'Account Sign-In & Architecture';
  String get stepsTriageTitle => 'Account Sign-In & Architecture';
  String get stepsTriageDescription =>
      'Choose whether to run completely air-gapped on this machine, or connect an account for seamless cloud synchronization and backups.';
  String get stepsTriageZeroTrustBadge => 'Zero-Trust';
  String get stepsTriageLocalOptionTitle => 'Local Companion (Air-Gapped)';
  String get stepsTriageLocalOptionDescription =>
      '100% offline and private. All companion cards, memories, and state are stored locally in your browser/desktop database with zero cloud telemetry.';
  String get stepsTriageLocalOptionBadge => 'Offline First';
  String get stepsTriageLocalOptionAction => 'Continue Locally';
  String get stepsTriageStepBadge =>
      'Architecture Triage · Step {current} of {total}';
  String get stepsTriageCompanionGreeting =>
      'Welcome to Anima! Choose how you\'d like to set up your stage. You can run 100% locally and offline, or sign in to sync across devices.';
  String get stepsTriageLocalBadge => 'Offline First';
  String get stepsTriageLocalTitle => 'Local Companion (Air-Gapped)';
  String get stepsTriageLocalDescription =>
      '100% offline and private. All companion cards, memories, and state are stored locally in your browser/desktop database with zero cloud telemetry.';
  String get stepsTriageLocalSelectedCta => 'Selected (Air-Gapped)';
  String get stepsTriageLocalSelectCta => 'Choose Local Mode';
  String get stepsTriageLocalFeaturesF1 => '100% offline on-device storage';
  String get stepsTriageLocalFeaturesF2 =>
      'Zero cloud telemetry or external network calls';
  String get stepsTriageLocalFeaturesF3 =>
      'Instant startup with local database';
  String get stepsAppearanceLabel => 'Appearance';
  String get stepsAppearanceSubtitle => 'Language, Theme & Accent';
  String get stepsAppearanceTitle => 'Language & Appearance';
  String get stepsAppearanceDescription =>
      'Set your interface language, visual theme, and signature accent color.';
  String get stepsAppearanceLanguageSectionTitle => 'Display Language';
  String get stepsAppearanceLanguageSectionDescription =>
      'Select your primary language for Anima. You can change this anytime.';
  String get stepsAppearanceThemeSectionTitle => 'Theme Mode';
  String get stepsAppearanceThemeSectionDescription =>
      'Choose your preferred appearance mode.';
  String get stepsAppearanceThemeSectionDark => 'Dark';
  String get stepsAppearanceThemeSectionLight => 'Light';
  String get stepsAppearanceThemeSectionSystem => 'System Synchronized';
  String get stepsAppearanceThemeSectionDarkDesc => 'Deep obsidian tones';
  String get stepsAppearanceThemeSectionLightDesc => 'Bright daylit studio';
  String get stepsAppearanceColorSectionTitle => 'Signature Accent Palette';
  String get stepsAppearanceColorSectionDescription =>
      'Choose an accent tone to personalize buttons, highlights, and avatar glow effects.';
  String get stepsAppearanceColorSectionDefaultColor => 'Default Cyan';
  String get stepsAppearanceColorSectionCustom => 'Custom Hex';
  String get stepsAppearanceColorSectionGroupsWarm => 'Warm & Fire';
  String get stepsAppearanceColorSectionGroupsFlora => 'Earth & Flora';
  String get stepsAppearanceColorSectionGroupsOcean => 'Ocean & Sky';
  String get stepsAppearanceColorSectionGroupsRoyal => 'Royal & Bloom';
  String get stepsAppearanceColorSectionActiveColor => 'Active: {color}';
  String get stepsAppearancePerDeviceToggle =>
      'Keep appearance local to this device (exclude from cloud sync)';
  String get stepsAppearanceCompanionGreeting =>
      'Choose your interface language, theme, and accent color to personalize your companion\'s stage.';
  String get stepsAppearanceLanguagesEn => 'English';
  String get stepsAppearanceLanguagesJa => 'Japanese';
  String get stepsAppearanceLanguagesZhHans => 'Simplified Chinese';
  String get stepsAppearanceLanguagesZhHant => 'Traditional Chinese';
  String get stepsAppearanceLanguagesKo => 'Korean';
  String get stepsAppearanceLanguagesEs => 'Spanish';
  String get stepsAppearanceLanguagesFr => 'French';
  String get stepsAppearanceLanguagesRu => 'Russian';
  String get stepsAppearanceLanguagesVi => 'Vietnamese';
  String get stepsAppearanceLanguagesId => 'Indonesian';
  String get stepsAppearanceLanguagesTh => 'Thai';
  String get stepsAppearanceLanguageCount => '{count} languages available';
  String get stepsAppearanceColorsCrimson => 'Crimson';
  String get stepsAppearanceColorsCoral => 'Coral';
  String get stepsAppearanceColorsTangerine => 'Tangerine';
  String get stepsAppearanceColorsMarigold => 'Marigold';
  String get stepsAppearanceColorsAmber => 'Amber';
  String get stepsAppearanceColorsLemon => 'Lemon';
  String get stepsAppearanceColorsLime => 'Lime';
  String get stepsAppearanceColorsEmerald => 'Emerald';
  String get stepsAppearanceColorsMint => 'Mint';
  String get stepsAppearanceColorsJade => 'Jade';
  String get stepsAppearanceColorsViridian => 'Viridian';
  String get stepsAppearanceColorsTeal => 'Teal';
  String get stepsAppearanceColorsTurquoise => 'Turquoise';
  String get stepsAppearanceColorsCyandefault => 'Cyan';
  String get stepsAppearanceColorsCerulean => 'Cerulean';
  String get stepsAppearanceColorsCobalt => 'Cobalt';
  String get stepsAppearanceColorsSapphire => 'Sapphire';
  String get stepsAppearanceColorsDenim => 'Denim';
  String get stepsAppearanceColorsIndigo => 'Indigo';
  String get stepsAppearanceColorsAmethyst => 'Amethyst';
  String get stepsAppearanceColorsViolet => 'Violet';
  String get stepsAppearanceColorsFuchsia => 'Fuchsia';
  String get stepsAppearanceColorsMagenta => 'Magenta';
  String get stepsAppearanceColorsRose => 'Rose';
  String get stepsAppearanceColorGroupsWarm => 'Warm & Fire';
  String get stepsAppearanceColorGroupsEarth => 'Earth & Flora';
  String get stepsAppearanceColorGroupsOcean => 'Ocean & Sky';
  String get stepsAppearanceColorGroupsRoyal => 'Royal & Bloom';
  String get stepsAppearanceResetToSignatureAiriCyan =>
      'Reset to signature Anima cyan';
  String
  get stepsAppearancePreventsRemoteCloudSyncFromOverwritingThisMachineSLanguageAndTheme =>
      'Prevents remote cloud sync from overwriting this machine\'s language and theme';
  String get stepsAppearanceNextHint => 'Continue to Experience Archetype';
  String get stepsExperienceLabel => 'Experience';
  String get stepsExperienceSubtitle => 'Interaction Archetype';
  String get stepsExperienceTitle => 'Interaction Archetypes';
  String get stepsExperienceDescription =>
      'Select a curated companion experience archetype. This dynamically customizes active modules and prunes unneeded steps.';
  String get stepsExperienceArchetypesQuietObserverTitle =>
      'The Quiet Observer';
  String get stepsExperienceArchetypesQuietObserverTag =>
      'Fastest · Minimalist';
  String get stepsExperienceArchetypesQuietObserverDescription =>
      'Ultra-fast, lightweight text companion. Avatar emotes on stage, has inner thoughts and deep memory, with zero audio, vision, or system overhead.';
  String get stepsExperienceArchetypesCasualCompanionTitle =>
      'The Casual Companion';
  String get stepsExperienceArchetypesCasualCompanionTag => 'Popular Choice';
  String get stepsExperienceArchetypesCasualCompanionDescription =>
      'The quintessential voice and visual companion. Natural speech (STT/TTS), chat photo perception (VLM), natural pacing, and long-term memory.';
  String get stepsExperienceArchetypesCreativeMuseTitle => 'The Creative Muse';
  String get stepsExperienceArchetypesCreativeMuseTag => 'Visual Focus';
  String get stepsExperienceArchetypesCreativeMuseDescription =>
      'Visual inspiration studio. Spoken voice, visual generation (Pollinations/ComfyUI), chat photo understanding, and expressive avatar morphs.';
  String get stepsExperienceArchetypesExecutiveCopilotTitle =>
      'The Executive Copilot';
  String get stepsExperienceArchetypesExecutiveCopilotTag => 'Productivity';
  String get stepsExperienceArchetypesExecutiveCopilotDescription =>
      'Focused productivity. Voice dialogue, desktop display perception, active window history, local filesystem MCP tools, and live web search.';
  String get stepsExperienceArchetypesAmbientRoommateTitle =>
      'The Ambient Roommate';
  String get stepsExperienceArchetypesAmbientRoommateTag =>
      'Proactive Presence';
  String get stepsExperienceArchetypesAmbientRoommateDescription =>
      'Living routine & presence. Spoken voice, ambient heartbeats, sleep schedule, quiet hours, and desktop screen awareness.';
  String get stepsExperienceArchetypesSwissArmyTitle =>
      'The Swiss Army Companion';
  String get stepsExperienceArchetypesSwissArmyTag => 'Most Steps · All-In-One';
  String get stepsExperienceArchetypesSwissArmyDescription =>
      'The flagship do-it-all: Voice STT/TTS, vision, screen watching, proactivity, artistry, tools & memory hierarchy.';
  String get stepsExperienceArchetypesQuietTitle => 'The Quiet Observer';
  String get stepsExperienceArchetypesQuietBadge => '⚡ Fastest · Minimalist';
  String get stepsExperienceArchetypesQuietSubtitle =>
      'Text, Expressions & Memory';
  String get stepsExperienceArchetypesQuietDescription =>
      'Zero audio overhead, avatar emotions, thinking pacing, and long-term memory.';
  String get stepsExperienceArchetypesCasualTitle => 'The Casual Companion';
  String get stepsExperienceArchetypesCasualBadge => '✨ Popular Choice';
  String get stepsExperienceArchetypesCasualSubtitle =>
      'Voice Dialogue & Vision';
  String get stepsExperienceArchetypesCasualDescription =>
      'Live speech transcription (STT), emotional voice (TTS), photo vision, natural pacing, and memory.';
  String get stepsExperienceArchetypesMuseTitle => 'The Creative Muse';
  String get stepsExperienceArchetypesMuseBadge => '🎨 Visual Focus';
  String get stepsExperienceArchetypesMuseSubtitle =>
      'Voice, Vision & Artistry';
  String get stepsExperienceArchetypesMuseDescription =>
      'Spoken dialogue, image generation (Pollinations/ComfyUI), chat vision, and expressive morphs.';
  String get stepsExperienceArchetypesCopilotTitle => 'The Executive Copilot';
  String get stepsExperienceArchetypesCopilotBadge => '💼 Productivity';
  String get stepsExperienceArchetypesCopilotSubtitle => 'Voice + Action Tools';
  String get stepsExperienceArchetypesCopilotDescription =>
      'Voice dialogue, desktop screen watching, local filesystem action tools, and live web search.';
  String get stepsExperienceArchetypesRoommateTitle => 'The Ambient Roommate';
  String get stepsExperienceArchetypesRoommateBadge => '🌙 Proactive Presence';
  String get stepsExperienceArchetypesRoommateSubtitle =>
      'Living Routine & Presence';
  String get stepsExperienceArchetypesRoommateDescription =>
      'Spoken voice, ambient heartbeats, sleep schedule, quiet hours, and screen awareness.';
  String get stepsExperienceArchetypesSwissarmyTitle =>
      'The Swiss Army Companion';
  String get stepsExperienceArchetypesSwissarmyBadge =>
      '🔥 Most Steps · All-In-One';
  String get stepsExperienceArchetypesSwissarmySubtitle =>
      'Full Autonomous Multimodal';
  String get stepsExperienceArchetypesSwissarmyDescription =>
      'The quintessential all-in-one companion. Hearing, neural voice, thinking pacing, 2-pass ACT emotions, screen watching, artistry, and cognitive memory.';
  String get stepsExperienceAdvancedToggle =>
      'Advanced: Customize Individual Modules';
  String get stepsExperienceAdvancedDescription =>
      'Toggle individual sensory and cognitive capabilities on or off.';
  String get stepsExperienceAdvancedModulesHearing =>
      'Hearing (Microphone Transcription)';
  String get stepsExperienceAdvancedModulesSpeech =>
      'Speech (Neural Voice Synthesis)';
  String get stepsExperienceAdvancedModulesThinking =>
      'Thinking (Pacing & Subconscious Asides)';
  String get stepsExperienceAdvancedModulesEmotions =>
      'Emotions (2-Pass ACT Expression Bridge)';
  String get stepsExperienceAdvancedModulesVision =>
      'Vision (Chat Photo Understanding)';
  String get stepsExperienceAdvancedModulesScreen =>
      'Screen (Desktop Perception & OCR)';
  String get stepsExperienceAdvancedModulesProactivity =>
      'Proactivity (Daily Schedule & Heartbeats)';
  String get stepsExperienceAdvancedModulesArtistry =>
      'Artistry (Image Generation & Director)';
  String get stepsExperienceAdvancedModulesMemory =>
      'Memory (Cognitive Memory Hierarchy)';
  String get stepsExperienceAdvancedModulesTools =>
      'Tools (Web Search & Desktop MCP)';
  String get stepsExperienceHideModules => 'Hide Modules';
  String get stepsExperienceCustomizeModules => 'Advanced: Customize Modules';
  String get stepsExperienceCompanionGreeting =>
      'Choose how you want to interact with your companion. Each archetype unlocks different capabilities.';
  String get stepsExperienceResetToPreset => 'Reset to Preset';
  String get stepsExperienceEnabledAvailableSteps =>
      '{length} modules enabled · {lengthValue} steps available (of {totalSteps})';
  String get stepsExperienceTrue => 'True';
  String get stepsExperienceFalse => 'False';
  String get stepsExperienceExtensiblePlugins => 'Extensible Plugins';
  String get stepsExperienceSoon => 'Soon';
  String get stepsExperienceDiscordBotCommunitySkillsTriggers =>
      'Discord bot, community skills & triggers';
  String get stepsExperienceModuleDefinitionsHearingTitle => 'Hearing';
  String get stepsExperienceModuleDefinitionsHearingDescription =>
      'Transcribe your voice to text using local or cloud engines.';
  String get stepsExperienceModuleDefinitionsSpeechTitle => 'Speech';
  String get stepsExperienceModuleDefinitionsSpeechDescription =>
      'Give your companion a voice with neural TTS.';
  String get stepsExperienceModuleDefinitionsThinkingTitle => 'Thinking';
  String get stepsExperienceModuleDefinitionsThinkingDescription =>
      'Natural conversational pacing and subconscious asides.';
  String get stepsExperienceModuleDefinitionsEmotionsTitle => 'Emotions';
  String get stepsExperienceModuleDefinitionsEmotionsDescription =>
      '2-pass ACT expression bridge for avatar emoting.';
  String get stepsExperienceModuleDefinitionsVisionTitle => 'Vision';
  String get stepsExperienceModuleDefinitionsVisionDescription =>
      'Understand images sent in chat via VLM.';
  String get stepsExperienceModuleDefinitionsScreenTitle => 'Screen';
  String get stepsExperienceModuleDefinitionsScreenDescription =>
      'Desktop perception and OCR for contextual awareness.';
  String get stepsExperienceModuleDefinitionsProactivityTitle => 'Proactivity';
  String get stepsExperienceModuleDefinitionsProactivityDescription =>
      'Ambient heartbeats, sleep schedule, and check-ins.';
  String get stepsExperienceModuleDefinitionsArtistryTitle => 'Artistry';
  String get stepsExperienceModuleDefinitionsArtistryDescription =>
      'Image generation via Pollinations, ComfyUI, or Replicate.';
  String get stepsExperienceModuleDefinitionsMemoryTitle => 'Memory';
  String get stepsExperienceModuleDefinitionsMemoryDescription =>
      '4-quadrant cognitive memory hierarchy.';
  String get stepsExperienceModuleDefinitionsToolsTitle => 'Tools';
  String get stepsExperienceModuleDefinitionsToolsDescription =>
      'Web search, desktop MCP, and generative motion.';
  String get stepsExperienceCapabilitiesHearingTitle =>
      'Voice Transcription (STT)';
  String get stepsExperienceCapabilitiesHearingDescription =>
      'Transcribe speech to text using cloud or local engines.';
  String get stepsExperienceCapabilitiesSpeechTitle => 'Neural Voice (TTS)';
  String get stepsExperienceCapabilitiesSpeechDescription =>
      'High-quality voice synthesis with multiple providers.';
  String get stepsExperienceCapabilitiesThinkingTitle =>
      'Conversational Pacing';
  String get stepsExperienceCapabilitiesThinkingDescription =>
      'Natural pauses, fillers, and subconscious asides.';
  String get stepsExperienceCapabilitiesEmotionsTitle =>
      'ACT Expression Bridge';
  String get stepsExperienceCapabilitiesEmotionsDescription =>
      'Map dialogue emotions to avatar facial expressions.';
  String get stepsExperienceCapabilitiesVisionTitle =>
      'Chat Photo Understanding';
  String get stepsExperienceCapabilitiesVisionDescription =>
      'Analyze and discuss images you share in chat.';
  String get stepsExperienceCapabilitiesScreenTitle => 'Desktop Perception';
  String get stepsExperienceCapabilitiesScreenDescription =>
      'Background screen watching with privacy controls.';
  String get stepsExperienceCapabilitiesProactivityTitle => 'Ambient Presence';
  String get stepsExperienceCapabilitiesProactivityDescription =>
      'Heartbeats, sleep schedule, and proactive check-ins.';
  String get stepsExperienceCapabilitiesArtistryTitle => 'Visual Generation';
  String get stepsExperienceCapabilitiesArtistryDescription =>
      'Pollinations, ComfyUI, Replicate image generation.';
  String get stepsExperienceCapabilitiesMemoryTitle => 'Cognitive Memory';
  String get stepsExperienceCapabilitiesMemoryDescription =>
      'STMM, LTMM, Eternal Thread, Dream State.';
  String get stepsExperienceCapabilitiesToolsTitle => 'External Tools';
  String get stepsExperienceCapabilitiesToolsDescription =>
      'Web search, filesystem MCP, generative motion.';
  String get stepsProfileLabel => 'User Profile';
  String get stepsProfileSubtitle => 'Who Are You?';
  String get stepsProfileTitle => 'Your Identity & Relationship';
  String get stepsProfileDescription =>
      'Tell your companion how to address you and what relationship dynamic you prefer.';
  String get stepsProfileUserNameLabel =>
      'What should your companion call you?';
  String get stepsProfileUserNamePlaceholder =>
      'e.g., Master, Alex, Senpai, Producer';
  String get stepsProfileUserNameHelp =>
      'Choose a name or title your companion will use when speaking to you.';
  String get stepsProfilePronounsLabel => 'Preferred Pronouns';
  String get stepsProfilePronounsPlaceholder =>
      'e.g., they/them, she/her, he/him';
  String get stepsProfilePronounsHe => 'Male';
  String get stepsProfilePronounsShe => 'Female';
  String get stepsProfilePronounsThey => 'Non-Binary';
  String get stepsProfilePronounsHelp =>
      'Select your preferred pronouns for natural conversation.';
  String get stepsProfileRelationshipLabel => 'Relationship Dynamic';
  String get stepsProfileRelationshipOptionsCompanion =>
      'Close Friend & Companion';
  String get stepsProfileRelationshipOptionsAssistant =>
      'Professional Assistant & Copilot';
  String get stepsProfileRelationshipOptionsRomantic =>
      'Affectionate & Romantic';
  String get stepsProfileRelationshipOptionsMentor => 'Mentor & Advisor';
  String get stepsProfileRelationshipOptionsStudent => 'Curious Apprentice';
  String get stepsProfileUserBioLabel => 'About You (Optional Context)';
  String get stepsProfileUserBioPlaceholder =>
      'Share your interests, hobbies, or daily routine so your companion can connect deeper.';
  String get stepsProfileUserBioHelp =>
      'Share a little about yourself so your companion can connect more deeply.';
  String get stepsProfileCompanionGreeting =>
      'Let your companion know who you are. This helps them address you naturally and tailor their personality.';
  String get stepsProfileQuickTemplates => 'Quick Templates';
  String get stepsProfileSelectTemplateHint =>
      'Pick a preset or customize your own.';
  String get stepsProfileYourProfile => 'Your Profile';
  String get stepsProfileNameInformation =>
      'This is how your companion will address you in conversation.';
  String get stepsProfilePronounsInformation =>
      'Your companion will use these pronouns when referring to you.';
  String get stepsProfileAboutYouInformation =>
      'Optional context about your interests, routine, or personality.';
  String get stepsProfileVisualPromptLabel => 'Visual Prompt (Optional)';
  String get stepsProfileVisualPromptHelp =>
      'Describe how you\'d like your companion to visualize you in generated artwork.';
  String get stepsProfileVisualPromptInformation =>
      'Used when your companion generates artwork featuring you.';
  String get stepsProfileVisualPromptHint =>
      'e.g., tall, short hair, casual clothes, warm smile';
  String get stepsProfileTemplateEditingHint =>
      'You can edit any field after selecting a template.';
  String get stepsProfileOptional => '(Optional)';
  String get stepsProfileSummaryDisplayName => 'Display Name';
  String get stepsProfileArchetypesCompanion => 'Friendly companion';
  String get stepsProfileArchetypesCreative => 'Creative partner';
  String get stepsProfileArchetypesProductive => 'Productivity focus';
  String get stepsProfileGenderMale => 'Male';
  String get stepsProfileGenderFemale => 'Female';
  String get stepsProfileGenderNonBinary => 'Non-Binary';
  String get stepsProfileGenderPreferNotToSay => 'Prefer not to say';
  String get stepsProfilePronounLabelsHe => 'he/him';
  String get stepsProfilePronounLabelsShe => 'she/her';
  String get stepsProfilePronounLabelsThey => 'they/them';
  String get stepsVesselLabel => 'Physical Vessel';
  String get stepsVesselSubtitle => 'Live2D / VRM Avatar Body';
  String get stepsVesselTitle => 'Choose a Physical Vessel';
  String get stepsVesselDescription =>
      'Select a 3D VRM avatar or Live2D model body for your companion.';
  String get stepsVesselFiltersAll => 'All Avatars';
  String get stepsVesselFiltersInstalled => 'Installed Only';
  String get stepsVesselFiltersDownloadable => 'Free Downloadable';
  String get stepsVesselFiltersVrm => '3D (VRM)';
  String get stepsVesselFiltersLive2d => '2D (Live2D)';
  String get stepsVesselFiltersSpine2d => '2D (Spine)';
  String get stepsVesselSearchPlaceholder => 'Search avatar vessels...';
  String get stepsVesselDownload => 'Download Vessel';
  String get stepsVesselDownloading => 'Downloading... {progress}%';
  String get stepsVesselInstalledBadge => 'Installed';
  String get stepsVesselLicense => 'License:';
  String get stepsVesselAuthor => 'Creator:';
  String get stepsVesselCompanionGreeting =>
      'Pick a body for your companion. You can choose from installed models or download new ones.';
  String get stepsVesselSelectedAvatar => 'Selected Vessel';
  String get stepsVesselDownloadBadge => 'Download';
  String get stepsVesselSelect => 'Select';
  String get stepsVesselBrowsing => 'Browsing';
  String get stepsVesselMountedValueAsCompanionVessel =>
      '{name} mounted as companion vessel';
  String get stepsVesselOpeningDownloadPageForValue =>
      'Opening download page for {name}...';
  String get stepsVesselImportingValue => 'Importing {name}...';
  String get stepsVesselLoadedAvatarValue => 'Loaded avatar: {name}';
  String get stepsVesselFailedToLoadAvatarValue =>
      'Failed to load avatar: {messageInvalidmodelfile}';
  String get stepsVesselInvalidModelFile => 'Invalid model file';
  String get stepsVesselVisualStyleDescriptor =>
      'Visual style descriptor for AI-generated artwork';
  String get stepsVesselSummarySelected => '{name} selected';
  String get stepsConsciousnessLabel => 'Consciousness';
  String get stepsConsciousnessSubtitle => 'Reasoning Engine (LLM)';
  String get stepsConsciousnessTitle => 'Consciousness & Reasoning Brain';
  String get stepsConsciousnessDescription =>
      'Connect the language model that powers your companion\'s thoughts, personality, and replies.';
  String get stepsConsciousnessTabsCloud => 'Cloud Providers (Recommended)';
  String get stepsConsciousnessTabsLocal => 'Local Engines (Offline & Private)';
  String get stepsConsciousnessProviderCardsGemini =>
      'Google Gemini (Free Tier)';
  String get stepsConsciousnessProviderCardsOpenrouter =>
      'OpenRouter (Universal)';
  String get stepsConsciousnessProviderCardsOpenai => 'OpenAI';
  String get stepsConsciousnessProviderCardsAnthropic => 'Anthropic Claude';
  String get stepsConsciousnessProviderCardsOllama => 'Ollama (Local)';
  String get stepsConsciousnessProviderCardsWebllm =>
      'WebLLM (In-Browser WebGPU)';
  String get stepsConsciousnessApiKey => 'API Key';
  String get stepsConsciousnessModel => 'Model Selection';
  String get stepsConsciousnessBaseUrl => 'Custom Endpoint URL';
  String get stepsConsciousnessVerify => 'Test Connection';
  String get stepsConsciousnessVerified => 'Connection Verified';
  String get stepsConsciousnessVerifyFailed => 'Connection Failed: {reason}';
  String get stepsPersonaLabel => 'Soul & Persona';
  String get stepsPersonaSubtitle => 'Personality Core';
  String get stepsPersonaTitle => 'Character Soul & Persona';
  String get stepsPersonaDescription =>
      'Select or customize the foundational identity, speech quirks, and backstory of your companion.';
  String get stepsPersonaPresetCardsAiri => 'Anima (Default Autonomous Spirit)';
  String get stepsPersonaPresetCardsCustom => 'Custom Character Card';
  String get stepsPersonaPresetCardsImport =>
      'Import Character Card (PNG / JSON)';
  String get stepsPersonaCharacterName => 'Companion Name';
  String get stepsPersonaPersonalitySummary => 'Personality Overview';
  String get stepsPersonaFirstMessage => 'Opening Greeting (Turn 0)';
  String get stepsPersonaFirstMessagePlaceholder =>
      'What will your companion say when the stage boots up?';
  String get stepsPersonaSpeechQuirks => 'Speech Quirks & Tone';
  String get stepsHearingLabel => 'Hearing';
  String get stepsHearingSubtitle => 'Voice Transcription (STT)';
  String get stepsHearingTitle => 'Hearing & Voice Recognition';
  String get stepsHearingDescription =>
      'Configure your microphone input, voice activity detection (VAD), and transcription engine.';
  String get stepsHearingMicSelect => 'Microphone Device';
  String get stepsHearingTestMic => 'Test Microphone';
  String get stepsHearingVadThreshold => 'Voice Detection Sensitivity';
  String get stepsHearingEnginesDeepgram =>
      'Deepgram Nova (Blazing Fast Cloud)';
  String get stepsHearingEnginesWhisper => 'Local Whisper (100% On-Device)';
  String get stepsHearingEnginesBrowser => 'Web Speech API (Zero-Config)';
  String get stepsHearingActiveMicrophoneInput => 'Active microphone input';
  String get stepsHearingAssistantMessage =>
      'Set up how your companion hears you. Choose a microphone and transcription engine.';
  String get stepsHearingMicrophone => 'Microphone';
  String get stepsHearingMicrophoneDescription =>
      'Select your audio input device for voice recognition.';
  String get stepsHearingSelectAnAudioInputDevice =>
      'Select an audio input device';
  String get stepsHearingDefaultMicrophoneInput => 'Default Microphone Input';
  String get stepsHearingWebSpeechApi => 'Web Speech API';
  String get stepsHearingLocalWhisper => 'Local Whisper (WebGPU)';
  String get stepsHearingLocalWhisperDescription =>
      'Runs entirely on your device using WebGPU acceleration.';
  String get stepsHearingWhisperWebgpuModel => 'Whisper WebGPU Model';
  String
  get stepsHearingWhisperModelShardIsCachedResidentInMemoryReadyToTranscribe =>
      'Model shard cached in memory — ready to transcribe';
  String
  get stepsHearingLargerModelsOfferHigherAccuracySmallerModelsDownloadFasterWithLessV =>
      'Larger models offer higher accuracy; smaller models download faster with less VRAM';
  String get stepsHearingSelectATranscriptionModel =>
      'Select a transcription model';
  String get stepsHearingDownloadModel => 'Download Model';
  String get stepsHearingDownloading => 'Downloading...';
  String get stepsHearingDownloadRequired => 'Download required';
  String get stepsHearingDownloadHint =>
      'Model will be downloaded and cached for offline use.';
  String get stepsHearingReDownload => 'Re-download';
  String get stepsHearingRetryDownload => 'Retry Download';
  String get stepsHearingDownloadCancel => 'Cancel';
  String get stepsHearingDownloadOutOfMemory =>
      'Out of memory — try a smaller model';
  String get stepsHearingDownloadFailedOrConnectionInterrupted =>
      'Download failed or connection interrupted';
  String get stepsHearingNoModel => 'No model selected';
  String get stepsHearingNoEngine => 'No engine selected';
  String get stepsHearingVerified => 'Verified';
  String get stepsHearingEarVerified => 'Ear Verified';
  String get stepsHearingEarVerifiedReadyToProceed =>
      'Ear verified — ready to proceed';
  String get stepsHearingListening => 'Listening...';
  String get stepsHearingStartListeningTest => 'Start Listening Test';
  String get stepsHearingTesting => 'Testing...';
  String get stepsHearingHeardFinishing => 'Heard — finishing...';
  String get stepsHearingHearingFinishing => 'Hearing — finishing...';
  String get stepsHearingHearingYou => 'Hearing you...';
  String get stepsHearingFinalTranscription => 'Final Transcription';
  String get stepsHearingRecognizedSpeech => 'Recognized Speech';
  String get stepsHearingSpeakNow => 'Speak now...';
  String get stepsHearingSpeakIntoYourMicrophoneNextUnlocksOnceWeHearYou =>
      'Speak into your microphone — next step unlocks once we hear you';
  String
  get stepsHearingNoTranscriptionYetStartTheTestAndSpeakIntoYourMicrophone =>
      'No transcription yet — start the test and speak into your microphone';
  String get stepsHearingMicrophoneAccessRequired =>
      'Microphone access required';
  String
  get stepsHearingClickBelowToGrantMicrophonePermissionInYourBrowserApp =>
      'Click below to grant microphone permission in your browser/app';
  String get stepsHearingGrantAccess => 'Grant Access';
  String get stepsHearingStartTestHint => 'Click to begin microphone test';
  String get stepsHearingStopTest => 'Stop Test';
  String get stepsHearingReadyToTest => 'Ready to test';
  String get stepsHearingListeningCheck => 'Listening Check';
  String get stepsHearingListeningCheckDescription =>
      'Speak naturally — we\'ll show the live transcription';
  String get stepsHearingSpeechRecognition => 'Speech Recognition';
  String get stepsHearingKeyDetected => 'Key detected';
  String get stepsHearingPushToTalkTriggerKey => 'Push-to-Talk Trigger Key';
  String get stepsHearingHotkeyOptionsScrollLabel => 'Scroll Lock';
  String get stepsHearingHotkeyOptionsCapsLabel => 'Caps Lock';
  String get stepsHearingHotkeyOptionsNumLabel => 'Num Lock';
  String get stepsHearingPickALockKeyToToggleTheMicrophoneHandsFree =>
      'Pick a lock key to toggle the microphone hands-free';
  String get stepsHearingRescanAudioDevices => 'Rescan Audio Devices';
  String get stepsHearingBrowserRecognitionDescription =>
      'Zero-config browser speech recognition (online)';
  String get stepsHearingCloudRemoteEnginesApiKeyRequired =>
      'Cloud/remote engines require API key';
  String get stepsHearingBuiltIn => 'Built-in';
  String get stepsHearingProcessedOnDevice => 'Processed on device';
  String get stepsHearingWebgpuOffline => 'WebGPU Offline';
  String get stepsHearingPricing => 'Pricing';
  String get stepsHearingProviderModelLabel => 'Model';
  String get stepsHearingProviderFallbackName => 'Provider';
  String get stepsHearingFiltersAll => 'All';
  String get stepsHearingFiltersCloud => 'Cloud';
  String get stepsHearingFiltersFree => 'Free';
  String get stepsHearingFiltersLocal => 'Local';
  String get stepsHearingFiltersPaid => 'Paid';
  String get stepsHearingValueConnected => '{nameProvider} connected';
  String
  get stepsHearingMessagesNoTranscriptionReturnedFromProviderPleaseCheckMicrophoneInputVolumeA =>
      'No transcription returned from provider. Please check microphone input volume.';
  String get stepsHearingVerificationMicrophoneUnavailable =>
      'Microphone unavailable';
  String get stepsHearingCheckFailed => 'Check failed';
  String get stepsSpeechLabel => 'Speech';
  String get stepsSpeechSubtitle => 'Neural Voice Studio (TTS)';
  String get stepsSpeechTitle => 'Speech & Voice Synthesis';
  String get stepsSpeechDescription =>
      'Give your companion a voice. Choose neural cloud voices or private on-device synthesis.';
  String get stepsSpeechVoiceCardsKokoro => 'Kokoro TTS (Local WebGPU / WASM)';
  String get stepsSpeechVoiceCardsElevenlabs =>
      'ElevenLabs (Ultra-Realistic Cloud)';
  String get stepsSpeechVoiceCardsAzure => 'Azure Cognitive Speech';
  String get stepsSpeechVoiceCardsEdge => 'Edge TTS (Free Cloud)';
  String get stepsSpeechVoiceSelect => 'Voice Timbre';
  String get stepsSpeechPreviewVoice => 'Listen to Voice Sample';
  String get stepsSpeechPitch => 'Voice Pitch';
  String get stepsSpeechSpeed => 'Speaking Rate';
  String get stepsThinkingLabel => 'Thinking';
  String get stepsThinkingSubtitle => 'Pacing & Subconscious Asides';
  String get stepsThinkingTitle => 'Thinking & Conversational Pacing';
  String get stepsThinkingDescription =>
      'Configure thinking pauses, dynamic fillers, and subconscious spoken asides during reasoning.';
  String get stepsThinkingPresetsSnappyTitle => 'Snappy';
  String get stepsThinkingPresetsSnappyDescription =>
      'Ultra-fast 200ms responses with instant direct replies. Minimum thinking latency.';
  String get stepsThinkingPresetsBalancedTitle => 'Balanced';
  String get stepsThinkingPresetsBalancedDescription =>
      'Natural human conversational rhythm with adaptive conversational fillers for complex answers.';
  String get stepsThinkingPresetsDeepCotTitle => 'Deep CoT';
  String get stepsThinkingPresetsDeepCotDescription =>
      'Extended chain-of-thought contemplation with rich dynamic spoken asides while thinking.';
  String get stepsThinkingSubconsciousAsides =>
      'Subconscious Spoken Asides (Needle 2 WASM)';
  String get stepsThinkingAsidesDescription =>
      'Permit companion to vocalize inner train-of-thought mutterings while generating complex answers.';
  String get stepsEmotionsLabel => 'Emotions';
  String get stepsEmotionsSubtitle => '2-Pass ACT Expression Bridge';
  String get stepsEmotionsTitle => 'Emotions & The ACT Bridge';
  String get stepsEmotionsDescription =>
      'Connect emotional cues from dialogue to avatar facial morphs and body motions.';
  String get stepsEmotionsPass1Title => 'Pass 1: Expression Extraction';
  String get stepsEmotionsPass1Desc =>
      'Normalize model expressions into canonical <|ACT:*|> tokens.';
  String get stepsEmotionsPass2Title => 'Pass 2: Actor Directives';
  String get stepsEmotionsPass2Desc =>
      'System prompt instructions that teach the character when and how to emote.';
  String get stepsEmotionsLiveExpressionTest => 'Live Expression Test';
  String get stepsEmotionsTestExpressionsHappy => 'Joy / Happy';
  String get stepsEmotionsTestExpressionsFlustered => 'Flustered / Blush';
  String get stepsEmotionsTestExpressionsThinking => 'Contemplating';
  String get stepsEmotionsTestExpressionsSurprised => 'Surprised';
  String get stepsEmotionsTestExpressionsWink => 'Playful Wink';
  String get stepsEmotionsCompanionGreeting =>
      'Configure how your companion expresses emotions through their avatar.';
  String get stepsEmotionsHeading => 'Emotions & The ACT Bridge';
  String get stepsEmotionsChangesAutomaticallySavedToCompanionDraft =>
      'Changes automatically saved to companion draft';
  String get stepsVisionLabel => 'Vision';
  String get stepsVisionSubtitle => 'Chat Photo & Image Analysis';
  String get stepsVisionTitle => 'Visual Perception (Chat VLM)';
  String get stepsVisionDescription =>
      'Enable your companion to inspect, understand, and react to images you send in chat.';
  String get stepsVisionTabsLocal => 'Local & Offline';
  String get stepsVisionTabsLocalBadge => 'Air-Gapped';
  String get stepsVisionTabsCustom => 'Cloud Providers';
  String get stepsVisionEngineTitle => 'Vision Analysis Model';
  String get stepsVisionTestImage => 'Test Visual Perception';
  String get stepsVisionTestPrompt =>
      'Upload an image to verify companion visual understanding.';
  String get stepsVisionPerceptionAccuracy => 'Perception Latency & Accuracy';
  String get stepsScreenLabel => 'Screen';
  String get stepsScreenSubtitle => 'Desktop Screen Watching';
  String get stepsScreenTitle => 'Desktop Screen Watching';
  String get stepsScreenDescription =>
      'Allow your companion to see your screen in the background and offer timely observations.';
  String get stepsScreenDeliveryModeTitle => 'Notification Delivery Mode';
  String get stepsScreenDeliveryModeVoiceAndBubble =>
      'Voice & Bubble (Full Presence)';
  String get stepsScreenDeliveryModeBubbleOnly =>
      'Bubble Only (Quiet Notification)';
  String get stepsScreenDeliveryModeVoiceOnly => 'Voice Only';
  String get stepsScreenDeliveryModeMuted => 'Muted (Context-Only Observation)';
  String get stepsScreenSalienceGateTitle => 'Salience Filter';
  String get stepsScreenSalienceGateOcr => 'Lightweight OCR (Ultra-low CPU)';
  String get stepsScreenSalienceGateVlm => 'Visual VLM Analysis';
  String get stepsScreenPrivacyExclusions =>
      'Privacy Blacklist (Exclude Banking, Passwords & Private Windows)';
  String get stepsScreenStatus => 'Status';
  String get stepsScreenEnabled => 'Enabled';
  String get stepsScreenPaused => 'Paused';
  String get stepsScreenScreenWatchingActive => 'Screen Watching Active';
  String get stepsScreenWatcherPaused => 'Watcher Paused';
  String get stepsScreenEventDrivenPush => 'Event-Driven Push';
  String get stepsScreenScreenSamplingCadence => 'Screen Sampling Cadence';
  String get stepsScreenReactionDeliveryMode => 'Reaction Delivery Mode';
  String get stepsScreenReactionModesVoiceandbubbleTitle => 'Voice & Bubble';
  String get stepsScreenReactionModesVoiceandbubbleBadge => 'Full Presence';
  String get stepsScreenReactionModesVoiceandbubbleDesc =>
      'Companion speaks reactions and shows a chat bubble';
  String get stepsScreenReactionModesBubbleonlyTitle => 'Bubble Only';
  String get stepsScreenReactionModesBubbleonlyBadge => 'Quiet Notification';
  String get stepsScreenReactionModesBubbleonlyDesc =>
      'Silent chat bubble only, no voice';
  String get stepsScreenReactionModesVoiceonlyTitle => 'Voice Only';
  String get stepsScreenReactionModesVoiceonlyBadge => 'Voice Only';
  String get stepsScreenReactionModesVoiceonlyDesc =>
      'Companion speaks reactions without a visible bubble';
  String get stepsScreenReactionModesMutedTitle => 'Muted';
  String get stepsScreenReactionModesMutedBadge => 'Context Only';
  String get stepsScreenReactionModesMutedDesc =>
      'Observations added to context only, no notifications';
  String get stepsScreenPerceptionEngineTier => 'Perception Engine Tier';
  String get stepsScreenVisionTiersLightweightTitle => 'Lightweight OCR';
  String get stepsScreenVisionTiersLightweightVram => 'Ultra-low CPU';
  String get stepsScreenVisionTiersLightweightDesc =>
      'Fast text extraction via OCR, minimal resource usage';
  String get stepsScreenVisionTiersMoondreamTitle => 'Moondream VLM';
  String get stepsScreenVisionTiersMoondreamVram => '~2 GB VRAM';
  String get stepsScreenVisionTiersMoondreamDesc =>
      'Full visual understanding with Moondream 2B model';
  String get stepsScreenHowReactionsArePresented =>
      'How reactions are presented';
  String get stepsScreenScreenPerceptionVisualPush =>
      'Screen Perception (Visual Push)';
  String
  get stepsScreenEnableBackgroundDesktopFrameCapturesPromotesSignificantVisualDifferenc =>
      'Enable background desktop frame captures. Promotes significant visual differences to companion awareness.';
  String get stepsProactivityLabel => 'Proactivity';
  String get stepsProactivitySubtitle => 'Daily Schedule & Heartbeats';
  String get stepsProactivityTitle => 'Ambient Routine & Proactivity';
  String get stepsProactivityDescription =>
      'Set up autonomous check-ins, bedtime quiet hours, and daily greetings.';
  String get stepsProactivityHeartbeats => 'Autonomous Ambient Heartbeats';
  String get stepsProactivityHeartbeatsDesc =>
      'Companion can proactively start conversations after periods of silence.';
  String get stepsProactivityQuietHours => 'Quiet Hours / Bedtime Routine';
  String get stepsProactivityQuietHoursDesc =>
      'Companion enters sleep mode during selected hours (no unsolicited voice alerts).';
  String get stepsProactivityScheduleFrom => 'Sleep From';
  String get stepsProactivityScheduleTo => 'Wake Up At';
  String get stepsProactivityCompanionGreeting =>
      'Set up your companion\'s daily routine — sleep schedule, proactive check-ins, and screen awareness.';
  String get stepsProactivityBehaviorTitle => 'Proactivity Behavior';
  String get stepsProactivityBehaviorOnDemandActive => 'On-Demand Active';
  String get stepsProactivityBehaviorOnDemandDescription =>
      'Companion only acts when you initiate. No background activity.';
  String get stepsProactivityBehaviorScreenBehavior => 'Screen Behavior';
  String get stepsProactivityBehaviorQuietTitle => 'Quiet Awareness';
  String get stepsProactivityBehaviorQuietDescription =>
      'Companion observes silently, adds context to memory, never interrupts.';
  String get stepsProactivityBehaviorCommentTitle => 'Commentary Mode';
  String get stepsProactivityBehaviorCommentDescription =>
      'Companion voices observations and reactions to screen activity.';
  String get stepsProactivityBehaviorCommentDelivery => 'Comment Delivery';
  String get stepsProactivityBehaviorCommentDeliveryHint =>
      'How should companions deliver screen comments?';
  String get stepsProactivityBehaviorCheckInFrequency => 'Check-In Frequency';
  String get stepsProactivityBehaviorScheduleHint =>
      'When should companion check in?';
  String get stepsProactivityBehaviorFineTuneHint =>
      'Fine-tune these later in Settings → Proactivity';
  String get stepsProactivityBehaviorFineTuneLater => 'Fine-tune later';
  String get stepsProactivityExpectationsTitle => 'What to Expect';
  String get stepsProactivityExpectationsOnDemandTitle => 'On-Demand Only';
  String get stepsProactivityExpectationsOnDemand =>
      'Companion waits for you to start conversations';
  String get stepsProactivityExpectationsPeriodicTitle => 'Periodic Check-Ins';
  String get stepsProactivityExpectationsCommentTitle => 'Screen Commentary';
  String get stepsProactivityExpectationsQuietTitle => 'Quiet Observation';
  String get stepsProactivityExpectationsBothTitle =>
      'Both Heartbeats & Screen';
  String get stepsProactivityExpectationsVoiceAndBubble => 'Voice + Bubble';
  String get stepsProactivityExpectationsBubbleOnly => 'Bubble Only';
  String get stepsProactivityExpectationsVoiceOnly => 'Voice Only';
  String get stepsProactivityExpectationsScreenComments => 'Screen Comments';
  String get stepsProactivityExpectationsScreenQuiet => 'Screen Quiet';
  String get stepsProactivityExpectationsCheckIns => 'Check-Ins';
  String get stepsProactivityExpectationsNoBackground =>
      'No Background Activity';
  String get stepsProactivityInteractionChoicesHeartbeats =>
      'Ambient Heartbeats';
  String get stepsProactivityInteractionChoicesScreen => 'Screen Awareness';
  String get stepsProactivityInteractionChoicesBoth => 'Heartbeats + Screen';
  String get stepsProactivityDeliveryOptionsVoiceAndBubble => 'Voice & Bubble';
  String get stepsProactivityDeliveryOptionsBubbleOnly => 'Bubble Only';
  String get stepsProactivityDeliveryOptionsVoiceOnly => 'Voice Only';
  String get stepsProactivitySourcesTitle => 'Screen Sources';
  String get stepsProactivitySourcesDisplays => 'Displays';
  String get stepsProactivitySourcesApplications => 'Applications';
  String get stepsProactivitySourcesChoose => 'Choose';
  String get stepsProactivitySourcesPrimaryDisplay => 'Primary Display';
  String get stepsProactivitySourcesRefresh => 'Refresh';
  String get stepsProactivitySourcesSettings => 'Settings';
  String get stepsProactivitySourcesVirtualScreen => 'Virtual Screen';
  String get stepsProactivitySourcesNoWindows => 'No windows available';
  String get stepsProactivitySourcesPermissionNeeded => 'Permission needed';
  String get stepsProactivityAnalysisTitle => 'Screen Analysis Engine';
  String get stepsProactivityAnalysisProcessingLocation =>
      'Processing Location';
  String get stepsProactivityAnalysisLocalTitle => 'Local (Moondream)';
  String get stepsProactivityAnalysisLocalDescription =>
      'Runs on-device via WebGPU. Private, no cloud calls.';
  String get stepsProactivityAnalysisExternalTitle => 'External API';
  String get stepsProactivityAnalysisExternalDescription =>
      'Cloud VLM for richer understanding (requires API key).';
  String get stepsProactivityAnalysisExternalActive => 'Active';
  String get stepsProactivityAnalysisExternalUnconfigured => 'Unconfigured';
  String get stepsProactivityAnalysisLightweightTitle => 'Lightweight OCR';
  String get stepsProactivityAnalysisLightweightDescription =>
      'Fast text-only extraction, minimal resources.';
  String get stepsProactivityAnalysisMoondreamTitle => 'Moondream VLM';
  String get stepsProactivityAnalysisMoondreamDescription =>
      'Full visual understanding (~2 GB VRAM).';
  String get stepsProactivityAnalysisNotDownloaded => 'Not Downloaded';
  String get stepsProactivityAnalysisDownloading => 'Downloading...';
  String get stepsProactivityAnalysisDownloaded => 'Downloaded';
  String get stepsProactivityAnalysisDownload => 'Download';
  String get stepsProactivityAnalysisDownloadSuccess => 'Download successful';
  String get stepsProactivityAnalysisDownloadFailure =>
      'Download failed: {error}';
  String get stepsProactivityCheckInMinutes => 'Check-In Every (minutes)';
  String get stepsProactivitySetUpLater => 'Set Up Later';
  String get stepsProactivityAdjustLater => 'Adjust Later';
  String get stepsArtistryLabel => 'Artistry';
  String get stepsArtistrySubtitle => 'Image Journal (Deprecated)';
  String get stepsArtistryTitle => 'Artistry is deprecated';
  String get stepsArtistryDescription => 'Image generation has been disabled.';
  String get stepsArtistryDeprecatedTitle => 'Image generation is deprecated';
  String get stepsArtistryDeprecatedNotice =>
      'Image generation is deprecated and disabled. Existing generated images remain available in the image journal; future image control targets an external SAI integration.';
  String get stepsArtistryDeprecatedPreserved =>
      'Your existing Artistry settings are preserved and were not reset.';
  String get stepsArtistryEnginesPollinations =>
      'Pollinations AI (100% Free & Zero-Config)';
  String get stepsArtistryEnginesComfyui =>
      'ComfyUI (Local Node http://127.0.0.1:8188)';
  String get stepsArtistryEnginesDisabled => 'Disable Art Generation';
  String get stepsArtistryStyleChips => 'Visual Aesthetic Styles';
  String get stepsArtistryPreviewButton => 'Generate Test Artwork';
  String get stepsArtistryAutonomousDirector =>
      'Autonomous Director (Allows companion to paint during dialogue)';
  String get stepsArtistryAssistantMessage =>
      'Give your companion the power to create visual art. Choose a provider and configure the director.';
  String get stepsArtistryImageGeneration => 'Image Generation';
  String get stepsArtistryProvidersPollinationsSecondary =>
      'Free cloud generation, no API key needed';
  String get stepsArtistryProvidersPollinationsBadge => '100% Free';
  String get stepsArtistryProvidersComfyuiSecondary =>
      'Local workflows on localhost:8188 or WSL';
  String get stepsArtistryProvidersComfyuiBadge => 'Local WebGPU';
  String get stepsArtistryProvidersReplicateSecondary =>
      'High-res LoRAs, FLUX, specialized checkpoints';
  String get stepsArtistryProvidersReplicateBadge => 'Cloud API';
  String get stepsArtistryProvidersNoneShortName => 'None';
  String get stepsArtistryProvidersNoneSecondary =>
      'Disable all image generation';
  String get stepsArtistryProvidersNoneBadge => 'Disabled';
  String get stepsArtistryModelsFreeRouter => 'Free Router (Auto-select)';
  String get stepsArtistryWorkflowEmpty => 'No workflow loaded';
  String get stepsArtistryWorkflowOption => '{name} ({count} params)';
  String get stepsArtistryWorkflowLabel => 'ComfyUI Workflow';
  String get stepsArtistryWorkflowHint =>
      'Load a workflow JSON to expose custom parameters';
  String get stepsArtistryUploadWorkflowApiJson => 'Upload workflow_api.json';
  String get stepsArtistryConnectionConnected => 'Connected — {gpu} ({vram})';
  String get stepsArtistryConnectionConnectedLabel => 'Connected';
  String get stepsArtistryConnectionFallbackGpu => 'GPU detected';
  String get stepsArtistryConnectionVram => 'VRAM: {size}';
  String get stepsArtistryMessagesConnectedValue => '{value0}';
  String get stepsArtistryMessagesFailedValue => 'Failed: {value0}';
  String get stepsArtistryMessagesInvalidJsonValue => 'Invalid JSON: {value0}';
  String get stepsArtistryServiceDescription =>
      'ComfyUI lets you run custom Stable Diffusion workflows locally.';
  String get stepsArtistryDirectorLabel => 'Autonomous Director';
  String get stepsArtistryDirectorDescription =>
      'When enabled, your companion can spontaneously generate images during conversation based on context.';
  String get stepsArtistryEvaluationTriggerMode => 'Evaluation Trigger Mode';
  String get stepsArtistryUserInput => 'User Input';
  String get stepsArtistryUserLlmReplyDirector => 'User → LLM Reply → Director';
  String
  get stepsArtistryEvaluatesUserSIncomingMessageImmediatelyBeforeTheCompanionSpeaks =>
      'Evaluates user\'s incoming message immediately before the companion speaks';
  String get stepsArtistryWhenCreateImages => 'When to Create Images';
  String get stepsArtistryCompanionCreation => 'Companion Creation';
  String get stepsArtistryCompanionCreationDescription =>
      'Your companion can create artwork autonomously during dialogue.';
  String get stepsArtistryCompanionReactionDefault =>
      'Companion Reaction (Default)';
  String get stepsArtistryImpactFocus => 'Impact Focus';
  String get stepsArtistryPromptFocus => 'Prompt Focus';
  String get stepsArtistryStyleDescription =>
      'Visual style presets for generated artwork';
  String get stepsArtistryShinkaiSky => 'Shinkai Sky';
  String get stepsArtistryGhibliMeadow => 'Ghibli Meadow';
  String get stepsArtistryCozyCafe => 'Cozy Cafe';
  String get stepsArtistryCyberpunkNeon => 'Cyberpunk Neon';
  String get stepsArtistryEGMasterpieceBestQuality1girlBlueEyes =>
      'e.g., masterpiece, best quality, 1girl, blue eyes...';
  String get stepsArtistryAddAestheticLabel => 'Add Aesthetic';
  String get stepsArtistryPollinationsApiKeyPollenToken =>
      'Pollinations API Key (Pollen Token)';
  String get stepsArtistryLeaveBlankFor100FreeModeOrEnterTokenForFluxGrok =>
      'Leave blank for 100% free mode, or enter token for FLUX/Grok access';
  String get stepsArtistryGoogleAiStudioApiKey => 'Google AI Studio API Key';
  String get stepsArtistryReplicateApiToken => 'Replicate API Token';
  String get stepsArtistryResetAvatar => 'Reset Avatar';
  String get stepsArtistryResetToPersonaTags => 'Reset to Persona Tags';
  String get stepsArtistrySynthesizerModel => 'Synthesizer Model';
  String get stepsArtistryTest => 'Test';
  String get stepsArtistryCharacterStyle => 'Character Style';
  String get stepsArtistryComfyServerLabel => 'ComfyUI Server';
  String get stepsArtistryOptional => 'Optional';
  String get stepsMemoryLabel => 'Memory';
  String get stepsMemorySubtitle => 'Cognitive Memory Hierarchy';
  String get stepsMemoryTitle => 'The 4 Temporal Memory Quadrants';
  String get stepsMemoryDescription =>
      'Explore how your companion builds, preserves, and consolidates memories over time.';
  String get stepsMemoryQuadrantsStmmTitle =>
      'Short-Term Working Memory (STMM)';
  String get stepsMemoryQuadrantsStmmDesc =>
      'Daily summaries and rolling conversational context buffers.';
  String get stepsMemoryQuadrantsLtmmTitle => 'Sacred Text Journal (LTMM)';
  String get stepsMemoryQuadrantsLtmmDesc =>
      'Permanent, immutable milestones and key facts recorded in local vector storage.';
  String get stepsMemoryQuadrantsEternalThreadTitle =>
      'Eternal Thread (Lifetime Relational Graph)';
  String get stepsMemoryQuadrantsEternalThreadDesc =>
      'Evolving distillation of relationship dynamics, trust levels, and shared lore.';
  String get stepsMemoryQuadrantsDreamingTitle =>
      'Dream State Consolidation (DRMM & Echo Chips)';
  String get stepsMemoryQuadrantsDreamingDesc =>
      'Nightly consolidation worker synthesizing emotional anchors and resolving contradictions.';
  String get stepsMemoryCompanionGreeting =>
      'Your companion remembers. Configure how they retain and recall your shared journey.';
  String get stepsMemoryRecentContextTitle => 'Recent Context (STMM)';
  String get stepsMemoryRecentContextDescription =>
      'Rolling summary of recent conversation turns. Kept in working memory for immediate recall.';
  String get stepsMemoryRecentContextWindow => 'Context Window';
  String get stepsMemoryRecentContextWindowHint =>
      'How many days of conversation to keep in active memory';
  String get stepsMemoryPersonalJournalTitle => 'Personal Journal (LTMM)';
  String get stepsMemoryPersonalJournalDescription =>
      'Immutable append-only log of significant moments, facts, and milestones.';
  String get stepsMemoryPersonalJournalAppendOnly =>
      'Append-only — entries are never modified or deleted';
  String get stepsMemorySharedHistoryTitle => 'Shared History (Eternal Thread)';
  String get stepsMemorySharedHistoryDescription =>
      'Continuous distillation of your relationship — trust, bonds, and shared experiences.';
  String get stepsMemorySharedHistorySummary =>
      'Lifetime relational graph distilled from every interaction';
  String get stepsMemoryQuietReflectionTitle =>
      'Quiet Reflection (Dream State)';
  String get stepsMemoryQuietReflectionDescription =>
      'Nightly consolidation synthesizing emotional anchors and resolving contradictions.';
  String get stepsMemoryQuietReflectionIdle => 'Idle — runs during quiet hours';
  String get stepsMemorySetupTitle => 'Memory Setup';
  String get stepsMemorySetupRecentContext => 'Recent Context';
  String get stepsMemorySetupDisabled => 'Disabled';
  String get stepsMemoryStmmTiersMinimalTitle => 'Minimal (1 day)';
  String get stepsMemoryStmmTiersMinimalDescription =>
      'Single-day rolling buffer';
  String get stepsMemoryStmmTiersStandardTitle => 'Standard (7 days)';
  String get stepsMemoryStmmTiersStandardDescription =>
      'Week-long conversational context';
  String get stepsMemoryStmmTiersExtendedTitle => 'Extended (30 days)';
  String get stepsMemoryStmmTiersExtendedDescription =>
      'Month-long deep context';
  String get stepsMemoryWindowOneDay => '1 day';
  String get stepsMemoryWindowDays => '{count} days';
  String get stepsToolsLabel => 'Tools';
  String get stepsToolsSubtitle => 'Automation & Desktop MCP';
  String get stepsToolsTitle => 'Automation, MCP & External Tools';
  String get stepsToolsDescription =>
      'Supercharge your companion with real-time web search and desktop system capabilities.';
  String get stepsToolsWebSearchTitle => 'Live Web Search (DuckDuckGo / Brave)';
  String get stepsToolsWebSearchDesc =>
      'Allows your companion to look up real-time news, documentation, and weather without API keys.';
  String get stepsToolsDesktopMcpTitle =>
      'Model Context Protocol (Desktop Filesystem)';
  String get stepsToolsDesktopMcpDesc =>
      'Read/write workspace files and execute permitted developer scripts locally.';
  String get stepsToolsMotionGenTitle => 'Generative 3D Motion (FlowMDM)';
  String get stepsToolsMotionGenDesc =>
      'Generate custom 3D avatar animations and VRMA clips on the fly.';
  String get stepsToolsGreeting =>
      'Equip your companion with external capabilities — web search, filesystem access, and generative motion.';
  String get stepsToolsPreWarmDownloadEngine => 'Pre-warm Download Engine';
  String get stepsToolsPreWarmedCached => 'Pre-warmed & Cached';
  String get stepsToolsDownloadingShardsValue =>
      'Downloading shards... {percentage15}%';
  String get stepsToolsHint =>
      'These tools expand what your companion can do beyond conversation.';
  String get stepsToolsFooterToolsEnabled => '{count} tool(s) enabled';
  String get stepsToolsSectionsWebSearch => 'Web Search';
  String get stepsToolsSectionsDesktopMcp => 'Desktop MCP';
  String get stepsToolsSectionsMotionGen => 'Generative Motion';
  String get stepsFinaleLabel => 'Stage Finale';
  String get stepsFinaleSubtitle => 'Pre-Flight Readiness & Launch';
  String get stepsFinaleTitle => 'Pre-Flight Honesty Matrix';
  String get stepsFinaleDescription =>
      'Review your companion\'s operational status across the 4 foundational stage pillars.';
  String get stepsFinalePillarsAudio => 'Audio Input & Hearing';
  String get stepsFinalePillarsReasoning => 'Consciousness & Reasoning Core';
  String get stepsFinalePillarsSpeech => 'Voice Synthesis Engine';
  String get stepsFinalePillarsAvatar => 'Avatar Vessel & Stage Driver';
  String get stepsFinaleStatusReady => 'Ready';
  String get stepsFinaleStatusConfigured => 'Configured';
  String get stepsFinaleStatusOptional => 'Optional / Skipped';
  String get stepsFinaleStatusActionRequired => 'Action Required';
  String get stepsFinaleGreetingCard => 'Opening Dialogue Preview (Turn 0)';
  String get stepsFinaleLaunchButton => 'Launch Anima Stage';
  String get stepsFinaleLaunching => 'Launching Stage...';
  String get quickStartTitle => '60-Second Quick Start';
  String get quickStartSubtitle =>
      'Express companion setup using zero-config defaults.';
  String get quickStartCompanionName => 'Companion Name';
  String get quickStartVessel => 'Vessel Body';
  String get quickStartBrain => 'Consciousness Brain';
  String get quickStartVoice => 'Voice Profile';
  String get quickStartLaunch => 'Complete Setup & Launch';
}
