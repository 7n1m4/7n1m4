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
import 'draft_store.dart';
import 'onboarding_rules.dart';
import 'starter_cards.dart';

/// Outcome of a successful commit.
final class StarterCardCommitResult {
  const StarterCardCommitResult({required this.cardId, required this.name});

  /// Daemon-assigned id of the created card.
  final String cardId;

  /// Name the card was created under.
  final String name;
}

/// Commits the wizard draft to the daemon.
final class StarterCardCommit {
  StarterCardCommit(this._client, {required this.draft});

  final DaemonClient _client;
  final OnboardingDraft draft;

  /// The starter the draft points at, falling back to the catalog head like
  /// `starterCompanions[0]` in the Vue quick-start.
  StarterCompanion get starter =>
      starterCompanion(draft.personaCardId) ?? starterCompanions.first;

  /// The companion's display name: an explicit draft name wins, otherwise the
  /// starter's own name.
  String get companionName {
    final custom = draft.companionName?.trim();
    if (custom != null && custom.isNotEmpty) return custom;
    return starter.name;
  }

  /// Build the CCv3 document for `onboarding.commit_starter`.
  ///
  /// [buildStarterCardDocument] owns the persona substance; this method only
  /// fills the provider/model selection the wizard captured.
  Map<String, dynamic> buildDocument() {
    final provider = draft.llmProvider ?? 'openai';
    final model = draft.llmModel ?? 'default';
    return buildStarterCardDocument(
      starter: starter,
      companionName: companionName,
      userName: draft.userName,
      providerId: provider,
      model: model,
    );
  }

  /// Create the starter card and mark onboarding completed atomically.
  Future<StarterCardCommitResult> commit() async {
    final name = companionName;
    final created = await _client.onboardingCommitStarter(
      name: name,
      document: buildDocument(),
    );
    return StarterCardCommitResult(cardId: created.id, name: created.name);
  }
}
