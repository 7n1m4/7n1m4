// SPDX-License-Identifier: MIT

/// Atomic starter-card commit for the V3 first-run flow.
///
/// One daemon verb (`onboarding.commit_starter`) creates the card and writes
/// `onboarding/v3-completed` in a single transaction. A failure anywhere in
/// that commit rolls back both writes, so the next launch reopens the wizard
/// instead of dropping the user onto a stage with no companion or stranding
/// an orphan card beside an unset completion flag.
library;

import '../../daemon_client/daemon_client.dart';
import '../../features/onboarding/draft_store.dart';
import '../../features/providers/provider_policy.dart';
import 'onboarding_rules.dart';
import 'starter_cards.dart';

/// Commits the legacy Flutter wizard draft to the daemon.
final class StarterCardCommit {
  StarterCardCommit(
    this._client, {
    required this.draft,
    this.nativePlatform = false,
    this.availableProviders = const <String>[],
  });

  final DaemonClient _client;
  final OnboardingDraft draft;
  final bool nativePlatform;
  final List<String> availableProviders;

  /// The starter the draft points at, falling back to the catalog head like
  /// `starterCompanions[0]` in the Vue quick-start.
  StarterCompanion get starter =>
      starterCompanion(draft.personaCardId) ?? starterCompanions.first;

  /// The companion's display name: an explicit draft name wins, otherwise the
  /// starter's own name.
  String get companionName => starterCardName(starter, draft.companionName);

  /// Preserve explicitly empty provider/model values; only absent choices
  /// use the platform and registry defaults.
  Map<String, dynamic> buildDocument() {
    final provider = draft.llmProvider ??
        initialLlmProvider(null, nativePlatform, availableProviders);
    if (isRetiredProvider(provider)) {
      throw StateError('The selected chat provider is unavailable.');
    }
    return buildStarterCardDocument(
      starter: starter,
      companionName: draft.companionName,
      userName: draft.userName,
      providerId: provider,
      model: draft.llmModel ?? 'default',
      pacing: (enabled: draft.moduleEnabled('thinking'), preset: draft.pacingPreset),
    );
  }

  /// Create the starter card and mark onboarding completed atomically.
  Future<CardWriteResult> commit() async => _client.onboardingCommitStarter(
    name: companionName,
    document: buildDocument(),
  );
}
