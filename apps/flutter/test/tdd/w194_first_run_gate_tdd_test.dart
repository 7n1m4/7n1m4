// SPDX-License-Identifier: MIT
import 'package:anima_control/features/onboarding/draft_store.dart'
    show onboardingCompletedKey, onboardingSettingsSection, onboardingSkippedKey;
import 'package:anima_control/features/onboarding/first_run_gate.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fakes.dart';

class _ThrowingClient extends FakeChatClient {
  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    throw StateError('daemon unreachable');
  }
}

class _RecordingClient extends FakeChatClient {
  String? requestedSection;
  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    requestedSection = section;
    return super.settingsGet(section);
  }
}

void main() {
  group('FirstRunGate.decide', () {
    test('fresh user with empty settings onboards', () async {
      final client = FakeChatClient()..settingsToLoad = const {};
      expect(await FirstRunGate(client).decide(), FirstRunDecision.onboard);
    });

    test('completed flag true enters stage', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {onboardingCompletedKey: true};
      expect(await FirstRunGate(client).decide(), FirstRunDecision.enterStage);
    });

    test('skipped flag true (missed branch) enters stage', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {onboardingSkippedKey: true};
      expect(await FirstRunGate(client).decide(), FirstRunDecision.enterStage);
    });

    test('completed false and skipped false onboards', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {
          onboardingCompletedKey: false,
          onboardingSkippedKey: false,
        };
      expect(await FirstRunGate(client).decide(), FirstRunDecision.onboard);
    });

    test('completed false but skipped true enters stage', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {
          onboardingCompletedKey: false,
          onboardingSkippedKey: true,
        };
      expect(await FirstRunGate(client).decide(), FirstRunDecision.enterStage);
    });

    test('skipped false but completed true enters stage', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {
          onboardingCompletedKey: true,
          onboardingSkippedKey: false,
        };
      expect(await FirstRunGate(client).decide(), FirstRunDecision.enterStage);
    });

    test('both flags true enters stage', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {
          onboardingCompletedKey: true,
          onboardingSkippedKey: true,
        };
      expect(await FirstRunGate(client).decide(), FirstRunDecision.enterStage);
    });

    test('non-bool string "true" values do not count: onboards', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {
          onboardingCompletedKey: 'true',
          onboardingSkippedKey: 'true',
        };
      expect(await FirstRunGate(client).decide(), FirstRunDecision.onboard);
    });

    test('numeric 1 values do not count: onboards', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {
          onboardingCompletedKey: 1,
          onboardingSkippedKey: 1,
        };
      expect(await FirstRunGate(client).decide(), FirstRunDecision.onboard);
    });

    test('null values onboard', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {
          onboardingCompletedKey: null,
          onboardingSkippedKey: null,
        };
      expect(await FirstRunGate(client).decide(), FirstRunDecision.onboard);
    });

    test('legacy v1/v2 keys are ignored: onboards', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {
          'onboarding/v1-completed': true,
          'onboarding/completed': true,
          'onboarding/skipped': true,
        };
      expect(await FirstRunGate(client).decide(), FirstRunDecision.onboard);
    });

    test('unrelated keys with true do not enter stage', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {
          'onboarding/v3-draft': <String, dynamic>{'done': true},
          'theme': 'dark',
        };
      expect(await FirstRunGate(client).decide(), FirstRunDecision.onboard);
    });

    test('unreachable daemon enters stage instead of trapping in wizard',
        () async {
      expect(
        await FirstRunGate(_ThrowingClient()).decide(),
        FirstRunDecision.enterStage,
      );
    });

    test('reads the onboarding settings section exactly once', () async {
      final client = _RecordingClient()
        ..settingsToLoad = {onboardingSkippedKey: true};
      expect(
        await FirstRunGate(client).decide(),
        FirstRunDecision.enterStage,
      );
      expect(client.requestedSection, onboardingSettingsSection);
      expect(client.requestedSection, 'onboarding');
      expect(client.settingsLoads, 1);
    });

    test('nested/non-map flag values onboard', () async {
      final client = FakeChatClient()
        ..settingsToLoad = {
          onboardingCompletedKey: <String, dynamic>{'value': true},
          onboardingSkippedKey: <bool>[true],
        };
      expect(await FirstRunGate(client).decide(), FirstRunDecision.onboard);
    });
  });
}
