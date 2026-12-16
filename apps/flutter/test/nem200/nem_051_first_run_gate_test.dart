// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/first_run_gate.dart';

class _GateClient extends DaemonClient {
  _GateClient({required this.settings, this.error})
      : super(transportFactory: () => throw StateError('no transport'));

  final Map<String, dynamic> settings;
  final Object? error;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (error != null) throw error!;
    return settings;
  }
}

void main() {
  group('FirstRunGate', () {
    test('completed flag true routes to enterStage', () async {
      final gate = FirstRunGate(_GateClient(settings: {
        'onboarding/v3-completed': true,
      }));
      expect(await gate.decide(), FirstRunDecision.enterStage);
    });

    test('skipped flag true routes to enterStage', () async {
      final gate = FirstRunGate(_GateClient(settings: {
        'onboarding/v3-skipped': true,
      }));
      expect(await gate.decide(), FirstRunDecision.enterStage);
    });

    test('both flags true routes to enterStage', () async {
      final gate = FirstRunGate(_GateClient(settings: {
        'onboarding/v3-completed': true,
        'onboarding/v3-skipped': true,
      }));
      expect(await gate.decide(), FirstRunDecision.enterStage);
    });

    test('neither flag set routes to onboard', () async {
      final gate = FirstRunGate(_GateClient(settings: const <String, dynamic>{}));
      expect(await gate.decide(), FirstRunDecision.onboard);
    });

    test('missing completion flags routes to onboard', () async {
      final gate = FirstRunGate(_GateClient(settings: {
        'onboarding/v3-draft': <String, dynamic>{},
      }));
      expect(await gate.decide(), FirstRunDecision.onboard);
    });

    test('null flag values route to onboard', () async {
      final gate = FirstRunGate(_GateClient(settings: {
        'onboarding/v3-completed': null,
        'onboarding/v3-skipped': null,
      }));
      expect(await gate.decide(), FirstRunDecision.onboard);
    });

    test('non-true flag values route to onboard', () async {
      final gate = FirstRunGate(_GateClient(settings: {
        'onboarding/v3-completed': 'true',
        'onboarding/v3-skipped': 1,
      }));
      expect(await gate.decide(), FirstRunDecision.onboard);
    });

    test('settingsGet throwing routes to enterStage', () async {
      final gate = FirstRunGate(_GateClient(
        settings: const <String, dynamic>{},
        error: StateError('daemon unreachable'),
      ));
      expect(await gate.decide(), FirstRunDecision.enterStage);
    });
  });
}
