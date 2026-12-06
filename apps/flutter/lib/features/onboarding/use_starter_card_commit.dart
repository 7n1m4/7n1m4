// SPDX-License-Identifier: GPL-3.0-or-later

/// Atomic starter-card commit for the V3 first-run flow.
///
/// Ordering is the invariant: the daemon creates the character card first, and
/// only a successful `cards.create` is followed by
/// `onboarding/v3-completed`. A failed card write leaves the first-run flags
/// untouched, so the next launch reopens the wizard instead of dropping the
/// user onto a stage with no companion.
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

  /// Build the CCv3 document for `cards.create`.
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

  /// Create the card, then mark onboarding completed.
  ///
  /// The completion flag is written through a second `settings.set` that
  /// carries only the flags, so the daemon's recursive merge keeps the draft.
  Future<StarterCardCommitResult> commit() async {
    final name = companionName;
    final created = await _client.cardsCreate(
      name: name,
      document: buildDocument(),
    );
    final draftStore = OnboardingDraftStore(_client);
    await draftStore.markCompleted();
    return StarterCardCommitResult(cardId: created.id, name: created.name);
  }
}
