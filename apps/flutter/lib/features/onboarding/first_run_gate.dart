// SPDX-License-Identifier: GPL-3.0-or-later

/// First-run gate for the V3 onboarding flow.
///
/// V3-only flags, mirroring `useOnboardingStore` in the Vue reference: anyone
/// without an explicit `onboarding/v3-completed` or `onboarding/v3-skipped`
/// flag is treated as never onboarded, so upstream-migrated users still get the
/// V3 panel. Legacy V1/V2 flags are deliberately never read.
library;

import '../../daemon_client/daemon_client.dart';
import 'draft_store.dart';

/// What the shell should show at startup.
enum FirstRunDecision {
  /// Show the V3 wizard.
  onboard,

  /// The user completed or dismissed setup: go straight to the stage.
  enterStage,
}

/// Reads the first-run flags from the daemon's `settings/onboarding` section.
final class FirstRunGate {
  FirstRunGate(this._client);

  final DaemonClient _client;

  /// Decide whether the wizard is needed.
  ///
  /// An unreachable daemon returns [FirstRunDecision.enterStage]: a client that
  /// cannot read its own state must not trap the user in a wizard that cannot
  /// persist anything.
  Future<FirstRunDecision> decide() async {
    try {
      final settings = await _client.settingsGet(onboardingSettingsSection);
      if (settings[onboardingCompletedKey] == true ||
          settings[onboardingSkippedKey] == true) {
        return FirstRunDecision.enterStage;
      }
      return FirstRunDecision.onboard;
    } on Object {
      return FirstRunDecision.enterStage;
    }
  }
}
